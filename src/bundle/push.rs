//! Push a bundle: its packfile becomes the body of a receive-pack request.

use bytes::BytesMut;
use hyper::header::{HeaderMap, HeaderValue, ACCEPT, CONTENT_TYPE};
use hyper::Method;
use serde::Serialize;

use crate::app::{App, Caller};
use crate::audit;
use crate::http::body::{from_stream, into_stream, prepend, ByteStream};
use crate::http::ForgejoAuth;
use crate::pktline::sideband::{self, Band};
use crate::pktline::{write, Pkt, PktReader};
use crate::scope::RepoName;

use super::advert;
use super::header;
use super::plan::{self, PushSpec};

#[derive(Debug, Serialize)]
pub struct RefResult {
    pub from: String,
    pub to: String,
    pub oid: String,
    /// `ok`, `unchanged` or `rejected`.
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct PushReport {
    pub ok: bool,
    pub repo: String,
    pub refs: Vec<RefResult>,
    /// What Forgejo printed while receiving, including a new pull request's address.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub remote_messages: String,
}

/// A failure with the HTTP status that fits it.
#[derive(Debug)]
pub struct PushFailure {
    pub status: u16,
    pub message: String,
}

fn fail(status: u16, message: impl Into<String>) -> PushFailure {
    PushFailure { status, message: message.into() }
}

const RESULT_CAP: usize = 16 * 1024 * 1024;

pub async fn push(
    app: &App,
    caller: &Caller<'_>,
    repo: &RepoName,
    bundle: ByteStream,
    spec: &PushSpec,
) -> Result<PushReport, PushFailure> {
    if !caller.grant.allows_repo(repo) {
        return Err(fail(403, format!("{repo} is outside this caller's repositories")));
    }
    let (head, pack) = header::read(bundle).await.map_err(|e| fail(400, e))?;
    let plan = plan::build(&head, spec, &caller.grant).map_err(|e| fail(403, e))?;
    let base = format!("/{}/{}.git", repo.owner, repo.repo);
    let advert = advert::receive(&app.upstream, caller.agent, &base).await.map_err(|e| fail(502, e))?;
    if advert.object_format() != head.object_format {
        return Err(fail(400, format!(
            "the bundle uses {} object ids but the repository uses {}",
            head.object_format,
            advert.object_format()
        )));
    }
    let zero = "0".repeat(if head.object_format == "sha256" { 64 } else { 40 });

    let mut results = Vec::new();
    let mut commands: Vec<(String, String, String)> = Vec::new();
    for update in &plan.updates {
        let current = advert.refs.get(&update.to);
        let mut result = RefResult {
            from: update.from.clone(),
            to: update.to.clone(),
            oid: update.oid.clone(),
            status: "ok",
            detail: None,
        };
        match current {
            Some(old) if *old == update.oid => result.status = "unchanged",
            Some(old) if !spec.allow_overwrite && !head.prerequisites.contains(old) => {
                result.status = "rejected";
                result.detail = Some(format!(
                    "{} already points at {old}, which this bundle was not built on; rebuild the bundle on top of it or pass allow_overwrite",
                    update.to
                ));
            }
            Some(old) => commands.push((old.clone(), update.oid.clone(), update.to.clone())),
            None => commands.push((zero.clone(), update.oid.clone(), update.to.clone())),
        }
        results.push(result);
    }
    if results.iter().any(|r| r.status == "rejected") {
        for r in results.iter_mut().filter(|r| r.status == "ok") {
            r.status = "rejected";
            r.detail = Some("not sent because another ref in this push was rejected".into());
        }
        return Ok(PushReport { ok: false, repo: repo.full(), refs: results, remote_messages: String::new() });
    }
    if commands.is_empty() {
        return Ok(PushReport { ok: true, repo: repo.full(), refs: results, remote_messages: String::new() });
    }
    if !plan.push_options.is_empty() && !advert.has("push-options") {
        return Err(fail(502, "Forgejo does not accept push options here, so a pull request cannot be opened by push"));
    }

    // Commands, optional push options, then the pack exactly as the bundle holds it.
    let mut prefix = BytesMut::new();
    for (i, (old, new, name)) in commands.iter().enumerate() {
        if i == 0 {
            let mut caps = String::from("report-status side-band-64k");
            if !plan.push_options.is_empty() {
                caps.push_str(" push-options");
            }
            if head.object_format != "sha1" {
                caps.push_str(&format!(" object-format={}", head.object_format));
            }
            caps.push_str(&format!(" agent={}", crate::AGENT_STRING));
            write::data(&mut prefix, format!("{old} {new} {name}\0{caps}\n").as_bytes());
        } else {
            write::line(&mut prefix, &format!("{old} {new} {name}"));
        }
    }
    write::flush(&mut prefix);
    if !plan.push_options.is_empty() {
        for option in &plan.push_options {
            write::data(&mut prefix, option.as_bytes());
        }
        write::flush(&mut prefix);
    }

    audit::log("bundle.push", serde_json::json!({
        "agent": caller.grant.agent, "link": caller.grant.link_id, "repo": repo.full(),
        "refs": commands.iter().map(|c| c.2.clone()).collect::<Vec<_>>(),
    }));

    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/x-git-receive-pack-request"));
    headers.insert(ACCEPT, HeaderValue::from_static("application/x-git-receive-pack-result"));
    let body = from_stream(prepend(vec![prefix.freeze()], pack));
    let reply = app
        .upstream
        .send(Method::POST, &format!("{base}/git-receive-pack"), headers, ForgejoAuth::Basic(caller.agent), body)
        .await
        .map_err(|e| fail(502, e))?;
    if !reply.status().is_success() {
        return Err(fail(502, format!("Forgejo answered {} to the push", reply.status())));
    }

    let (status_lines, remote_messages) = read_result(into_stream(reply.into_body())).await.map_err(|e| fail(502, e))?;
    let unpack_ok = status_lines.iter().any(|l| l == "unpack ok");
    let unpack_error = status_lines
        .iter()
        .find_map(|l| l.strip_prefix("unpack ").filter(|rest| *rest != "ok"))
        .map(str::to_string);
    for result in results.iter_mut().filter(|r| r.status == "ok") {
        let ok_line = format!("ok {}", result.to);
        let ng_prefix = format!("ng {} ", result.to);
        if status_lines.iter().any(|l| *l == ok_line) && unpack_ok {
            continue;
        }
        result.status = "rejected";
        result.detail = status_lines
            .iter()
            .find_map(|l| l.strip_prefix(&ng_prefix).map(str::to_string))
            .or_else(|| unpack_error.clone().map(|e| format!("unpack failed: {e}")))
            .or(Some("Forgejo did not confirm this ref".into()));
    }
    let ok = results.iter().all(|r| r.status != "rejected");
    Ok(PushReport { ok, repo: repo.full(), refs: results, remote_messages })
}

/// Split a receive-pack result into report-status lines and progress text.
async fn read_result(stream: ByteStream) -> Result<(Vec<String>, String), String> {
    let mut outer = PktReader::new(stream, RESULT_CAP);
    let mut report = BytesMut::new();
    let mut messages = Vec::new();
    while let Some(pkt) = outer.next().await.map_err(|e| e.to_string())? {
        match pkt {
            Pkt::Data(payload) => match sideband::split(payload) {
                Some(Band::Data(data)) => report.extend_from_slice(&data),
                Some(Band::Progress(text)) => messages.extend_from_slice(&text),
                Some(Band::Error(text)) => {
                    return Err(format!("Forgejo reported: {}", String::from_utf8_lossy(&text).trim()));
                }
                None => {}
            },
            Pkt::Flush => break,
            _ => {}
        }
    }
    let inner: ByteStream = Box::pin(futures_util::stream::iter(vec![Ok(report.freeze())]));
    let mut inner = PktReader::new(inner, RESULT_CAP);
    let mut lines = Vec::new();
    while let Some(pkt) = inner.next().await.map_err(|e| e.to_string())? {
        match pkt {
            Pkt::Flush => break,
            other => {
                if let Some(line) = other.text() {
                    lines.push(line.to_string());
                }
            }
        }
    }
    Ok((lines, String::from_utf8_lossy(&messages).into_owned()))
}
