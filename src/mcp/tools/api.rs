//! Forgejo's REST API as a tool, under the same allowlist as the API front.

use hyper::header::{HeaderMap, HeaderValue, ACCEPT, CONTENT_TYPE};
use hyper::Method;
use serde_json::{json, Value};

use crate::app::{App, Caller};
use crate::audit;
use crate::http::body::{collect, empty, full, into_stream, limit};
use crate::http::ForgejoAuth;
use crate::scope::api_rules::{decide, ApiDecision};
use crate::scope::{glob, RepoName};
use crate::util::percent_encode;

use super::{object, str_arg, Tool};

pub fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "api",
            description: "Call Forgejo's REST API as your bot account. path is relative to /api/v1, e.g. repos/OWNER/REPO/pulls. Reads of your repositories are open; writes are limited to issues, comments and pull requests (and merging, if granted). Anything that changes files or refs goes through git or bundles instead.",
            schema: || object(json!({
                "method": { "type": "string", "enum": ["GET", "POST", "PATCH", "PUT", "DELETE"] },
                "path": { "type": "string" },
                "query": { "type": "object", "description": "Query parameters.", "additionalProperties": true },
                "body": { "description": "JSON body for writes." },
            }), &["method", "path"]),
        },
        Tool {
            name: "list_repos",
            description: "List the repositories your bot account can see that fall inside your allowed set.",
            schema: || object(json!({}), &[]),
        },
    ]
}

fn query_string(query: Option<&Value>) -> String {
    let Some(map) = query.and_then(Value::as_object) else {
        return String::new();
    };
    let mut pairs = Vec::new();
    for (key, value) in map {
        if matches!(key.to_ascii_lowercase().as_str(), "token" | "access_token" | "sudo") {
            continue;
        }
        let values: Vec<String> = match value {
            Value::Array(items) => items.iter().map(scalar).collect(),
            other => vec![scalar(other)],
        };
        for v in values {
            pairs.push(format!("{}={}", percent_encode(key), percent_encode(&v)));
        }
    }
    pairs.join("&")
}

fn scalar(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

async fn request(
    app: &App,
    caller: &Caller<'_>,
    method: Method,
    target: &str,
    body: Option<&Value>,
) -> Result<Value, String> {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    let payload = match body.filter(|b| !b.is_null()) {
        Some(b) => {
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            full(serde_json::to_vec(b).map_err(|e| e.to_string())?)
        }
        None => empty(),
    };
    let reply = app.upstream.send(method, target, headers, ForgejoAuth::Token(caller.agent), payload).await?;
    let status = reply.status().as_u16();
    let cap = app.settings.limits.max_api_response_bytes;
    let (bytes, truncated) = match collect(limit(into_stream(reply.into_body()), cap as u64), cap).await {
        Ok(b) => (b, false),
        Err(_) => (bytes::Bytes::new(), true),
    };
    let parsed = serde_json::from_slice::<Value>(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    let mut out = json!({ "status": status, "ok": (200..300).contains(&status), "body": parsed });
    if truncated {
        out["body"] = Value::Null;
        out["note"] = json!(format!("the response was larger than {cap} bytes; narrow it with limit/page parameters"));
    }
    Ok(out)
}

pub async fn call(app: &App, caller: &Caller<'_>, name: &str, args: Value) -> Result<Value, String> {
    match name {
        "api" => {
            let method = str_arg(&args, "method")?.to_ascii_uppercase();
            let path = str_arg(&args, "path")?;
            let rest = path.trim_start_matches('/');
            let rest = rest.strip_prefix("api/v1/").unwrap_or(rest);
            if rest.contains('?') || rest.contains('#') {
                return Err("put query parameters in 'query', not in the path".into());
            }
            if let ApiDecision::Deny(why) = decide(&caller.grant, &method, rest) {
                audit::log("api.denied", json!({ "agent": caller.grant.agent, "via": "mcp", "method": method, "path": rest, "why": why }));
                return Err(why);
            }
            if method != "GET" {
                audit::log("api.write", json!({ "agent": caller.grant.agent, "via": "mcp", "method": method, "path": rest }));
            }
            let mut target = format!("/api/v1/{rest}");
            let query = query_string(args.get("query"));
            if !query.is_empty() {
                target.push('?');
                target.push_str(&query);
            }
            let method = Method::from_bytes(method.as_bytes()).map_err(|_| "bad method")?;
            request(app, caller, method, &target, args.get("body")).await
        }
        "list_repos" => {
            let mut repos = Vec::new();
            for page in 1..=20 {
                let reply = request(app, caller, Method::GET, &format!("/api/v1/user/repos?limit=50&page={page}"), None).await?;
                let Some(items) = reply["body"].as_array() else {
                    return Err(format!("Forgejo answered {} to the repository listing", reply["status"]));
                };
                if items.is_empty() {
                    break;
                }
                for item in items {
                    let Some(name) = item["full_name"].as_str().and_then(RepoName::parse) else { continue };
                    if caller.agent.repos.iter().any(|p| glob::matches(&p.to_ascii_lowercase(), &name.full())) {
                        repos.push(json!({
                            "repo": item["full_name"],
                            "default_branch": item["default_branch"],
                            "private": item["private"],
                            "description": item["description"],
                        }));
                    }
                }
                if items.len() < 50 {
                    break;
                }
            }
            Ok(json!({ "repos": repos }))
        }
        _ => unreachable!("dispatched by name"),
    }
}
