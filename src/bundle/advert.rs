//! Forgejo's ref advertisements, fetched as the bot.

use std::collections::BTreeMap;

use hyper::header::{HeaderMap, HeaderValue};
use hyper::Method;

use crate::config::Agent;
use crate::http::body::{empty, into_stream};
use crate::http::{ForgejoAuth, Upstream};
use crate::pktline::{Pkt, PktReader};

const ADVERT_CAP: usize = 64 * 1024 * 1024;

/// What `info/refs?service=git-receive-pack` says: current refs and capabilities.
#[derive(Debug, Default)]
pub struct ReceiveAdvert {
    pub refs: BTreeMap<String, String>,
    pub capabilities: Vec<String>,
}

impl ReceiveAdvert {
    pub fn has(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c == capability)
    }

    pub fn object_format(&self) -> &str {
        self.capabilities
            .iter()
            .find_map(|c| c.strip_prefix("object-format="))
            .unwrap_or("sha1")
    }
}

async fn get(up: &Upstream, agent: &Agent, target: &str, v2: bool) -> Result<hyper::Response<hyper::body::Incoming>, String> {
    let mut headers = HeaderMap::new();
    if v2 {
        headers.insert("git-protocol", HeaderValue::from_static("version=2"));
    }
    let reply = up.send(Method::GET, target, headers, ForgejoAuth::Basic(agent), empty()).await?;
    if !reply.status().is_success() {
        return Err(format!("Forgejo answered {} for the ref advertisement (does the bot account have access to this repository?)", reply.status()));
    }
    Ok(reply)
}

pub async fn receive(up: &Upstream, agent: &Agent, base: &str) -> Result<ReceiveAdvert, String> {
    let reply = get(up, agent, &format!("{base}/info/refs?service=git-receive-pack"), false).await?;
    let mut reader = PktReader::new(into_stream(reply.into_body()), ADVERT_CAP);
    let mut advert = ReceiveAdvert::default();
    let mut flushes = 0;
    let mut first_ref = true;
    while let Some(pkt) = reader.next().await.map_err(|e| e.to_string())? {
        match pkt {
            Pkt::Flush => {
                flushes += 1;
                if flushes == 2 {
                    break;
                }
            }
            Pkt::Data(payload) => {
                if flushes == 0 {
                    continue; // "# service=git-receive-pack"
                }
                let (line, caps) = match payload.iter().position(|b| *b == 0) {
                    Some(nul) => (&payload[..nul], Some(&payload[nul + 1..])),
                    None => (&payload[..], None),
                };
                if first_ref {
                    if let Some(caps) = caps {
                        advert.capabilities = String::from_utf8_lossy(caps)
                            .split_ascii_whitespace()
                            .map(str::to_string)
                            .collect();
                    }
                    first_ref = false;
                }
                let line = String::from_utf8_lossy(line);
                let line = line.trim_end_matches('\n');
                if let Some((oid, name)) = line.split_once(' ') {
                    if name != "capabilities^{}" {
                        advert.refs.insert(name.to_string(), oid.to_string());
                    }
                }
            }
            _ => return Err("unexpected packet in the ref advertisement".into()),
        }
    }
    Ok(advert)
}

/// Protocol v2 capability advertisement for upload-pack. Returns the object format.
pub async fn upload_v2(up: &Upstream, agent: &Agent, base: &str) -> Result<String, String> {
    let reply = get(up, agent, &format!("{base}/info/refs?service=git-upload-pack"), true).await?;
    let mut reader = PktReader::new(into_stream(reply.into_body()), ADVERT_CAP);
    let mut flushes = 0;
    let mut is_v2 = false;
    let mut object_format = "sha1".to_string();
    while let Some(pkt) = reader.next().await.map_err(|e| e.to_string())? {
        match pkt {
            Pkt::Flush => {
                flushes += 1;
                if flushes == 2 {
                    break;
                }
            }
            Pkt::Data(_) if flushes == 0 => continue,
            other => {
                let Some(line) = other.text() else { continue };
                if line == "version 2" {
                    is_v2 = true;
                } else if let Some(fmt) = line.strip_prefix("object-format=") {
                    object_format = fmt.to_string();
                }
            }
        }
    }
    if !is_v2 {
        return Err("Forgejo did not offer git protocol v2 for fetches".into());
    }
    Ok(object_format)
}
