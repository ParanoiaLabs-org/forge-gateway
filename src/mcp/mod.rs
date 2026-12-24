//! MCP over streamable HTTP: one JSON-RPC message per POST, answered with
//! plain JSON. Stateless: no sessions, no server-initiated stream.
//!
//! The agent secret travels as `Authorization: Bearer ...` or as the last
//! path segment (`/mcp/<secret>`) for clients that can only store a URL.

pub mod jsonrpc;
pub mod tools;

use hyper::header::ALLOW;
use hyper::{Method, StatusCode};
use serde_json::{json, Value};

use crate::app::{App, Caller};
use crate::http::auth::header_credential;
use crate::http::body::{collect, into_stream};
use crate::http::{respond, Request, Response};

const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "Access to a private Forgejo through forge-gateway. \
Call whoami first to see which repositories and refs you may touch. \
To use git, fj or curl yourself, call mint_link and use the URLs it returns; they expire. \
Without network access, move history as git bundles: bundle_upload_begin, bundle_upload_chunk, bundle_push to send, bundle_pull and bundle_read to receive. \
Pushes go to your own branch namespace; to propose a change to another branch, pass pull_request to bundle_push or push to refs/for/<branch>/<topic>.";

pub async fn handle(app: &App, request: Request, path_secret: &str) -> Response {
    let secret = if path_secret.is_empty() {
        header_credential(request.headers())
    } else {
        Some(path_secret.to_string())
    };
    let Some(caller) = secret.and_then(|s| app.agent_caller(&s)) else {
        return respond::json(StatusCode::UNAUTHORIZED, &json!({ "message": "forge-gateway: missing or wrong agent secret" }));
    };
    if request.method() != Method::POST {
        let mut reply = respond::status(StatusCode::METHOD_NOT_ALLOWED);
        reply.headers_mut().insert(ALLOW, hyper::header::HeaderValue::from_static("POST"));
        return reply;
    }
    let bytes = match collect(into_stream(request.into_body()), app.settings.limits.max_json_bytes).await {
        Ok(b) => b,
        Err(true) => return respond::json(StatusCode::PAYLOAD_TOO_LARGE, &jsonrpc::error(Value::Null, -32600, "request too large; send bundles in smaller chunks")),
        Err(false) => return respond::status(StatusCode::BAD_REQUEST),
    };
    let message: Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => return respond::json(StatusCode::BAD_REQUEST, &jsonrpc::error(Value::Null, -32700, &format!("parse error: {e}"))),
    };

    match message {
        Value::Array(batch) => {
            let mut replies = Vec::new();
            for item in batch {
                if let Some(reply) = dispatch(app, &caller, item).await {
                    replies.push(reply);
                }
            }
            if replies.is_empty() {
                respond::status(StatusCode::ACCEPTED)
            } else {
                respond::json(StatusCode::OK, &Value::Array(replies))
            }
        }
        single => match dispatch(app, &caller, single).await {
            Some(reply) => respond::json(StatusCode::OK, &reply),
            None => respond::status(StatusCode::ACCEPTED),
        },
    }
}

/// Handle one message. Notifications and client responses get no reply.
async fn dispatch(app: &App, caller: &Caller<'_>, message: Value) -> Option<Value> {
    let id = message.get("id").cloned();
    let method = message.get("method").and_then(Value::as_str)?;
    let id = id?;
    let params = message.get("params").cloned().unwrap_or(json!({}));
    Some(match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
            let version = if PROTOCOL_VERSIONS.contains(&asked) { asked } else { PROTOCOL_VERSIONS[0] };
            jsonrpc::result(id, json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "forge-gateway", "version": crate::VERSION },
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => jsonrpc::result(id, json!({})),
        "tools/list" => jsonrpc::result(id, json!({ "tools": tools::list() })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            if !tools::exists(name) {
                return Some(jsonrpc::error(id, -32602, &format!("unknown tool '{name}'")));
            }
            let (payload, is_error) = match tools::call(app, caller, name, args).await {
                Ok(value) => {
                    let failed = value.get("ok") == Some(&Value::Bool(false));
                    (value, failed)
                }
                Err(message) => (json!({ "error": message }), true),
            };
            let text = serde_json::to_string_pretty(&payload).unwrap_or_default();
            jsonrpc::result(id, json!({
                "content": [{ "type": "text", "text": text }],
                "isError": is_error,
            }))
        }
        _ => jsonrpc::error(id, -32601, &format!("method '{method}' is not supported")),
    })
}
