//! Bundles over plain HTTP under a link:
//! `POST -/bundle/<owner>/<repo>` pushes the request body,
//! `GET  -/bundle/<owner>/<repo>` downloads one.

use hyper::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use hyper::{Method, StatusCode};

use crate::app::{App, Caller};
use crate::http::body::{from_stream, into_stream, limit};
use crate::http::{respond, Request, Response};
use crate::scope::RepoName;
use crate::util::parse_query;

use super::plan::{PrSpec, PushSpec};
use super::pull::{pull, PullSpec};
use super::push::push;

pub async fn handle(app: &App, caller: &Caller<'_>, request: Request, repo_path: &str) -> Response {
    let Some(repo) = RepoName::parse(repo_path.trim_end_matches('/')) else {
        return respond::not_found();
    };
    let query = parse_query(request.uri().query().unwrap_or(""));
    let get = |key: &str| query.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    let all = |key: &str| -> Vec<String> { query.iter().filter(|(k, _)| k == key).map(|(_, v)| v.clone()).collect() };

    match *request.method() {
        Method::POST | Method::PUT => {
            let mut spec = PushSpec {
                allow_overwrite: matches!(get("allow_overwrite").as_deref(), Some("1" | "true")),
                ..Default::default()
            };
            for pair in all("ref") {
                let (from, to) = pair.split_once(':').unwrap_or((pair.as_str(), pair.as_str()));
                spec.refs.push((from.to_string(), to.to_string()));
            }
            if let Some(base) = get("pr_base") {
                let Some(topic) = get("pr_topic") else {
                    return respond::api_error(StatusCode::BAD_REQUEST, "pr_base needs pr_topic");
                };
                spec.pull_request = Some(PrSpec {
                    base,
                    topic,
                    title: get("pr_title"),
                    description: get("pr_description"),
                    from: get("pr_from"),
                });
            }
            let bundle = limit(into_stream(request.into_body()), app.settings.limits.max_bundle_bytes);
            match push(app, caller, &repo, bundle, &spec).await {
                Ok(report) => {
                    let status = if report.ok { StatusCode::OK } else { StatusCode::CONFLICT };
                    respond::json(status, &serde_json::to_value(&report).expect("report"))
                }
                Err(failure) => respond::api_error(
                    StatusCode::from_u16(failure.status).unwrap_or(StatusCode::BAD_GATEWAY),
                    &failure.message,
                ),
            }
        }
        Method::GET => {
            let spec = PullSpec { refs: all("ref"), have: all("have") };
            match pull(app, caller, &repo, &spec).await {
                Ok(pulled) => hyper::Response::builder()
                    .status(StatusCode::OK)
                    .header(CONTENT_TYPE, "application/x-git-bundle")
                    .header(CONTENT_DISPOSITION, format!("attachment; filename=\"{}.bundle\"", repo.repo))
                    .body(from_stream(limit(pulled.stream, app.settings.limits.max_bundle_bytes)))
                    .expect("response"),
                Err((status, message)) => {
                    respond::api_error(StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY), &message)
                }
            }
        }
        _ => respond::status(StatusCode::METHOD_NOT_ALLOWED),
    }
}
