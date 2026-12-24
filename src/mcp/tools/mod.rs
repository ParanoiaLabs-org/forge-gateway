//! The tool catalogue and dispatch. Each tool lives beside its schema.

pub mod api;
pub mod bundles;
pub mod links;

use serde_json::{json, Value};

use crate::app::{App, Caller};

/// One tool: name, description, JSON schema of its arguments.
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn catalogue() -> Vec<Tool> {
    let mut all = links::tools();
    all.extend(bundles::tools());
    all.extend(api::tools());
    all
}

pub fn list() -> Value {
    catalogue()
        .into_iter()
        .map(|t| json!({ "name": t.name, "description": t.description, "inputSchema": (t.schema)() }))
        .collect()
}

pub fn exists(name: &str) -> bool {
    catalogue().iter().any(|t| t.name == name)
}

pub async fn call(app: &App, caller: &Caller<'_>, name: &str, args: Value) -> Result<Value, String> {
    match name {
        "whoami" | "mint_link" | "list_links" | "revoke_link" => links::call(app, caller, name, args),
        "bundle_upload_begin" | "bundle_upload_chunk" | "bundle_push" | "bundle_pull" | "bundle_read" | "staged_delete" => {
            bundles::call(app, caller, name, args).await
        }
        "api" | "list_repos" => api::call(app, caller, name, args).await,
        _ => Err(format!("unknown tool '{name}'")),
    }
}

/// An object schema with the given properties and required keys.
pub fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

pub fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string argument '{key}'"))
}
