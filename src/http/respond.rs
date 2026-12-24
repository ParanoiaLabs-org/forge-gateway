//! Small fixed responses.

use hyper::header::{CONTENT_TYPE, WWW_AUTHENTICATE};
use hyper::StatusCode;
use serde_json::Value;

use super::body::{empty, full};
use super::Response;

pub fn text(status: StatusCode, message: &str) -> Response {
    let mut body = message.to_string();
    body.push('\n');
    hyper::Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(full(body))
        .expect("static response")
}

pub fn json(status: StatusCode, value: &Value) -> Response {
    hyper::Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "application/json")
        .body(full(serde_json::to_vec(value).expect("json value")))
        .expect("static response")
}

/// The shape Forgejo itself uses for API errors, so clients like fj show the message.
pub fn api_error(status: StatusCode, message: &str) -> Response {
    json(status, &serde_json::json!({ "message": format!("forge-gateway: {message}") }))
}

pub fn status(status: StatusCode) -> Response {
    hyper::Response::builder().status(status).body(empty()).expect("static response")
}

/// Ask the client for Basic credentials. git only sends the ones embedded in
/// a URL after seeing this.
pub fn challenge() -> Response {
    hyper::Response::builder()
        .status(StatusCode::UNAUTHORIZED)
        .header(WWW_AUTHENTICATE, "Basic realm=\"forge-gateway\"")
        .header(CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(full("forge-gateway: a link token is required\n"))
        .expect("static response")
}

pub fn not_found() -> Response {
    text(StatusCode::NOT_FOUND, "forge-gateway: not found")
}

pub fn bad_link() -> Response {
    text(StatusCode::FORBIDDEN, "forge-gateway: link unknown, expired or revoked")
}
