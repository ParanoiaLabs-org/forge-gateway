//! Forgejo's REST API through a link.

use serde_json::json;

use crate::fixture;
use crate::harness::{BOT, OWNER};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn api_reads_writes_and_refusals() {
    let fx = fixture!();
    let (_, token) = fx.mint(json!({})).await;
    let api = format!("{}/api/v1", fx.path_link(&token));

    // Reads inside scope.
    let (status, repo) = fx.http_json("GET", &format!("{api}/repos/{OWNER}/demo"), &[], None).await;
    assert_eq!((status, repo["full_name"].as_str()), (200, Some("alex/demo")));
    let (status, _) = fx.http_json("GET", &format!("{api}/version"), &[], None).await;
    assert_eq!(status, 200);

    // The caller is the bot, and identity parameters are not forwarded.
    let smuggled = format!("{api}/user?token={}", fx.owner_token);
    let (status, user) = fx.http_json("GET", &smuggled, &[], None).await;
    assert_eq!((status, user["login"].as_str()), (200, Some(BOT)));

    // Outside scope, and endpoints that are closed outright.
    let (status, body) = fx.http_json("GET", &format!("{api}/repos/{OWNER}/secret"), &[], None).await;
    assert_eq!(status, 403);
    assert!(body["message"].as_str().unwrap().contains("forge-gateway"));
    for path in ["user/repos", "repos/search", "admin/users", &format!("repos/{OWNER}/demo/hooks")] {
        let (status, _) = fx.http_json("GET", &format!("{api}/{path}"), &[], None).await;
        assert_eq!(status, 403, "GET {path} should be closed");
    }

    // Issues are open for writing and land as the bot.
    let (status, issue) = fx
        .http_json("POST", &format!("{api}/repos/{OWNER}/demo/issues"), &[], Some(json!({ "title": "From an agent", "body": "hello" })))
        .await;
    assert_eq!(status, 201, "{issue}");
    assert_eq!(issue["user"]["login"], BOT);
    let number = issue["number"].as_i64().unwrap();
    let (status, _) = fx
        .http_json("POST", &format!("{api}/repos/{OWNER}/demo/issues/{number}/comments"), &[], Some(json!({ "body": "a comment" })))
        .await;
    assert_eq!(status, 201);

    // Anything that would move refs or files through the API is refused,
    // and Forgejo is unchanged afterwards.
    let main_before = fx.forge_ref("demo", "refs/heads/main").await;
    let file = json!({ "content": "aGk=", "message": "sneak", "branch": "main" });
    let (status, _) = fx.http_json("POST", &format!("{api}/repos/{OWNER}/demo/contents/sneak.txt"), &[], Some(file)).await;
    assert_eq!(status, 403);
    let (status, _) = fx.http_json("DELETE", &format!("{api}/repos/{OWNER}/demo/branches/main"), &[], None).await;
    assert_eq!(status, 403);
    let (status, _) = fx.http_json("DELETE", &format!("{api}/repos/{OWNER}/demo"), &[], None).await;
    assert_eq!(status, 403);
    let (status, _) = fx.http_json("POST", &format!("{api}/repos/{OWNER}/demo/pulls/1/merge"), &[], Some(json!({ "Do": "merge" }))).await;
    assert_eq!(status, 403, "merge is not granted to this agent");
    assert_eq!(fx.forge_ref("demo", "refs/heads/main").await, main_before);
    let (status, _) = fx.forgejo("GET", &format!("/repos/{OWNER}/demo"), None).await;
    assert_eq!(status, 200, "the repository still exists");

    // A read-only link cannot write issues.
    let (_, read_only) = fx.mint(json!({ "permissions": ["read"] })).await;
    let ro_api = format!("{}/api/v1", fx.path_link(&read_only));
    let (status, _) = fx.http_json("POST", &format!("{ro_api}/repos/{OWNER}/demo/issues"), &[], Some(json!({ "title": "no" }))).await;
    assert_eq!(status, 403);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn credential_form_on_root_paths() {
    let fx = fixture!();
    let (_, token) = fx.mint(json!({})).await;
    let url = format!("{}/api/v1/repos/{OWNER}/demo", fx.gw_url);

    // No credential: a Basic challenge, which is what makes git send URL credentials.
    let (status, _) = fx.http("GET", &url, &[], Vec::new()).await;
    assert_eq!(status, 401);

    let as_token = format!("token {token}");
    let (status, _) = fx.http_json("GET", &url, &[("authorization", &as_token)], None).await;
    assert_eq!(status, 200);

    // What fj sends for repo commands: Basic with an empty user name.
    let basic = format!("Basic {}", forge_gateway::util::b64(format!(":{token}").as_bytes()));
    let (status, _) = fx.http_json("GET", &url, &[("authorization", &basic)], None).await;
    assert_eq!(status, 200);

    // The agent secret is not a link and opens nothing here.
    let as_agent = format!("token {}", fx.agent_secret);
    let (status, _) = fx.http_json("GET", &url, &[("authorization", &as_agent)], None).await;
    assert_eq!(status, 403);

    // An owner literally named "c" is not mistaken for the path form: the
    // request is routed as a repository and refused on scope, not as a bad link.
    let (status, body) = fx.http("GET", &format!("{}/c/thing.git/info/refs?service=git-upload-pack", fx.gw_url), &[("authorization", &as_token)], Vec::new()).await;
    assert_eq!(status, 403);
    assert!(String::from_utf8_lossy(&body).contains("does not cover"));

    // Nor is the bot's or the owner's real Forgejo token.
    let as_owner = format!("token {}", fx.owner_token);
    let (status, _) = fx.http_json("GET", &url, &[("authorization", &as_owner)], None).await;
    assert_eq!(status, 403);
}
