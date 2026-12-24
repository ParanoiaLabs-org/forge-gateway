//! Bundle tools: move history through MCP alone, in chunks.

use futures_util::StreamExt;
use serde_json::{json, Value};

use crate::app::{App, Caller};
use crate::bundle::{self, PrSpec, PullSpec, PushSpec};
use crate::http::body::{file_stream, ByteStream};
use crate::scope::RepoName;
use crate::util::{b64, b64_decode};

use super::{object, str_arg, Tool};

pub fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "bundle_upload_begin",
            description: "Start uploading a git bundle (made with `git bundle create`). Returns an upload_id for bundle_upload_chunk.",
            schema: || object(json!({}), &[]),
        },
        Tool {
            name: "bundle_upload_chunk",
            description: "Append one base64 chunk to an upload. Send chunks in order; pass offset (bytes already sent) so a retry cannot duplicate data.",
            schema: || object(json!({
                "upload_id": { "type": "string" },
                "data_base64": { "type": "string" },
                "offset": { "type": "integer", "minimum": 0 },
            }), &["upload_id", "data_base64"]),
        },
        Tool {
            name: "bundle_push",
            description: "Push a bundle into a repository with its full history. Give upload_id, or bundle_base64 for a small bundle. By default every branch and tag in the bundle goes to the same name; use refs to rename (e.g. from main to agents/NAME/main), or pull_request to open or update a pull request instead of creating a branch. An existing branch is only moved when the bundle was built on its current tip, unless allow_overwrite is true.",
            schema: || object(json!({
                "repo": { "type": "string", "description": "owner/repo" },
                "upload_id": { "type": "string" },
                "bundle_base64": { "type": "string" },
                "refs": { "type": "array", "items": { "type": "object", "properties": { "from": { "type": "string" }, "to": { "type": "string" } }, "required": ["from", "to"], "additionalProperties": false } },
                "allow_overwrite": { "type": "boolean" },
                "pull_request": { "type": "object", "properties": {
                    "base": { "type": "string", "description": "Target branch, e.g. main." },
                    "topic": { "type": "string", "description": "Name of the change; pushing the same topic again updates the pull request." },
                    "title": { "type": "string" },
                    "description": { "type": "string" },
                    "from": { "type": "string", "description": "Which bundle branch to use, if it holds several." },
                }, "required": ["base", "topic"], "additionalProperties": false },
            }), &["repo"]),
        },
        Tool {
            name: "bundle_pull",
            description: "Make a bundle of a repository to fetch from locally (`git fetch FILE 'refs/heads/*:refs/remotes/forge/*'`). List commits you already have in `have` to get only what is new. Small bundles come back inline as base64; larger ones are staged, read them with bundle_read.",
            schema: || object(json!({
                "repo": { "type": "string", "description": "owner/repo" },
                "refs": { "type": "array", "items": { "type": "string" }, "description": "Branch or tag names, full refs, or patterns with *. Omit for all branches and tags." },
                "have": { "type": "array", "items": { "type": "string" }, "description": "Full commit ids you already have." },
            }), &["repo"]),
        },
        Tool {
            name: "bundle_read",
            description: "Read a chunk of a staged bundle as base64. Repeat with offset advanced by the bytes received until eof is true.",
            schema: || object(json!({
                "download_id": { "type": "string" },
                "offset": { "type": "integer", "minimum": 0 },
                "max_bytes": { "type": "integer", "minimum": 1 },
            }), &["download_id"]),
        },
        Tool {
            name: "staged_delete",
            description: "Delete a staged upload or download before it expires.",
            schema: || object(json!({ "id": { "type": "string" } }), &["id"]),
        },
    ]
}

fn repo_arg(args: &Value) -> Result<RepoName, String> {
    RepoName::parse(str_arg(args, "repo")?).ok_or_else(|| "repo must be owner/repo".to_string())
}

