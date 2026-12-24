//! Bundles over HTTP under a link, in both directions.

use serde_json::{json, Value};

use crate::fixture;
use crate::harness::{Fixture, AGENT, OWNER};

async fn post_bundle(fx: &Fixture, token: &str, repo: &str, query: &str, file: &std::path::Path) -> (u16, Value) {
    let body = std::fs::read(file).unwrap();
    let url = format!("{}/-/bundle/{OWNER}/{repo}?{query}", fx.path_link(token));
    let (status, bytes) = fx.http("POST", &url, &[], body).await;
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn push_bundles_full_incremental_and_overwrite_rules() {
    let fx = fixture!();
    let (_, token) = fx.mint(json!({})).await;
    let repo = fx.clone_demo(&token, "bundle-push").await;
    let main_tip = fx.git_ok(&repo, &["rev-parse", "origin/main"]).await;
    fx.git_ok(&repo, &["checkout", "-q", "-b", "work"]).await;
    let first = fx.commit(&repo, "a.txt", "a\n").await;
    let target = format!("refs/heads/agents/{AGENT}/work");

    // Incremental bundle (built on main), renamed into the agent's namespace.
    fx.git_ok(&repo, &["bundle", "create", "-q", "inc.bundle", "origin/main..work"]).await;
    let (status, report) = post_bundle(&fx, &token, "demo", &format!("ref=work:agents/{AGENT}/work"), &repo.join("inc.bundle")).await;
    assert_eq!(status, 200, "{report}");
    assert_eq!(report["refs"][0]["status"], "ok");
    assert_eq!(fx.forge_ref("demo", &target).await.as_deref(), Some(first.as_str()));

    // Same bundle again: nothing to do.
    let (status, report) = post_bundle(&fx, &token, "demo", &format!("ref=work:agents/{AGENT}/work"), &repo.join("inc.bundle")).await;
    assert_eq!((status, report["refs"][0]["status"].as_str()), (200, Some("unchanged")));

    // To main, or with default names outside the namespace: refused before anything is sent.
    let (status, report) = post_bundle(&fx, &token, "demo", "ref=work:main", &repo.join("inc.bundle")).await;
    assert_eq!(status, 403, "{report}");
    let (status, _) = post_bundle(&fx, &token, "demo", "", &repo.join("inc.bundle")).await;
    assert_eq!(status, 403, "refs/heads/work is outside the namespace");
    assert_eq!(fx.forge_ref("demo", "refs/heads/main").await.as_deref(), Some(main_tip.as_str()));
    assert_eq!(fx.forge_ref("demo", "refs/heads/work").await, None);

    // A follow-up built on the current tip moves the branch without any flag.
    let second = fx.commit(&repo, "b.txt", "b\n").await;
    fx.git_ok(&repo, &["bundle", "create", "-q", "next.bundle", &format!("{first}..work")]).await;
    let (status, report) = post_bundle(&fx, &token, "demo", &format!("ref=work:agents/{AGENT}/work"), &repo.join("next.bundle")).await;
    assert_eq!(status, 200, "{report}");
    assert_eq!(fx.forge_ref("demo", &target).await.as_deref(), Some(second.as_str()));

    // Diverged history: refused unless allow_overwrite is given.
    fx.git_ok(&repo, &["commit", "-q", "--amend", "-m", "rewritten"]).await;
    let rewritten = fx.git_ok(&repo, &["rev-parse", "HEAD"]).await;
    fx.git_ok(&repo, &["bundle", "create", "-q", "full.bundle", "work"]).await;
    let (status, report) = post_bundle(&fx, &token, "demo", &format!("ref=work:agents/{AGENT}/work"), &repo.join("full.bundle")).await;
    assert_eq!(status, 409, "{report}");
    assert_eq!(fx.forge_ref("demo", &target).await.as_deref(), Some(second.as_str()));
    let (status, report) = post_bundle(&fx, &token, "demo", &format!("ref=work:agents/{AGENT}/work&allow_overwrite=1"), &repo.join("full.bundle")).await;
    assert_eq!(status, 200, "{report}");
    assert_eq!(fx.forge_ref("demo", &target).await.as_deref(), Some(rewritten.as_str()));

    // Default mapping works when the bundle's branch is already in the namespace.
    fx.git_ok(&repo, &["branch", &format!("agents/{AGENT}/auto")]).await;
    fx.git_ok(&repo, &["bundle", "create", "-q", "auto.bundle", &format!("agents/{AGENT}/auto")]).await;
    let (status, report) = post_bundle(&fx, &token, "demo", "", &repo.join("auto.bundle")).await;
    assert_eq!(status, 200, "{report}");
    assert!(fx.forge_ref("demo", &format!("refs/heads/agents/{AGENT}/auto")).await.is_some());

    // Not a bundle.
    std::fs::write(repo.join("junk"), b"this is not a bundle\n\n").unwrap();
    let (status, _) = post_bundle(&fx, &token, "demo", "", &repo.join("junk")).await;
    assert_eq!(status, 400);

    // A read-only link cannot push bundles.
    let (_, read_only) = fx.mint(json!({ "permissions": ["read"] })).await;
    let (status, _) = post_bundle(&fx, &read_only, "demo", &format!("ref=work:agents/{AGENT}/ro"), &repo.join("full.bundle")).await;
    assert_eq!(status, 403);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bundle_can_open_a_pull_request() {
    let fx = fixture!();
    let (_, token) = fx.mint(json!({})).await;
    let repo = fx.clone_demo(&token, "bundle-pr").await;
    fx.git_ok(&repo, &["checkout", "-q", "-b", "work"]).await;
    let tip = fx.commit(&repo, "pr.txt", "pr\n").await;
    fx.git_ok(&repo, &["bundle", "create", "-q", "pr.bundle", "origin/main..work"]).await;

    let query = "pr_base=main&pr_topic=from-bundle&pr_title=Opened%20from%20a%20bundle&pr_description=line%20one%0Aline%20two";
    let (status, report) = post_bundle(&fx, &token, "demo", query, &repo.join("pr.bundle")).await;
    assert_eq!(status, 200, "{report}");
    assert_eq!(report["refs"][0]["to"], "refs/for/main/from-bundle");

    let (_, pulls) = fx.forgejo("GET", &format!("/repos/{OWNER}/demo/pulls?state=open"), None).await;
    let pulls = pulls.as_array().unwrap();
    assert_eq!(pulls.len(), 1, "{pulls:?}");
    assert_eq!(pulls[0]["title"], "Opened from a bundle");
    assert_eq!(pulls[0]["body"], "line one\nline two");
    assert_eq!(pulls[0]["head"]["sha"], tip.as_str());
    assert_eq!(fx.forge_ref("demo", "refs/heads/work").await, None, "no branch is created for an AGit pull request");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pull_bundles_full_and_incremental() {
    let fx = fixture!();
    let (_, token) = fx.mint(json!({})).await;
    let dir = fx.scratch("bundle-pull");
    let base = format!("{}/-/bundle/{OWNER}/demo", fx.path_link(&token));

    // Full bundle: verifies and clones with stock git.
    let (status, bytes) = fx.http("GET", &base, &[], Vec::new()).await;
    assert_eq!(status, 200);
    assert!(bytes.starts_with(b"# v2 git bundle\n"));
    std::fs::write(dir.join("full.bundle"), &bytes).unwrap();
    fx.git_ok(&dir, &["clone", "-q", "full.bundle", "from-bundle"]).await;
    let clone = dir.join("from-bundle");
    let main_tip = fx.git_ok(&clone, &["rev-parse", "HEAD"]).await;
    assert_eq!(fx.forge_ref("demo", "refs/heads/main").await.as_deref(), Some(main_tip.as_str()));
    fx.git_ok(&clone, &["bundle", "verify", "-q", "../full.bundle"]).await;

    // Nothing new relative to what we have.
    let (status, _) = fx.http("GET", &format!("{base}?have={main_tip}"), &[], Vec::new()).await;
    assert_eq!(status, 409);

    // Put new history on the forge, then ask only for what is new.
    let work = fx.clone_demo(&token, "bundle-pull-src").await;
    fx.commit(&work, "new1.txt", "1\n").await;
    let new_tip = fx.commit(&work, "new2.txt", "2\n").await;
    fx.git_ok(&work, &["push", "-q", "origin", &format!("HEAD:refs/heads/agents/{AGENT}/news")]).await;

    let url = format!("{base}?have={main_tip}&ref=agents/{AGENT}/news");
    let (status, bytes) = fx.http("GET", &url, &[], Vec::new()).await;
    assert_eq!(status, 200);
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(400)]).into_owned();
    assert!(head.contains(&format!("-{main_tip}")), "incremental bundles name their prerequisite:\n{head}");
    std::fs::write(dir.join("inc.bundle"), &bytes).unwrap();
    fx.git_ok(&clone, &["bundle", "verify", "-q", "../inc.bundle"]).await;
    fx.git_ok(&clone, &["fetch", "-q", "../inc.bundle", &format!("refs/heads/agents/{AGENT}/news:refs/heads/news")]).await;
    assert_eq!(fx.git_ok(&clone, &["rev-parse", "news"]).await, new_tip);
    fx.git_ok(&clone, &["fsck", "--no-dangling"]).await;

    // A commit id the forge has never seen is ignored, not an error.
    let unknown = "1234567890123456789012345678901234567890";
    let (status, bytes) = fx.http("GET", &format!("{base}?have={unknown}&ref=main"), &[], Vec::new()).await;
    assert_eq!(status, 200);
    assert!(!String::from_utf8_lossy(&bytes[..200.min(bytes.len())]).contains(unknown));

    // No matching ref, and a repo outside the link.
    let (status, _) = fx.http("GET", &format!("{base}?ref=does-not-exist"), &[], Vec::new()).await;
    assert_eq!(status, 404);
    let (status, _) = fx.http("GET", &format!("{}/-/bundle/{OWNER}/secret", fx.path_link(&token)), &[], Vec::new()).await;
    assert_eq!(status, 403);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sha256_repositories_work_end_to_end() {
    let fx = fixture!();
    fx.create_repo("demo256", Some("sha256")).await;
    let (_, token) = fx.mint(json!({})).await;
    let dir = fx.scratch("sha256");
    let url = format!("{}/{OWNER}/demo256.git", fx.path_link(&token));
    fx.git_ok(&dir, &["clone", "-q", &url, "demo256"]).await;
    let repo = dir.join("demo256");
    assert_eq!(fx.git_ok(&repo, &["rev-parse", "--show-object-format"]).await, "sha256");

    // git push through the gateway.
    fx.git_ok(&repo, &["checkout", "-q", "-b", "work"]).await;
    let tip = fx.commit(&repo, "s.txt", "sha256\n").await;
    assert_eq!(tip.len(), 64);
    fx.git_ok(&repo, &["push", "-q", "origin", &format!("work:refs/heads/agents/{AGENT}/git")]).await;
    assert_eq!(fx.forge_ref("demo256", &format!("refs/heads/agents/{AGENT}/git")).await.as_deref(), Some(tip.as_str()));

    // Bundle push.
    fx.git_ok(&repo, &["bundle", "create", "-q", "w.bundle", "origin/main..work"]).await;
    let (status, report) = post_bundle(&fx, &token, "demo256", &format!("ref=work:agents/{AGENT}/bundle"), &repo.join("w.bundle")).await;
    assert_eq!(status, 200, "{report}");
    assert_eq!(fx.forge_ref("demo256", &format!("refs/heads/agents/{AGENT}/bundle")).await.as_deref(), Some(tip.as_str()));

    // Bundle pull is a v3 bundle that stock git accepts.
    let (status, bytes) = fx.http("GET", &format!("{}/-/bundle/{OWNER}/demo256", fx.path_link(&token)), &[], Vec::new()).await;
    assert_eq!(status, 200);
    assert!(bytes.starts_with(b"# v3 git bundle\n@object-format=sha256\n"));
    std::fs::write(dir.join("d.bundle"), &bytes).unwrap();
    fx.git_ok(&dir, &["clone", "-q", "d.bundle", "again"]).await;

    // A SHA-1 bundle is refused for a SHA-256 repository.
    let (_, sha1_token) = fx.mint(json!({})).await;
    let sha1_repo = fx.clone_demo(&sha1_token, "sha1-src").await;
    fx.git_ok(&sha1_repo, &["bundle", "create", "-q", "s1.bundle", "main"]).await;
    let (status, _) = post_bundle(&fx, &token, "demo256", &format!("ref=main:agents/{AGENT}/mixed"), &sha1_repo.join("s1.bundle")).await;
    assert_eq!(status, 400);
}
