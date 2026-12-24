//! git through the gateway: both link forms, push rules, AGit.

use serde_json::json;

use crate::fixture;
use crate::harness::{text, AGENT, OWNER};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clone_with_both_link_forms_and_not_without() {
    let fx = fixture!();
    let (_, token) = fx.mint(json!({})).await;

    let repo = fx.clone_demo(&token, "path-form").await;
    assert!(repo.join("README.md").exists());

    let dir = fx.scratch("credential-form");
    let url = format!("{}/{OWNER}/demo.git", fx.credential_link(&token));
    fx.git_ok(&dir, &["clone", "-q", &url, "demo"]).await;
    assert!(dir.join("demo/README.md").exists());

    // No token: challenged, and git gives up because prompts are off.
    let out = fx.git(&dir, &["clone", "-q", &format!("{}/{OWNER}/demo.git", fx.gw_url), "anon"]).await;
    assert!(!out.status.success());

    // Wrong token, both forms.
    let out = fx.git(&dir, &["clone", "-q", &format!("{}/c/fgl_wrong/{OWNER}/demo.git", fx.gw_url), "bad1"]).await;
    assert!(!out.status.success());
    let out = fx.git(&dir, &["clone", "-q", &format!("{}/{OWNER}/demo.git", fx.credential_link("fgl_wrong")), "bad2"]).await;
    assert!(!out.status.success());

    // The bot's real token never reaches the client.
    let config = std::fs::read_to_string(repo.join(".git/config")).unwrap();
    let bot_token = std::fs::read_to_string(fx.dir.join("bot.token")).unwrap();
    assert!(!config.contains(bot_token.trim()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn push_only_inside_the_agent_namespace() {
    let fx = fixture!();
    let (_, token) = fx.mint(json!({})).await;
    let repo = fx.clone_demo(&token, "push").await;
    let main_before = fx.forge_ref("demo", "refs/heads/main").await.unwrap();
    let commit = fx.commit(&repo, "note.txt", "hello\n").await;

    // Own namespace: accepted, and Forgejo has the commit.
    let own = format!("HEAD:refs/heads/agents/{AGENT}/feature");
    fx.git_ok(&repo, &["push", "-q", "origin", &own]).await;
    assert_eq!(fx.forge_ref("demo", &format!("refs/heads/agents/{AGENT}/feature")).await.as_deref(), Some(commit.as_str()));

    // main: refused by the gateway, with a reason git prints per ref.
    let out = fx.git(&repo, &["push", "origin", "HEAD:refs/heads/main"]).await;
    assert!(!out.status.success());
    let said = text(&out);
    assert!(said.contains("forge-gateway") && said.contains("remote rejected"), "unexpected output:\n{said}");
    assert_eq!(fx.forge_ref("demo", "refs/heads/main").await.unwrap(), main_before, "main must not move");

    // Someone else's namespace and tags: refused.
    for target in ["HEAD:refs/heads/agents/other/x", "HEAD:refs/tags/v1"] {
        let out = fx.git(&repo, &["push", "origin", target]).await;
        assert!(!out.status.success(), "{target} should be refused");
    }

    // One bad ref refuses the whole push, including the allowed one.
    let ok_ref = format!("HEAD:refs/heads/agents/{AGENT}/second");
    let out = fx.git(&repo, &["push", "origin", &ok_ref, "HEAD:refs/heads/main"]).await;
    assert!(!out.status.success());
    assert_eq!(fx.forge_ref("demo", &format!("refs/heads/agents/{AGENT}/second")).await, None);

    // Force-push and delete inside the namespace work.
    fx.git_ok(&repo, &["commit", "-q", "--amend", "-m", "amended"]).await;
    fx.git_ok(&repo, &["push", "-q", "--force", "origin", &own]).await;
    let amended = fx.git_ok(&repo, &["rev-parse", "HEAD"]).await;
    assert_eq!(fx.forge_ref("demo", &format!("refs/heads/agents/{AGENT}/feature")).await.as_deref(), Some(amended.as_str()));
    fx.git_ok(&repo, &["push", "-q", "origin", &format!(":refs/heads/agents/{AGENT}/feature")]).await;
    assert_eq!(fx.forge_ref("demo", &format!("refs/heads/agents/{AGENT}/feature")).await, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_large_push_streams_through() {
    let fx = fixture!();
    let (_, token) = fx.mint(json!({})).await;
    let repo = fx.clone_demo(&token, "large").await;
    // ~3 MiB of incompressible data forces git into chunked transfer encoding.
    let blob: Vec<u8> = (0..3 * 1024 * 1024).map(|_| forge_gateway::util::random_bytes::<1>()[0]).collect();
    std::fs::write(repo.join("blob.bin"), &blob).unwrap();
    fx.git_ok(&repo, &["add", "blob.bin"]).await;
    fx.git_ok(&repo, &["commit", "-q", "-m", "big"]).await;
    let commit = fx.git_ok(&repo, &["rev-parse", "HEAD"]).await;
    fx.git_ok(&repo, &["-c", "http.postBuffer=65536", "push", "-q", "origin", &format!("HEAD:refs/heads/agents/{AGENT}/big")]).await;
    assert_eq!(fx.forge_ref("demo", &format!("refs/heads/agents/{AGENT}/big")).await.as_deref(), Some(commit.as_str()));

    // And comes back intact through a fresh clone.
    let again = fx.scratch("large-again");
    let url = format!("{}/{OWNER}/demo.git", fx.path_link(&token));
    fx.git_ok(&again, &["clone", "-q", "--branch", &format!("agents/{AGENT}/big"), &url, "demo"]).await;
    assert_eq!(std::fs::read(again.join("demo/blob.bin")).unwrap(), blob);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn agit_push_opens_and_updates_a_pull_request() {
    let fx = fixture!();
    let (_, token) = fx.mint(json!({})).await;
    let repo = fx.clone_demo(&token, "agit").await;
    fx.commit(&repo, "change.txt", "one\n").await;

    let out = fx.git(&repo, &["push", "origin", "HEAD:refs/for/main/my-topic", "-o", "title=Change from an agent", "-o", "description=Opened by push"]).await;
    assert!(out.status.success(), "AGit push failed:\n{}", text(&out));
    let (status, pulls) = fx.forgejo("GET", &format!("/repos/{OWNER}/demo/pulls?state=open"), None).await;
    assert_eq!(status, 200);
    let pulls = pulls.as_array().unwrap();
    assert_eq!(pulls.len(), 1, "one pull request expected: {pulls:?}");
    assert_eq!(pulls[0]["title"], "Change from an agent");
    assert_eq!(pulls[0]["base"]["ref"], "main");
    assert_eq!(pulls[0]["user"]["login"], crate::harness::BOT);

    // Same topic again updates the same pull request.
    let second = fx.commit(&repo, "change2.txt", "two\n").await;
    let out = fx.git(&repo, &["push", "origin", "HEAD:refs/for/main/my-topic"]).await;
    assert!(out.status.success(), "AGit update failed:\n{}", text(&out));
    let (_, pulls) = fx.forgejo("GET", &format!("/repos/{OWNER}/demo/pulls?state=open"), None).await;
    let pulls = pulls.as_array().unwrap();
    assert_eq!(pulls.len(), 1);
    assert_eq!(pulls[0]["head"]["sha"], second.as_str());

    // A link without `pulls` cannot use refs/for.
    let (_, push_only) = fx.mint(json!({ "permissions": ["read", "push"] })).await;
    let url = format!("{}/{OWNER}/demo.git", fx.path_link(&push_only));
    let out = fx.git(&repo, &["push", &url, "HEAD:refs/for/main/other-topic"]).await;
    assert!(!out.status.success());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn links_are_scoped_expire_and_can_be_revoked() {
    let fx = fixture!();

    // Read-only link: fetch yes, push no.
    let (_, read_only) = fx.mint(json!({ "permissions": ["read"] })).await;
    let repo = fx.clone_demo(&read_only, "ro").await;
    fx.commit(&repo, "x.txt", "x\n").await;
    let out = fx.git(&repo, &["push", "origin", &format!("HEAD:refs/heads/agents/{AGENT}/x")]).await;
    assert!(!out.status.success());

    // The bot can see alex/secret on Forgejo, but the agent config does not list it.
    let (_, token) = fx.mint(json!({})).await;
    let dir = fx.scratch("scope");
    let out = fx.git(&dir, &["clone", "-q", &format!("{}/{OWNER}/secret.git", fx.path_link(&token)), "secret"]).await;
    assert!(!out.status.success(), "a repo outside the agent's list must not be reachable");
    let (status, _) = fx.agent("POST", "links", Some(json!({ "repos": [format!("{OWNER}/secret")] }))).await;
    assert_eq!(status, 403, "cannot mint for a repo outside the agent's list");

    // Narrowed push refs.
    let (_, narrow) = fx.mint(json!({ "push_refs": [format!("refs/heads/agents/{AGENT}/only-*")] })).await;
    let url = format!("{}/{OWNER}/demo.git", fx.path_link(&narrow));
    let out = fx.git(&repo, &["push", &url, &format!("HEAD:refs/heads/agents/{AGENT}/elsewhere")]).await;
    assert!(!out.status.success());
    fx.git_ok(&repo, &["push", "-q", &url, &format!("HEAD:refs/heads/agents/{AGENT}/only-this")]).await;

    // Revocation takes effect at once.
    let (id, doomed) = fx.mint(json!({})).await;
    let url = format!("{}/{OWNER}/demo.git", fx.path_link(&doomed));
    fx.git_ok(&dir, &["ls-remote", &url]).await;
    let (status, _) = fx.agent("DELETE", &format!("links/{id}"), None).await;
    assert_eq!(status, 200);
    assert!(!fx.git(&dir, &["ls-remote", &url]).await.status.success());

    // Expiry: a one-second link dies.
    let (_, brief) = fx.mint(json!({ "ttl_secs": 1 })).await;
    let url = format!("{}/{OWNER}/demo.git", fx.path_link(&brief));
    tokio::time::sleep(std::time::Duration::from_millis(2100)).await;
    assert!(!fx.git(&dir, &["ls-remote", &url]).await.status.success());
}