fn strings(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

pub async fn call(app: &App, caller: &Caller<'_>, name: &str, args: Value) -> Result<Value, String> {
    let agent = caller.agent.name.as_str();
    let limits = &app.settings.limits;
    match name {
        "bundle_upload_begin" => {
            let id = app.staging.create(agent, "up_").await?;
            Ok(json!({
                "upload_id": id,
                "max_chunk_bytes": limits.max_chunk_bytes,
                "max_bundle_bytes": limits.max_bundle_bytes,
                "expires_in_secs": limits.staging_ttl_secs,
            }))
        }
        "bundle_upload_chunk" => {
            let id = str_arg(&args, "upload_id")?;
            let data = b64_decode(str_arg(&args, "data_base64")?).ok_or("data_base64 is not valid base64")?;
            if data.len() as u64 > limits.max_chunk_bytes {
                return Err(format!("chunk larger than {} bytes", limits.max_chunk_bytes));
            }
            let offset = args.get("offset").and_then(Value::as_u64);
            let received = app.staging.append(agent, id, offset, &data).await?;
            Ok(json!({ "upload_id": id, "received_bytes": received }))
        }
        "bundle_push" => {
            let repo = repo_arg(&args)?;
            let mut spec = PushSpec {
                allow_overwrite: args.get("allow_overwrite").and_then(Value::as_bool).unwrap_or(false),
                ..Default::default()
            };
            if let Some(list) = args.get("refs").and_then(Value::as_array) {
                for entry in list {
                    spec.refs.push((str_arg(entry, "from")?.to_string(), str_arg(entry, "to")?.to_string()));
                }
            }
            if let Some(pr) = args.get("pull_request").filter(|v| !v.is_null()) {
                let pr: PrSpec = serde_json::from_value(pr.clone()).map_err(|e| format!("bad pull_request: {e}"))?;
                spec.pull_request = Some(pr);
            }
            let upload_id = args.get("upload_id").and_then(Value::as_str);
            let stream: ByteStream = match (upload_id, args.get("bundle_base64").and_then(Value::as_str)) {
                (Some(id), None) => {
                    let (path, _) = app.staging.locate(agent, id)?;
                    let file = tokio::fs::File::open(path).await.map_err(|e| e.to_string())?;
                    file_stream(file)
                }
                (None, Some(text)) => {
                    let data = b64_decode(text).ok_or("bundle_base64 is not valid base64")?;
                    Box::pin(futures_util::stream::iter(vec![Ok(bytes::Bytes::from(data))]))
                }
                _ => return Err("give exactly one of upload_id or bundle_base64".into()),
            };
            let report = bundle::push(app, caller, &repo, stream, &spec).await.map_err(|f| f.message)?;
            if report.ok {
                if let Some(id) = upload_id {
                    let _ = app.staging.remove(agent, id).await;
                }
            }
            serde_json::to_value(&report).map_err(|e| e.to_string())
        }
        "bundle_pull" => {
            let repo = repo_arg(&args)?;
            let spec = PullSpec { refs: strings(&args, "refs"), have: strings(&args, "have") };
            let pulled = bundle::pull(app, caller, &repo, &spec).await.map_err(|(_, message)| message)?;
            let id = app.staging.create(agent, "dl_").await?;
            let mut stream = pulled.stream;
            let mut size = 0u64;
            while let Some(chunk) = stream.next().await {
                let chunk = match chunk {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = app.staging.remove(agent, &id).await;
                        return Err(format!("fetch from Forgejo failed: {e}"));
                    }
                };
                size = match app.staging.append(agent, &id, None, &chunk).await {
                    Ok(n) => n,
                    Err(e) => {
                        let _ = app.staging.remove(agent, &id).await;
                        return Err(e);
                    }
                };
            }
            app.staging.seal(&id);
            let mut out = json!({
                "repo": repo.full(),
                "download_id": id,
                "size_bytes": size,
                "refs": pulled.header.refs.iter().map(|(oid, name)| json!({ "ref": name, "oid": oid })).collect::<Vec<_>>(),
                "prerequisites": pulled.header.prerequisites,
            });
            if size <= limits.max_inline_bundle_bytes {
                let (data, _) = app.staging.read(agent, &id, 0, size).await?;
                out["bundle_base64"] = json!(b64(&data));
                let _ = app.staging.remove(agent, &id).await;
                out["download_id"] = Value::Null;
            } else {
                out["next"] = json!("read it with bundle_read, starting at offset 0");
            }
            Ok(out)
        }
        "bundle_read" => {
            let id = str_arg(&args, "download_id")?;
            let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0);
            let max = args
                .get("max_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(1024 * 1024)
                .min(limits.max_chunk_bytes);
            let (data, total) = app.staging.read(agent, id, offset, max).await?;
            let next = offset + data.len() as u64;
            Ok(json!({
                "download_id": id,
                "offset": offset,
                "bytes": data.len(),
                "total_bytes": total,
                "next_offset": next,
                "eof": next >= total,
                "data_base64": b64(&data),
            }))
        }
        "staged_delete" => {
            let id = str_arg(&args, "id")?;
            app.staging.remove(agent, id).await?;
            Ok(json!({ "deleted": id }))
        }
        _ => unreachable!("dispatched by name"),
    }
}
