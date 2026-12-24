//! Make a bundle: a protocol v2 fetch from Forgejo, with a bundle header
//! written in front of the pack it returns.

use std::collections::BTreeSet;

use bytes::{Bytes, BytesMut};
use hyper::header::{HeaderMap, HeaderValue, ACCEPT, CONTENT_TYPE};
use hyper::Method;

use crate::app::{App, Caller};
use crate::audit;
use crate::http::body::{full, into_stream, ByteStream};
use crate::http::{BoxError, ForgejoAuth};
use crate::pktline::sideband::{self, Band};
use crate::pktline::{write, Pkt, PktReader};
use crate::scope::{glob, Permission, RepoName};
use crate::util::is_oid;

use super::advert;
use super::header::{self, BundleHeader};
use super::plan::full_ref;

#[derive(Debug, Clone, Default)]
pub struct PullSpec {
    /// Ref names or `*` patterns. Empty means all branches and tags.
    pub refs: Vec<String>,
    /// Commits the caller already has; the bundle will build on them.
    pub have: Vec<String>,
}

pub struct Pulled {
    pub header: BundleHeader,
    /// Header bytes followed by the pack.
    pub stream: ByteStream,
}

const LS_REFS_CAP: usize = 64 * 1024 * 1024;

async fn command(
    app: &App,
    caller: &Caller<'_>,
    base: &str,
    body: Bytes,
) -> Result<hyper::Response<hyper::body::Incoming>, String> {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/x-git-upload-pack-request"));
    headers.insert(ACCEPT, HeaderValue::from_static("application/x-git-upload-pack-result"));
    headers.insert("git-protocol", HeaderValue::from_static("version=2"));
    let reply = app
        .upstream
        .send(Method::POST, &format!("{base}/git-upload-pack"), headers, ForgejoAuth::Basic(caller.agent), full(body))
        .await?;
    if !reply.status().is_success() {
        return Err(format!("Forgejo answered {} to the fetch", reply.status()));
    }
    Ok(reply)
}

fn preamble(name: &str, object_format: &str) -> BytesMut {
    let mut out = BytesMut::new();
    write::line(&mut out, &format!("command={name}"));
    write::line(&mut out, &format!("agent={}", crate::AGENT_STRING));
    write::line(&mut out, &format!("object-format={object_format}"));
    write::delim(&mut out);
    out
}

fn wanted(spec: &PullSpec, name: &str) -> bool {
    if spec.refs.is_empty() {
        return name.starts_with("refs/heads/") || name.starts_with("refs/tags/");
    }
    spec.refs.iter().any(|want| {
        if want.starts_with("refs/") {
            glob::matches(want, name)
        } else {
            glob::matches(&full_ref(want), name) || glob::matches(&format!("refs/tags/{want}"), name)
        }
    })
}

