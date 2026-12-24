//! Config after validation, with secrets loaded.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::scope::{Grant, Permission};

use super::schema::Limits;

#[derive(Debug, Clone)]
pub struct Agent {
    pub name: String,
    /// SHA-256 of the agent secret.
    pub secret_hash: [u8; 32],
    pub forgejo_user: String,
    pub forgejo_token: String,
    pub repos: Vec<String>,
    pub push_refs: Vec<String>,
    pub perms: BTreeSet<Permission>,
    pub default_ttl_secs: u64,
    pub max_ttl_secs: u64,
    pub max_links: usize,
}

impl Agent {
    /// The full grant, used when the agent authenticates with its own secret.
    pub fn grant(&self) -> Grant {
        Grant {
            agent: self.name.clone(),
            link_id: None,
            repo_layers: vec![self.repos.clone()],
            ref_layers: vec![self.push_refs.clone()],
            perms: self.perms.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub listen: String,
    /// No trailing slash.
    pub public_url: String,
    /// No trailing slash.
    pub forgejo_url: String,
    pub state_dir: PathBuf,
    pub admin_secret_hash: Option<[u8; 32]>,
    pub limits: Limits,
    pub agents: BTreeMap<String, Agent>,
}

impl Settings {
    /// Host (and port) part of `public_url`, for credential-form links.
    pub fn public_authority(&self) -> &str {
        self.public_url
            .split_once("://")
            .map(|(_, rest)| rest)
            .unwrap_or(&self.public_url)
    }

    pub fn public_scheme(&self) -> &str {
        self.public_url.split_once("://").map(|(s, _)| s).unwrap_or("https")
    }
}
