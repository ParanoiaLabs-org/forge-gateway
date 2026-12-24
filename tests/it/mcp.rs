//! The MCP surface, driven with raw JSON-RPC over HTTP.

use serde_json::{json, Value};

use crate::fixture;
use crate::harness::{Fixture, AGENT, OWNER};

async fn rpc(fx: &Fixture, method: &str, params: Value) -> Value {
    let auth = format!("Bearer {}", fx.agent_secret);
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let (status, reply) = fx.http_json("POST", &format!("{}/mcp", fx.gw_url), &[("authorization", &auth)], Some(body)).await;
    assert_eq!(status, 200, "{reply}");
    reply
}

/// Call a tool; returns `(payload, is_error)`.
async fn tool(fx: &Fixture, name: &str, args: Value) -> (Value, bool) {
    let reply = rpc(fx, "tools/call", json!({ "name": name, "arguments": args })).await;
    let result = &reply["result"];
    let text = result["content"][0]["text"].as_str().unwrap_or_else(|| panic!("no text content: {reply}"));
    (serde_json::from_str(text).unwrap(), result["isError"].as_bool().unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn handshake_auth_and_catalogue() {
    let fx = fixture!();
    let url = format!("{}/mcp", fx.gw_url);

    let (status, _) = fx.http_json("POST", &url, &[], Some(json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))).await;
    assert_eq!(status, 401);
    let (status, _) = fx.http_json("POST", &url, &[("authorization", "Bearer nope")], Some(json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))).await;
    assert_eq!(status, 401);

    let init = rpc(&fx, "initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } })).await;
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "forge-gateway");

    // Notifications are accepted without a body.
    let auth = format!("Bearer {}", fx.agent_secret);
    let (status, bytes) = fx
        .http("POST", &url, &[("authorization", &auth), ("content-type", "application/json")], br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.to_vec())
        .await;
    assert_eq!((status, bytes.len()), (202, 0));

    // The secret can also ride in the path, for clients that only store a URL.
    let (status, reply) = fx
        .http_json("POST", &format!("{url}/{}", fx.agent_secret), &[], Some(json!({ "jsonrpc": "2.0", "id": 7, "method": "ping" })))
        .await;
    assert_eq!((status, &reply["id"]), (200, &json!(7)));

    let listed = rpc(&fx, "tools/list", json!({})).await;
    let names: Vec<&str> = listed["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for expected in ["whoami", "mint_link", "list_links", "revoke_link", "bundle_upload_begin", "bundle_upload_chunk", "bundle_push", "bundle_pull", "bundle_read", "api", "list_repos"] {
        assert!(names.contains(&expected), "missing tool {expected}");
    }
    for t in listed["result"]["tools"].as_array().unwrap() {
        assert_eq!(t["inputSchema"]["type"], "object");
    }

    let unknown = rpc(&fx, "tools/call", json!({ "name": "rm_rf", "arguments": {} })).await;
    assert!(unknown["error"]["message"].as_str().unwrap().contains("unknown tool"));
    let nomethod = rpc(&fx, "resources/list", json!({})).await;
    assert_eq!(nomethod["error"]["code"], -32601);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn link_and_api_tools() {
    let fx = fixture!();

    let (me, err) = tool(&fx, "whoami", json!({})).await;
    assert!(!err);
    assert_eq!(me["agent"], AGENT);

    // A minted link works with stock git.
    let (link, err) = tool(&fx, "mint_link", json!({ "repos": [format!("{OWNER}/demo")], "permissions": ["read"], "ttl_secs": 300 })).await;
    assert!(!err, "{link}");
    let clone_url = link["urls"]["git_clone_example"].as_str().unwrap().replace("OWNER/REPO", &format!("{OWNER}/demo"));
    fx.git_ok(&fx.scratch("mcp-link"), &["ls-remote", &clone_url]).await;
    assert!(link["urls"]["credential_form"].as_str().unwrap().starts_with("http://link:fgl_"));

    let (_, err) = tool(&fx, "mint_link", json!({ "permissions": ["merge"] })).await;
    assert!(err, "merge is not granted to this agent");

    let (listing, _) = tool(&fx, "list_links", json!({})).await;
    assert_eq!(listing["links"].as_array().unwrap().len(), 1);
    let (_, err) = tool(&fx, "revoke_link", json!({ "id": link["id"] })).await;
    assert!(!err);
    assert!(!fx.git(&fx.dir, &["ls-remote", &clone_url]).await.status.success());

    // API tool: reads, an allowed write, a refused write.
    let (repo, err) = tool(&fx, "api", json!({ "method": "GET", "path": format!("repos/{OWNER}/demo") })).await;
    assert!(!err);
    assert_eq!(repo["body"]["full_name"], "alex/demo");
    let (issue, err) = tool(&fx, "api", json!({ "method": "POST", "path": format!("/repos/{OWNER}/demo/issues"), "body": { "title": "via MCP" } })).await;
    assert!(!err, "{issue}");
    assert_eq!(issue["status"], 201);
    let (listed, _) = tool(&fx, "api", json!({ "method": "GET", "path": format!("repos/{OWNER}/demo/issues"), "query": { "state": "open", "limit": 5 } })).await;
    assert_eq!(listed["body"][0]["title"], "via MCP");
    let (refused, err) = tool(&fx, "api", json!({ "method": "PUT", "path": format!("repos/{OWNER}/demo/contents/x.txt"), "body": { "content": "aGk=" } })).await;
    assert!(err, "{refused}");
    let (_, err) = tool(&fx, "api", json!({ "method": "GET", "path": format!("repos/{OWNER}/secret") })).await;
    assert!(err);

    // list_repos shows only what the agent config covers, though the bot can see more.
    let (repos, err) = tool(&fx, "list_repos", json!({})).await;
    assert!(!err, "{repos}");
    let names: Vec<&str> = repos["repos"].as_array().unwrap().iter().map(|r| r["repo"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["alex/demo"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bundles_through_mcp_alone() {
    let fx = fixture!();
    // Build history locally. The clone uses a link only to have something to
    // bundle; everything sent to the forge below goes through MCP.
    let (_, token) = fx.mint(json!({ "permissions": ["read"] })).await;
    let repo = fx.clone_demo(&token, "mcp-bundle").await;
    let main_tip = fx.git_ok(&repo, &["rev-parse", "HEAD"]).await;
    fx.git_ok(&repo, &["checkout", "-q", "-b", "work"]).await;
    let blob: Vec<u8> = (0..200_000).map(|_| forge_gateway::util::random_bytes::<1>()[0]).collect();
    std::fs::write(repo.join("blob.bin"), &blob).unwrap();
    fx.git_ok(&repo, &["add", "blob.bin"]).await;
    fx.git_ok(&repo, &["commit", "-q", "-m", "blob"]).await;
    let tip = fx.git_ok(&repo, &["rev-parse", "HEAD"]).await;
    fx.git_ok(&repo, &["bundle", "create", "-q", "w.bundle", "origin/main..work"]).await;
    let bundle = std::fs::read(repo.join("w.bundle")).unwrap();

    // Upload in three chunks, with one retried chunk that must be refused.
    let (begun, _) = tool(&fx, "bundle_upload_begin", json!({})).await;
    let upload_id = begun["upload_id"].as_str().unwrap().to_string();
    let third = bundle.len() / 3;
    let mut offset = 0usize;
    for chunk in [&bundle[..third], &bundle[third..2 * third], &bundle[2 * third..]] {
        let (ack, err) = tool(&fx, "bundle_upload_chunk", json!({ "upload_id": upload_id, "offset": offset, "data_base64": forge_gateway::util::b64(chunk) })).await;
        assert!(!err, "{ack}");
        offset += chunk.len();
        assert_eq!(ack["received_bytes"], offset);
    }
    let (_, err) = tool(&fx, "bundle_upload_chunk", json!({ "upload_id": upload_id, "offset": 0, "data_base64": "AAAA" })).await;
    assert!(err, "a stale offset must not append");

    // Push it: first to a forbidden ref, then properly.
    let (refused, err) = tool(&fx, "bundle_push", json!({ "repo": format!("{OWNER}/demo"), "upload_id": upload_id, "refs": [{ "from": "work", "to": "main" }] })).await;
    assert!(err, "{refused}");
    let (report, err) = tool(&fx, "bundle_push", json!({ "repo": format!("{OWNER}/demo"), "upload_id": upload_id, "refs": [{ "from": "work", "to": format!("agents/{AGENT}/work") }] })).await;
    assert!(!err, "{report}");
    assert_eq!(fx.forge_ref("demo", &format!("refs/heads/agents/{AGENT}/work")).await.as_deref(), Some(tip.as_str()));
    let (_, err) = tool(&fx, "bundle_upload_chunk", json!({ "upload_id": upload_id, "data_base64": "AAAA" })).await;
    assert!(err, "the upload is gone after a successful push");

    // A small bundle can go inline, and can open a pull request.
    fx.git_ok(&repo, &["checkout", "-q", "-b", "small", "origin/main"]).await;
    fx.commit(&repo, "small.txt", "s\n").await;
    fx.git_ok(&repo, &["bundle", "create", "-q", "s.bundle", "origin/main..small"]).await;
    let small = std::fs::read(repo.join("s.bundle")).unwrap();
    let (report, err) = tool(&fx, "bundle_push", json!({
        "repo": format!("{OWNER}/demo"),
        "bundle_base64": forge_gateway::util::b64(&small),
        "pull_request": { "base": "main", "topic": "mcp-topic", "title": "From MCP" },
    })).await;
    assert!(!err, "{report}");
    let (_, pulls) = fx.forgejo("GET", &format!("/repos/{OWNER}/demo/pulls?state=open"), None).await;
    assert_eq!(pulls[0]["title"], "From MCP");

    // Pull: small result inline.
    let (inline, err) = tool(&fx, "bundle_pull", json!({ "repo": format!("{OWNER}/demo"), "refs": ["main"] })).await;
    assert!(!err, "{inline}");
    let data = forge_gateway::util::b64_decode(inline["bundle_base64"].as_str().unwrap()).unwrap();
    let dir = fx.scratch("mcp-pull");
    std::fs::write(dir.join("main.bundle"), &data).unwrap();
    fx.git_ok(&dir, &["clone", "-q", "main.bundle", "main-clone"]).await;

    // Pull: larger than the inline limit, read back in chunks, incremental on main.
    let (staged, err) = tool(&fx, "bundle_pull", json!({ "repo": format!("{OWNER}/demo"), "refs": [format!("agents/{AGENT}/work")], "have": [main_tip] })).await;
    assert!(!err, "{staged}");
    assert!(staged["bundle_base64"].is_null());
    assert_eq!(staged["prerequisites"][0], main_tip.as_str());
    let id = staged["download_id"].as_str().unwrap();
    let total = staged["size_bytes"].as_u64().unwrap();
    let mut collected = Vec::new();
    let mut offset = 0u64;
    loop {
        let (part, err) = tool(&fx, "bundle_read", json!({ "download_id": id, "offset": offset, "max_bytes": 70_000 })).await;
        assert!(!err, "{part}");
        collected.extend(forge_gateway::util::b64_decode(part["data_base64"].as_str().unwrap()).unwrap());
        offset = part["next_offset"].as_u64().unwrap();
        if part["eof"].as_bool().unwrap() {
            break;
        }
    }
    assert_eq!(collected.len() as u64, total);
    std::fs::write(dir.join("work.bundle"), &collected).unwrap();
    let clone = dir.join("main-clone");
    fx.git_ok(&clone, &["fetch", "-q", "../work.bundle", &format!("refs/heads/agents/{AGENT}/work:refs/heads/work")]).await;
    assert_eq!(fx.git_ok(&clone, &["rev-parse", "work"]).await, tip);
    assert_eq!(std::fs::read(clone.join(".git/HEAD")).is_ok(), true);
    fx.git_ok(&clone, &["checkout", "-q", "work"]).await;
    assert_eq!(std::fs::read(clone.join("blob.bin")).unwrap(), blob);
}