pub async fn pull(app: &App, caller: &Caller<'_>, repo: &RepoName, spec: &PullSpec) -> Result<Pulled, (u16, String)> {
    if !caller.grant.allows_repo(repo) {
        return Err((403, format!("{repo} is outside this caller's repositories")));
    }
    if !caller.grant.has(Permission::Read) {
        return Err((403, "this caller may not read".into()));
    }
    let base = format!("/{}/{}.git", repo.owner, repo.repo);
    let bad_gateway = |e: String| (502u16, e);
    let object_format = advert::upload_v2(&app.upstream, caller.agent, &base).await.map_err(bad_gateway)?;

    // 1. ls-refs
    let mut body = preamble("ls-refs", &object_format);
    write::line(&mut body, "ref-prefix refs/");
    write::flush(&mut body);
    let reply = command(app, caller, &base, body.freeze()).await.map_err(bad_gateway)?;
    let mut reader = PktReader::new(into_stream(reply.into_body()), LS_REFS_CAP);
    let mut refs: Vec<(String, String)> = Vec::new();
    while let Some(pkt) = reader.next().await.map_err(|e| (502, e.to_string()))? {
        match pkt {
            Pkt::Flush => break,
            other => {
                let Some(line) = other.text() else { continue };
                let mut parts = line.split(' ');
                if let (Some(oid), Some(name)) = (parts.next(), parts.next()) {
                    if is_oid(oid) && wanted(spec, name) {
                        refs.push((oid.to_string(), name.to_string()));
                    }
                }
            }
        }
    }
    if refs.is_empty() {
        return Err((404, "no refs in that repository match the request".into()));
    }
    let wants: BTreeSet<String> = refs.iter().map(|(oid, _)| oid.clone()).collect();
    let haves: BTreeSet<String> = spec
        .have
        .iter()
        .filter(|h| is_oid(h) && h.len() == wants.iter().next().map(String::len).unwrap_or(40))
        .map(|h| h.to_ascii_lowercase())
        .collect();

    let fetch_body = |haves: &BTreeSet<String>, done: bool| {
        let mut body = preamble("fetch", &object_format);
        if !haves.is_empty() {
            write::line(&mut body, "thin-pack");
        }
        write::line(&mut body, "ofs-delta");
        write::line(&mut body, "no-progress");
        for oid in &wants {
            write::line(&mut body, &format!("want {oid}"));
        }
        for oid in haves {
            write::line(&mut body, &format!("have {oid}"));
        }
        if done {
            write::line(&mut body, "done");
        }
        write::flush(&mut body);
        body.freeze()
    };
    let pack_cap = app.settings.limits.max_bundle_bytes.saturating_add(1 << 20) as usize;

    // 2. With haves, one round to learn which of them Forgejo has.
    let mut common: BTreeSet<String> = BTreeSet::new();
    let mut ready_reader = None;
    if !haves.is_empty() {
        let reply = command(app, caller, &base, fetch_body(&haves, false)).await.map_err(bad_gateway)?;
        let mut reader = PktReader::new(into_stream(reply.into_body()), pack_cap);
        loop {
            match reader.next().await.map_err(|e| (502, e.to_string()))? {
                Some(Pkt::Flush) | None => break,
                Some(Pkt::Delim) => {
                    // "ready": the pack follows in this same response.
                    ready_reader = Some(reader);
                    break;
                }
                Some(pkt) => {
                    if let Some(oid) = pkt.text().and_then(|l| l.strip_prefix("ACK ")) {
                        common.insert(oid.trim().to_string());
                    }
                }
            }
        }
        if wants.iter().all(|w| common.contains(w)) {
            return Err((409, "nothing new: you already have every requested tip".into()));
        }
    }

    // 3. The pack itself.
    let reader = match ready_reader {
        Some(reader) => reader,
        None => {
            let reply = command(app, caller, &base, fetch_body(&common, true)).await.map_err(bad_gateway)?;
            PktReader::new(into_stream(reply.into_body()), pack_cap)
        }
    };
    let head = BundleHeader { object_format, prerequisites: common.into_iter().collect(), refs };
    audit::log("bundle.pull", serde_json::json!({
        "agent": caller.grant.agent, "link": caller.grant.link_id, "repo": repo.full(),
        "refs": head.refs.len(), "prerequisites": head.prerequisites.len(),
    }));
    let head_bytes = header::write(&head);
    let stream = crate::http::body::prepend(vec![head_bytes], pack_stream(reader));
    Ok(Pulled { header: head, stream })
}

/// Yield band-1 data from the `packfile` section of a fetch response.
fn pack_stream(reader: PktReader<ByteStream>) -> ByteStream {
    struct State {
        reader: PktReader<ByteStream>,
        in_pack: bool,
        done: bool,
    }
    let state = State { reader, in_pack: false, done: false };
    Box::pin(futures_util::stream::unfold(state, |mut st| async move {
        if st.done {
            return None;
        }
        loop {
            let pkt = match st.reader.next().await {
                Ok(Some(pkt)) => pkt,
                Ok(None) => {
                    st.done = true;
                    return if st.in_pack {
                        None
                    } else {
                        Some((Err(BoxError::from("Forgejo sent no packfile")), st))
                    };
                }
                Err(e) => {
                    st.done = true;
                    return Some((Err(BoxError::from(e.to_string())), st));
                }
            };
            match pkt {
                Pkt::Data(payload) if !st.in_pack => {
                    if payload.as_ref() == b"packfile\n" {
                        st.in_pack = true;
                    }
                }
                Pkt::Data(payload) => match sideband::split(payload) {
                    Some(Band::Data(data)) => return Some((Ok(data), st)),
                    Some(Band::Error(text)) => {
                        st.done = true;
                        let msg = format!("Forgejo reported: {}", String::from_utf8_lossy(&text).trim());
                        return Some((Err(BoxError::from(msg)), st));
                    }
                    _ => {}
                },
                Pkt::Flush if st.in_pack => return None,
                _ => {}
            }
        }
    }))
}
