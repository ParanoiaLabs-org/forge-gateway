//! Top-level routing. Three ways in:
//! - `/c/<link token>/...`   path-form links (git, curl, bundles)
//! - `/<owner>/<repo>...` and `/api/v1/...` with the link token as an HTTP
//!   credential (what `fj -H https://link:TOKEN@host` and git send)
//! - `/mcp`, `/agent/v1`, `/admin/v1` with an agent or admin secret

use std::sync::Arc;

use hyper::{Method, StatusCode};

use crate::app::{App, Caller};
use crate::{agentapi, apiproxy, bundle, gitproxy, mcp};

use super::auth::header_credential;
use super::respond;
use super::{Request, Response};

pub async fn route(app: Arc<App>, request: Request) -> Response {
    let path = request.uri().path().to_string();
    let trimmed = path.trim_start_matches('/');

    if trimmed == "healthz" {
        return respond::text(StatusCode::OK, "ok");
    }
    if trimmed == "mcp" || trimmed.starts_with("mcp/") {
        return mcp::handle(&app, request, trimmed.strip_prefix("mcp").unwrap_or("").trim_start_matches('/')).await;
    }
    if let Some(rest) = trimmed.strip_prefix("agent/v1/") {
        return agentapi::handle_agent(&app, request, rest).await;
    }
    if let Some(rest) = trimmed.strip_prefix("admin/v1/") {
        return agentapi::handle_admin(&app, request, rest).await;
    }

    // Path form. Only a segment shaped like a link token counts, so a Forgejo
    // owner who happens to be called "c" is still reachable below.
    if let Some(after) = trimmed.strip_prefix("c/") {
        let (token, rest) = after.split_once('/').unwrap_or((after, ""));
        if token.starts_with(crate::state::secret::LINK_PREFIX) {
            let Some(caller) = app.link_caller(token) else {
                return respond::bad_link();
            };
            return link_route(&app, caller, request, rest).await;
        }
    }

    // Credential form. Without a credential, challenge: git waits for that
    // before it sends what is embedded in the URL.
    let Some(credential) = header_credential(request.headers()) else {
        return respond::challenge();
    };
    let Some(caller) = app.link_caller(&credential) else {
        return respond::bad_link();
    };
    link_route(&app, caller, request, trimmed).await
}

/// Everything reachable with a link, whichever way it was presented.
/// `rest` has no leading slash.
async fn link_route(app: &App, caller: Caller<'_>, request: Request, rest: &str) -> Response {
    if let Some(api_rest) = rest.strip_prefix("api/v1/") {
        return apiproxy::handle(app, &caller, request, api_rest).await;
    }
    if rest == "-/whoami" && request.method() == Method::GET {
        return respond::json(StatusCode::OK, &agentapi::link_whoami(&caller));
    }
    if let Some(repo_path) = rest.strip_prefix("-/bundle/") {
        return bundle::http::handle(app, &caller, request, repo_path).await;
    }
    if rest.starts_with("-/") {
        return respond::not_found();
    }
    gitproxy::handle(app, &caller, request, rest).await
}
