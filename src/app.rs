//! Everything a request handler needs, built once at startup.

use std::sync::Arc;

use crate::config::{Agent, Settings};
use crate::http::Upstream;
use crate::scope::Grant;
use crate::state::{secret, LinkStore, Staging};
use crate::util::ct_eq;

pub struct App {
    pub settings: Settings,
    pub links: LinkStore,
    pub staging: Staging,
    pub upstream: Upstream,
}

/// Who is calling and what they may do.
pub struct Caller<'a> {
    pub grant: Grant,
    pub agent: &'a Agent,
}

impl App {
    pub fn new(settings: Settings) -> Result<Arc<Self>, String> {
        let links = LinkStore::open(&settings.state_dir)?;
        let staging = Staging::open(
            &settings.state_dir,
            settings.limits.staging_ttl_secs,
            settings.limits.max_bundle_bytes,
        )?;
        let upstream = Upstream::new(&settings.forgejo_url);
        Ok(Arc::new(Self { settings, links, staging, upstream }))
    }

    /// Resolve a link token to a caller. The agent must still be configured.
    pub fn link_caller(&self, token: &str) -> Option<Caller<'_>> {
        let link = self.links.resolve(token)?;
        let agent = self.settings.agents.get(&link.agent)?;
        Some(Caller { grant: link.grant(agent), agent })
    }

    /// Resolve an agent secret to a caller with the agent's full grant.
    pub fn agent_caller(&self, candidate: &str) -> Option<Caller<'_>> {
        if !candidate.starts_with(secret::AGENT_PREFIX) && candidate.len() < 32 {
            return None;
        }
        let digest = secret::hash(candidate);
        let mut found = None;
        for agent in self.settings.agents.values() {
            if ct_eq(&agent.secret_hash, &digest) {
                found = Some(agent);
            }
        }
        found.map(|agent| Caller { grant: agent.grant(), agent })
    }

    pub fn is_admin(&self, candidate: &str) -> bool {
        match &self.settings.admin_secret_hash {
            Some(hash) => ct_eq(hash, &secret::hash(candidate)),
            None => false,
        }
    }

    /// The URLs an agent needs for one link token.
    pub fn link_urls(&self, token: &str) -> serde_json::Value {
        let s = &self.settings;
        serde_json::json!({
            "path_form": format!("{}/c/{}/", s.public_url, token),
            "git_clone_example": format!("{}/c/{}/OWNER/REPO.git", s.public_url, token),
            "credential_form": format!("{}://link:{}@{}", s.public_scheme(), token, s.public_authority()),
            "api_base": format!("{}/c/{}/api/v1", s.public_url, token),
            "bundle_endpoint": format!("{}/c/{}/-/bundle/OWNER/REPO", s.public_url, token),
            "how": {
                "git": "git clone <path_form>OWNER/REPO.git, or use credential_form as the host part",
                "fj": "fj -H <credential_form> ... (fj ignores path prefixes, so it needs the credential form)",
                "curl": "curl <api_base>/repos/OWNER/REPO",
            }
        })
    }
}
