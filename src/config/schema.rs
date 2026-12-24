//! The on-disk shape. Unknown keys are errors, so a typo cannot silently
//! widen or drop a rule.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Deserialize;

use crate::scope::Permission;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Address to listen on, plain HTTP. Put a TLS reverse proxy in front.
    #[serde(default = "default_listen")]
    pub listen: String,
    /// The address agents reach the gateway at, e.g. `https://git-gw.example.org`.
    pub public_url: String,
    /// Forgejo's own HTTP address as seen from the gateway, e.g. `http://127.0.0.1:3000`.
    pub forgejo_url: String,
    /// Where minted links and staged bundles live.
    pub state_dir: PathBuf,
    /// SHA-256 (hex) of the admin secret, inline.
    #[serde(default)]
    pub admin_secret_hash: Option<String>,
    /// File holding the admin secret itself.
    #[serde(default)]
    pub admin_secret_file: Option<PathBuf>,
    #[serde(default)]
    pub limits: Limits,
    pub agents: BTreeMap<String, AgentConfig>,
}

fn default_listen() -> String {
    "127.0.0.1:8787".into()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentConfig {
    /// SHA-256 (hex) of the agent secret, inline. Safe to keep in a Nix store.
    #[serde(default)]
    pub secret_hash: Option<String>,
    /// File holding the agent secret itself (sops, agenix, systemd credential).
    #[serde(default)]
    pub secret_file: Option<PathBuf>,
    /// The Forgejo bot account this agent acts as.
    pub forgejo_user: String,
    /// File holding that account's Forgejo access token.
    pub forgejo_token_file: PathBuf,
    /// Repositories the agent may touch: `owner/repo` or `owner/*`.
    pub repos: Vec<String>,
    /// Refs a push may create, move or delete. Default `refs/heads/agents/<name>/*`.
    #[serde(default)]
    pub push_refs: Option<Vec<String>>,
    /// Default read, push, pulls, issues. `merge` only if listed.
    #[serde(default)]
    pub permissions: Option<Vec<Permission>>,
    #[serde(default = "default_ttl")]
    pub default_ttl_secs: u64,
    #[serde(default = "max_ttl")]
    pub max_ttl_secs: u64,
    #[serde(default = "max_links")]
    pub max_links: usize,
}

fn default_ttl() -> u64 {
    3600
}
fn max_ttl() -> u64 {
    86_400
}
fn max_links() -> usize {
    64
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    /// Largest bundle accepted or produced, in bytes.
    pub max_bundle_bytes: u64,
    /// Largest bundle returned inline (base64) from an MCP tool.
    pub max_inline_bundle_bytes: u64,
    /// Largest single chunk an MCP upload call may carry, after decoding.
    pub max_chunk_bytes: u64,
    /// How long a staged upload or download is kept.
    pub staging_ttl_secs: u64,
    /// Cap on the ref-command part of a push, in bytes.
    pub max_command_bytes: usize,
    /// Cap on an MCP or REST JSON request body.
    pub max_json_bytes: usize,
    /// Cap on an API response body returned through the MCP `api` tool.
    pub max_api_response_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_bundle_bytes: 2 * 1024 * 1024 * 1024,
            max_inline_bundle_bytes: 4 * 1024 * 1024,
            max_chunk_bytes: 8 * 1024 * 1024,
            staging_ttl_secs: 3600,
            max_command_bytes: 1024 * 1024,
            max_json_bytes: 16 * 1024 * 1024,
            max_api_response_bytes: 256 * 1024,
        }
    }
}
