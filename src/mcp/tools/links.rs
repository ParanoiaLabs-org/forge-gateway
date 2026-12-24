//! whoami and the link tools.

use serde_json::{json, Value};

use crate::agentapi::ops;
use crate::app::{App, Caller};
use crate::state::MintRequest;

use super::{object, str_arg, Tool};

pub fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "whoami",
            description: "Show which agent you are, the Forgejo account you act as, the repositories and refs you may touch, and your permissions.",
            schema: || object(json!({}), &[]),
        },
        Tool {
            name: "mint_link",
            description: "Mint a short-lived link for git, fj or curl. Returns URLs with a fresh token: a path form (git clone <path_form>OWNER/REPO.git) and a credential form (fj -H <credential_form>). Ask for the narrowest scope the job needs. The token is shown once.",
            schema: || object(json!({
                "repos": { "type": "array", "items": { "type": "string" }, "description": "owner/repo names. Omit for everything you are allowed." },
                "permissions": { "type": "array", "items": { "type": "string", "enum": ["read", "push", "pulls", "issues", "merge"] }, "description": "Omit for all you are allowed." },
                "push_refs": { "type": "array", "items": { "type": "string" }, "description": "Narrow which refs this link may push, e.g. refs/heads/agents/NAME/fix-*." },
                "ttl_secs": { "type": "integer", "minimum": 1, "description": "Lifetime in seconds. Omit for the default." },
                "label": { "type": "string", "description": "A note on what the link is for." },
            }), &[]),
        },
        Tool {
            name: "list_links",
            description: "List your links with their scope and expiry. Tokens are never shown again.",
            schema: || object(json!({}), &[]),
        },
        Tool {
            name: "revoke_link",
            description: "Revoke one of your links now.",
            schema: || object(json!({ "id": { "type": "string" } }), &["id"]),
        },
    ]
}

pub fn call(app: &App, caller: &Caller<'_>, name: &str, args: Value) -> Result<Value, String> {
    match name {
        "whoami" => Ok(ops::whoami(app, caller)),
        "mint_link" => {
            let req: MintRequest = serde_json::from_value(args).map_err(|e| format!("bad arguments: {e}"))?;
            ops::mint(app, caller, req)
        }
        "list_links" => Ok(ops::list_links(app, caller)),
        "revoke_link" => ops::revoke(app, caller, str_arg(&args, "id")?),
        _ => unreachable!("dispatched by name"),
    }
}
