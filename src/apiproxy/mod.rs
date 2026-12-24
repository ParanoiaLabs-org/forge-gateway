//! Forgejo REST front: check the request against the allowlist, then
//! forward it with the bot's token in place of the caller's link.

use hyper::StatusCode;

use crate::app::{App, Caller};
use crate::audit;
use crate::http::body::{from_stream, into_stream};
use crate::http::{respond, ForgejoAuth, Request, Response, Upstream};
use crate::scope::api_rules::{decide, ApiDecision};

/// Query parameters that carry or change identity; never forwarded.
const STRIP_QUERY: &[&str] = &["token", "access_token", "sudo"];

/// Rebuild a query string without identity parameters. Raw pairs are kept as sent.
pub fn clean_query(query: &str) -> String {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter(|pair| {
            let key = pair.split('=').next().unwrap_or("");
            let key = crate::util::percent_decode(key).unwrap_or_default().to_ascii_lowercase();
            !key.is_empty() && !STRIP_QUERY.contains(&key.as_str())
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// `rest` is the raw path below `/api/v1/`.
pub async fn handle(app: &App, caller: &Caller<'_>, request: Request, rest: &str) -> Response {
    let method = request.method().clone();
    if let ApiDecision::Deny(why) = decide(&caller.grant, method.as_str(), rest) {
        audit::log("api.denied", serde_json::json!({
            "agent": caller.grant.agent, "link": caller.grant.link_id,
            "method": method.as_str(), "path": rest, "why": why,
        }));
        return respond::api_error(StatusCode::FORBIDDEN, &why);
    }
    if method != hyper::Method::GET && method != hyper::Method::HEAD {
        audit::log("api.write", serde_json::json!({
            "agent": caller.grant.agent, "link": caller.grant.link_id, "method": method.as_str(), "path": rest,
        }));
    }
    let mut target = format!("/api/v1/{rest}");
    let query = clean_query(request.uri().query().unwrap_or(""));
    if !query.is_empty() {
        target.push('?');
        target.push_str(&query);
    }
    let headers = Upstream::filter_request_headers(request.headers());
    let body = from_stream(into_stream(request.into_body()));
    match app.upstream.send(method, &target, headers, ForgejoAuth::Token(caller.agent), body).await {
        Ok(reply) => Upstream::relay(reply),
        Err(e) => respond::api_error(StatusCode::BAD_GATEWAY, &e),
    }
}

#[cfg(test)]
mod tests {
    use super::clean_query;

    #[test]
    fn identity_parameters_are_dropped() {
        assert_eq!(clean_query("state=open&token=abc&page=2"), "state=open&page=2");
        assert_eq!(clean_query("access_token=x"), "");
        assert_eq!(clean_query("SUDO=root&q=a%20b"), "q=a%20b");
        assert_eq!(clean_query("%74oken=abc&x=1"), "x=1");
        assert_eq!(clean_query(""), "");
    }
}
