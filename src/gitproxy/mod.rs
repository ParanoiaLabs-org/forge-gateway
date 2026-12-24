//! git smart-HTTP front. Fetches pass straight through; pushes have their
//! ref commands read and checked before a byte reaches Forgejo.

pub mod commands;
pub mod receive;
pub mod reject;
pub mod route;

use hyper::{Method, StatusCode};

use crate::app::{App, Caller};
use crate::audit;
use crate::http::body::{from_stream, into_stream};
use crate::http::{respond, ForgejoAuth, Request, Response, Upstream};
use crate::scope::Permission;
use crate::util::parse_query;

use route::{GitRoute, Service};

pub async fn handle(app: &App, caller: &Caller<'_>, request: Request, rest: &str) -> Response {
    let Some((repo, route)) = route::parse(rest) else {
        return respond::not_found();
    };
    if !caller.grant.allows_repo(&repo) {
        audit::log("git.denied", serde_json::json!({
            "agent": caller.grant.agent, "link": caller.grant.link_id, "repo": repo.full(), "why": "repo outside link",
        }));
        return respond::text(StatusCode::FORBIDDEN, "forge-gateway: this link does not cover that repository");
    }
    let base = format!("/{}/{}.git", repo.owner, repo.repo);
    let can_read = caller.grant.has(Permission::Read);
    let can_write = caller.grant.has(Permission::Push) || caller.grant.has(Permission::Pulls);

    match (request.method().clone(), route) {
        (Method::GET, GitRoute::InfoRefs) => {
            let query = request.uri().query().unwrap_or("");
            let service = parse_query(query)
                .into_iter()
                .find(|(k, _)| k == "service")
                .and_then(|(_, v)| Service::parse(&v));
            let allowed = match service {
                Some(Service::UploadPack) => can_read,
                Some(Service::ReceivePack) => can_write,
                None => return respond::text(StatusCode::FORBIDDEN, "forge-gateway: only smart HTTP is served"),
            };
            if !allowed {
                return respond::text(StatusCode::FORBIDDEN, "forge-gateway: this link lacks that permission");
            }
            let service = service.expect("checked");
            let target = format!("{base}/info/refs?service={}", service.name());
            let headers = Upstream::filter_request_headers(request.headers());
            match app.upstream.send(Method::GET, &target, headers, ForgejoAuth::Basic(caller.agent), crate::http::body::empty()).await {
                Ok(reply) => Upstream::relay(reply),
                Err(e) => respond::text(StatusCode::BAD_GATEWAY, &format!("forge-gateway: {e}")),
            }
        }
        (Method::POST, GitRoute::UploadPack) => {
            if !can_read {
                return respond::text(StatusCode::FORBIDDEN, "forge-gateway: this link may not read");
            }
            audit::log("git.fetch", serde_json::json!({
                "agent": caller.grant.agent, "link": caller.grant.link_id, "repo": repo.full(),
            }));
            let headers = Upstream::filter_request_headers(request.headers());
            let body = from_stream(into_stream(request.into_body()));
            match app.upstream.send(Method::POST, &format!("{base}/git-upload-pack"), headers, ForgejoAuth::Basic(caller.agent), body).await {
                Ok(reply) => Upstream::relay(reply),
                Err(e) => respond::text(StatusCode::BAD_GATEWAY, &format!("forge-gateway: {e}")),
            }
        }
        (Method::POST, GitRoute::ReceivePack) => {
            if !can_write {
                return respond::text(StatusCode::FORBIDDEN, "forge-gateway: this link may not push");
            }
            receive::handle(app, caller, request, &repo, &base).await
        }
        _ => respond::status(StatusCode::METHOD_NOT_ALLOWED),
    }
}
