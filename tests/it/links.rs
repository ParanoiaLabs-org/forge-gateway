//! Link bookkeeping over REST: whoami, list, admin.

use serde_json::json;

use crate::fixture;
use crate::harness::{AGENT, BOT, OWNER};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whoami_listing_and_admin() {
    let fx = fixture!();

    let (status, me) = fx.agent("GET", "whoami", None).await;
    assert_eq!(status, 200);
    assert_eq!(me["agent"], AGENT);
    assert_eq!(me["forgejo_user"], BOT);
    assert_eq!(me["push_refs"][0], format!("refs/heads/agents/{AGENT}/*"));

    let (id, token) = fx.mint(json!({ "repos": [format!("{OWNER}/demo")], "permissions": ["read"], "label": "for the test" })).await;

    // A link can describe itself.
    let (status, about) = fx.http_json("GET", &format!("{}/-/whoami", fx.path_link(&token)), &[], None).await;
    assert_eq!(status, 200);
    assert_eq!(about["link"], id.as_str());
    assert_eq!(about["permissions"], json!(["read"]));

    // Listings never contain the token or its hash.
    let (status, listing) = fx.agent("GET", "links", None).await;
    assert_eq!(status, 200);
    let text = listing.to_string();
    assert!(text.contains(&id) && text.contains("for the test"));
    assert!(!text.contains(&token) && !text.contains("token_hash"));

    // Wrong or missing secret.
    let (status, _) = fx.http_json("GET", &format!("{}/agent/v1/links", fx.gw_url), &[], None).await;
    assert_eq!(status, 401);
    let (status, _) = fx.http_json("GET", &format!("{}/agent/v1/links", fx.gw_url), &[("authorization", "Bearer fga_wrongwrongwrongwrongwrongwrongwrong")], None).await;
    assert_eq!(status, 401);
    // A link token is not an agent secret: it cannot mint more links.
    let as_link = format!("Bearer {token}");
    let (status, _) = fx.http_json("POST", &format!("{}/agent/v1/links", fx.gw_url), &[("authorization", &as_link)], Some(json!({}))).await;
    assert_eq!(status, 401);

    // Admin sees and revokes any link; the agent secret is not the admin secret.
    let admin = format!("Bearer {}", fx.admin_secret);
    let (status, all) = fx.http_json("GET", &format!("{}/admin/v1/links", fx.gw_url), &[("authorization", &admin)], None).await;
    assert_eq!(status, 200);
    assert!(all.to_string().contains(&id));
    let as_agent = format!("Bearer {}", fx.agent_secret);
    let (status, _) = fx.http_json("GET", &format!("{}/admin/v1/links", fx.gw_url), &[("authorization", &as_agent)], None).await;
    assert_eq!(status, 401);
    let (status, _) = fx.http_json("DELETE", &format!("{}/admin/v1/links/{id}", fx.gw_url), &[("authorization", &admin)], None).await;
    assert_eq!(status, 200);
    let (status, _) = fx.http_json("GET", &format!("{}/-/whoami", fx.path_link(&token)), &[], None).await;
    assert_eq!(status, 403, "revoked by admin");

    // Links survive a restart of the store without the token being on disk.
    let (_, kept) = fx.mint(json!({})).await;
    let on_disk = std::fs::read_to_string(fx.dir.join("state/links.json")).unwrap();
    assert!(!on_disk.contains(&kept));
    assert!(fx.app.links.resolve(&kept).is_some());
}
