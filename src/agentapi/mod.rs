//! Plain REST for agents that do not speak MCP, and for the operator.
//!
//! - `/agent/v1/whoami`, `/agent/v1/links[/<id>]` with `Authorization: Bearer <agent secret>`
//! - `/admin/v1/links[/<id>]` with the admin secret

pub mod ops;

use hyper::{Method, StatusCode};
use serde_json::{json, Value};

use crate::app::{App, Caller};
use crate::http::auth::header_credential;
use crate::http::body::{collect, into_stream};
use crate::http::{respond, Request, Response};
use crate::state::MintRequest;

pub use ops::describe_grant;

fn unauthorized() -> Response {
    respond::json(StatusCode::UNAUTHORIZED, &json!({ "message": "forge-gateway: missing or wrong secret" }))
}

fn error(status: StatusCode, message: &str) -> Response {
    respond::json(status, &json!({ "message": format!("forge-gateway: {message}") }))
}

async fn json_body(app: &App, request: Request) -> Result<Value, Response> {
    let bytes = collect(into_stream(request.into_body()), app.settings.limits.max_json_bytes)
        .await
        .map_err(|too_large| {
            if too_large {
                error(StatusCode::PAYLOAD_TOO_LARGE, "request body too large")
            } else {
                error(StatusCode::BAD_REQUEST, "could not read the request body")
            }
        })?;
    if bytes.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&bytes).map_err(|e| error(StatusCode::BAD_REQUEST, &format!("invalid JSON: {e}")))
}

pub async fn handle_agent(app: &App, request: Request, rest: &str) -> Response {
    let Some(caller) = header_credential(request.headers()).and_then(|s| app.agent_caller(&s)) else {
        return unauthorized();
    };
    let method = request.method().clone();
    match (method, rest.trim_end_matches('/')) {
        (Method::GET, "whoami") => respond::json(StatusCode::OK, &ops::whoami(app, &caller)),
        (Method::GET, "links") => respond::json(StatusCode::OK, &ops::list_links(app, &caller)),
        (Method::POST, "links") => {
            let body = match json_body(app, request).await {
                Ok(v) => v,
                Err(r) => return r,
            };
            let req: MintRequest = match serde_json::from_value(body) {
                Ok(r) => r,
                Err(e) => return error(StatusCode::BAD_REQUEST, &e.to_string()),
            };
            match ops::mint(app, &caller, req) {
                Ok(v) => respond::json(StatusCode::CREATED, &v),
                Err(e) => error(StatusCode::FORBIDDEN, &e),
            }
        }
        (Method::DELETE, path) if path.starts_with("links/") => {
            match ops::revoke(app, &caller, &path["links/".len()..]) {
                Ok(v) => respond::json(StatusCode::OK, &v),
                Err(e) => error(StatusCode::NOT_FOUND, &e),
            }
        }
        _ => respond::not_found(),
    }
}

pub async fn handle_admin(app: &App, request: Request, rest: &str) -> Response {
    let authorised = header_credential(request.headers()).is_some_and(|s| app.is_admin(&s));
    if !authorised {
        return unauthorized();
    }
    match (request.method().clone(), rest.trim_end_matches('/')) {
        (Method::GET, "links") => {
            let links: Vec<Value> = app.links.list(None).iter().map(|l| l.public_view()).collect();
            respond::json(StatusCode::OK, &json!({ "links": links }))
        }
        (Method::DELETE, path) if path.starts_with("links/") => {
            let id = &path["links/".len()..];
            match app.links.revoke(None, id) {
                Ok(true) => {
                    crate::audit::log("link.revoked", json!({ "by": "admin", "link": id }));
                    respond::json(StatusCode::OK, &json!({ "revoked": id }))
                }
                Ok(false) => error(StatusCode::NOT_FOUND, "no such link"),
                Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e),
            }
        }
        _ => respond::not_found(),
    }
}

/// Used by the router for `-/whoami` under a link.
pub fn link_whoami(caller: &Caller<'_>) -> Value {
    describe_grant(caller)
}
