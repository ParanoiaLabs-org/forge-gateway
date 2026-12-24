//! The real `fj` against a credential-form link, with no key stored.

use serde_json::json;

use crate::fixture;
use crate::harness::{text, BOT, OWNER};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fj_works_with_a_link_and_no_key() {
    let Some(fj) = std::env::var("FJ_BIN").ok() else {
        eprintln!("skipped: set FJ_BIN to run this test");
        return;
    };
    let fx = fixture!();
    let (_, token) = fx.mint(json!({})).await;
    let link = fx.credential_link(&token);
    let dir = fx.scratch("fj");

    let out = fx.run(&fj, &dir, &["-H", &link, "whoami"]).await;
    assert!(out.status.success() && text(&out).contains(BOT), "whoami:\n{}", text(&out));

    let out = fx.run(&fj, &dir, &["-H", &link, "repo", "view", &format!("{OWNER}/demo")]).await;
    assert!(out.status.success() && text(&out).contains("alex/demo"), "repo view:\n{}", text(&out));

    let out = fx
        .run(&fj, &dir, &["-H", &link, "issue", "create", "-r", &format!("{OWNER}/demo"), "Filed with fj", "--body", "through a link"])
        .await;
    assert!(out.status.success(), "issue create:\n{}", text(&out));
    let (_, issues) = fx.forgejo("GET", &format!("/repos/{OWNER}/demo/issues?state=open&type=issues"), None).await;
    let issues = issues.as_array().unwrap();
    assert!(issues.iter().any(|i| i["title"] == "Filed with fj" && i["user"]["login"] == BOT), "{issues:?}");

    // Outside the link's scope fj gets the gateway's refusal.
    let out = fx.run(&fj, &dir, &["-H", &link, "repo", "view", &format!("{OWNER}/secret")]).await;
    assert!(!out.status.success());

    // Inside a clone made with the credential link, fj finds host and repo by itself.
    let url = format!("{link}/{OWNER}/demo.git");
    fx.git_ok(&dir, &["clone", "-q", &url, "demo"]).await;
    let out = fx.run(&fj, &dir.join("demo"), &["issue", "search"]).await;
    assert!(out.status.success() && text(&out).contains("Filed with fj"), "issue search in clone:\n{}", text(&out));

    // No key file was written for the gateway host.
    let keys = fx.dir.join("home/xdg-data/forgejo-cli/keys.json");
    if let Ok(content) = std::fs::read_to_string(keys) {
        assert!(!content.contains(&token));
    }
}
