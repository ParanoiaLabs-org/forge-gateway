//! The link operations themselves, shared by REST and MCP.

use serde_json::{json, Value};

use crate::app::{App, Caller};
use crate::audit;
use crate::state::MintRequest;

/// What a caller may do, as JSON. Works for links and for agent secrets.
pub fn describe_grant(caller: &Caller<'_>) -> Value {
    let g = &caller.grant;
    json!({
        "agent": g.agent,
        "link": g.link_id,
        "forgejo_user": caller.agent.forgejo_user,
        "repos": g.repo_layers.last(),
        "repos_must_also_match": if g.repo_layers.len() > 1 { g.repo_layers.first().cloned() } else { None },
        "permissions": g.perms.iter().map(|p| p.as_str()).collect::<Vec<_>>(),
        "push_refs": g.ref_layers.last(),
        "push_refs_must_also_match": if g.ref_layers.len() > 1 { g.ref_layers.first().cloned() } else { None },
    })
}

pub fn whoami(app: &App, caller: &Caller<'_>) -> Value {
    let mut out = describe_grant(caller);
    out["link_ttl_secs"] = json!({ "default": caller.agent.default_ttl_secs, "max": caller.agent.max_ttl_secs });
    out["gateway"] = json!({ "public_url": app.settings.public_url, "version": crate::VERSION });
    out
}

pub fn mint(app: &App, caller: &Caller<'_>, req: MintRequest) -> Result<Value, String> {
    let (link, token) = app.links.mint(caller.agent, req)?;
    audit::log("link.minted", json!({
        "agent": link.agent, "link": link.id, "repos": link.repos,
        "permissions": link.permissions, "expires": link.expires,
    }));
    let mut out = link.public_view();
    out["token"] = json!(token);
    out["urls"] = app.link_urls(&token);
    out["note"] = json!("The token is shown once. Anyone holding a URL that contains it can use it until it expires or is revoked.");
    Ok(out)
}

pub fn list_links(app: &App, caller: &Caller<'_>) -> Value {
    let links: Vec<Value> = app
        .links
        .list(Some(&caller.agent.name))
        .iter()
        .map(|l| l.public_view())
        .collect();
    json!({ "links": links })
}

pub fn revoke(app: &App, caller: &Caller<'_>, id: &str) -> Result<Value, String> {
    if app.links.revoke(Some(&caller.agent.name), id)? {
        audit::log("link.revoked", json!({ "by": caller.agent.name, "link": id }));
        Ok(json!({ "revoked": id }))
    } else {
        Err(format!("no link '{id}' belongs to this agent"))
    }
}
