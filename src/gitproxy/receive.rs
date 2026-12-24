//! Push handling: read the command section, decide, then either forward the
//! whole request unchanged or answer with a per-ref refusal.

use bytes::Bytes;
use hyper::{Method, StatusCode};

use crate::app::{App, Caller};
use crate::audit;
use crate::http::body::{drain, from_stream, into_stream, prepend};
use crate::http::{respond, ForgejoAuth, Request, Response, Upstream};
use crate::pktline::{Pkt, PktError, PktReader};
use crate::scope::RepoName;

use super::commands::{self, CommandList, LineError};
use super::reject;

pub async fn handle(app: &App, caller: &Caller<'_>, request: Request, repo: &RepoName, base: &str) -> Response {
    if request.headers().contains_key("content-encoding") {
        return respond::text(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "forge-gateway: compressed push requests cannot be inspected and are refused",
        );
    }
    let headers = Upstream::filter_request_headers(request.headers());
    let stream = into_stream(request.into_body());
    let mut reader = PktReader::recording(stream, app.settings.limits.max_command_bytes);
    let mut list = CommandList::default();

    // Read `<old> <new> <ref>` lines up to the first flush.
    loop {
        match reader.next().await {
            Ok(Some(Pkt::Data(payload))) => match commands::parse_line(&mut list, &payload) {
                Ok(()) => {}
                Err(LineError::PushCert) => {
                    return respond::text(StatusCode::FORBIDDEN, "forge-gateway: signed pushes are not supported through the gateway");
                }
                Err(LineError::Malformed) => {
                    return respond::text(StatusCode::BAD_REQUEST, "forge-gateway: could not read the push commands");
                }
            },
            Ok(Some(Pkt::Flush)) | Ok(None) => break,
            Ok(Some(_)) => {
                return respond::text(StatusCode::BAD_REQUEST, "forge-gateway: unexpected packet in the push commands");
            }
            Err(PktError::TooLarge) => {
                return respond::text(StatusCode::PAYLOAD_TOO_LARGE, "forge-gateway: too many ref updates in one push");
            }
            Err(e) => {
                return respond::text(StatusCode::BAD_REQUEST, &format!("forge-gateway: {e}"));
            }
        }
    }

    let (recorded, buffered, rest) = reader.into_parts();
    let refusals = commands::check(&caller.grant, &list);
    let refs: Vec<&str> = list.commands.iter().map(|c| c.refname.as_str()).collect();

    if !refusals.is_empty() {
        audit::log("git.push.refused", serde_json::json!({
            "agent": caller.grant.agent, "link": caller.grant.link_id, "repo": repo.full(),
            "refs": refs,
            "refused": refusals.iter().map(|(r, why)| format!("{r}: {}", why.0)).collect::<Vec<_>>(),
        }));
        // Take the rest of the request off the wire so the client reads our answer.
        drain(rest).await;
        let reasons: Vec<(String, String)> = refusals.into_iter().map(|(r, why)| (r, why.0)).collect();
        return reject::response(&list, &reasons);
    }

    if !list.commands.is_empty() {
        audit::log("git.push", serde_json::json!({
            "agent": caller.grant.agent, "link": caller.grant.link_id, "repo": repo.full(), "refs": refs,
        }));
    }
    let replay: Vec<Bytes> = vec![recorded, buffered];
    let body = from_stream(prepend(replay, rest));
    match app
        .upstream
        .send(Method::POST, &format!("{base}/git-receive-pack"), headers, ForgejoAuth::Basic(caller.agent), body)
        .await
    {
        Ok(reply) => Upstream::relay(reply),
        Err(e) => respond::text(StatusCode::BAD_GATEWAY, &format!("forge-gateway: {e}")),
    }
}
