//! Capability links: mint, resolve, list, revoke. Persisted as one JSON file,
//! rewritten atomically on every change. Tokens are never stored, only hashes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::config::Agent;
use crate::scope::grant::sane_refname;
use crate::scope::{glob, Grant, Permission, RepoName};
use crate::util::{hex, now};

use super::secret;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Link {
    pub id: String,
    /// SHA-256 of the token, hex.
    pub token_hash: String,
    pub agent: String,
    pub repos: Vec<String>,
    pub permissions: Vec<Permission>,
    pub push_refs: Vec<String>,
    #[serde(default)]
    pub label: Option<String>,
    pub created: u64,
    pub expires: u64,
    #[serde(default)]
    pub revoked: bool,
}

impl Link {
    pub fn live(&self, at: u64) -> bool {
        !self.revoked && at < self.expires
    }

    /// The link's grant, narrowed by what the agent is allowed today.
    pub fn grant(&self, agent: &Agent) -> Grant {
        Grant {
            agent: agent.name.clone(),
            link_id: Some(self.id.clone()),
            repo_layers: vec![agent.repos.clone(), self.repos.clone()],
            ref_layers: vec![agent.push_refs.clone(), self.push_refs.clone()],
            perms: self
                .permissions
                .iter()
                .copied()
                .filter(|p| agent.perms.contains(p))
                .collect(),
        }
    }

    /// What may be shown to anyone who can list links: no hash, no token.
    pub fn public_view(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "agent": self.agent,
            "repos": self.repos,
            "permissions": self.permissions,
            "push_refs": self.push_refs,
            "label": self.label,
            "created": self.created,
            "expires": self.expires,
            "revoked": self.revoked,
            "live": self.live(now()),
        })
    }
}

/// What an agent asks for. Every field is optional; omitted means "as much
/// as my agent config allows".
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MintRequest {
    #[serde(default)]
    pub repos: Option<Vec<String>>,
    #[serde(default)]
    pub permissions: Option<Vec<Permission>>,
    #[serde(default)]
    pub push_refs: Option<Vec<String>>,
    #[serde(default)]
    pub ttl_secs: Option<u64>,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Persisted {
    links: Vec<Link>,
}

pub struct LinkStore {
    path: PathBuf,
    /// Keyed by token hash.
    links: Mutex<BTreeMap<String, Link>>,
}

impl LinkStore {
    pub fn open(state_dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(state_dir).map_err(|e| format!("creating {}: {e}", state_dir.display()))?;
        let path = state_dir.join("links.json");
        let persisted: Persisted = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| format!("parsing {}: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Persisted::default(),
            Err(e) => return Err(format!("reading {}: {e}", path.display())),
        };
        let at = now();
        let links = persisted
            .links
            .into_iter()
            .filter(|l| l.expires > at)
            .map(|l| (l.token_hash.clone(), l))
            .collect();
        Ok(Self { path, links: Mutex::new(links) })
    }

    fn save(&self, links: &BTreeMap<String, Link>) -> Result<(), String> {
        let body = serde_json::to_vec_pretty(&Persisted { links: links.values().cloned().collect() })
            .map_err(|e| e.to_string())?;
        let tmp = self.path.with_extension("json.tmp");
        write_private(&tmp, &body).map_err(|e| format!("writing {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| format!("replacing {}: {e}", self.path.display()))
    }

    /// Mint a link for `agent`. Returns the stored record and the token,
    /// which exists only in this return value.
    pub fn mint(&self, agent: &Agent, req: MintRequest) -> Result<(Link, String), String> {
        let repos = match req.repos {
            Some(list) if !list.is_empty() => {
                for entry in &list {
                    check_repo_request(agent, entry)?;
                }
                list
            }
            _ => agent.repos.clone(),
        };
        let permissions: Vec<Permission> = match req.permissions {
            Some(list) if !list.is_empty() => {
                for p in &list {
                    if !agent.perms.contains(p) {
                        return Err(format!("permission '{}' is not granted to this agent", p.as_str()));
                    }
                }
                list
            }
            _ => agent.perms.iter().copied().collect(),
        };
        let push_refs = match req.push_refs {
            Some(list) if !list.is_empty() => {
                for pattern in &list {
                    if !sane_refname(&pattern.replace('*', "x")) {
                        return Err(format!("'{pattern}' is not a ref pattern under refs/"));
                    }
                }
                list
            }
            _ => agent.push_refs.clone(),
        };
        let ttl = req.ttl_secs.unwrap_or(agent.default_ttl_secs);
        if ttl == 0 || ttl > agent.max_ttl_secs {
            return Err(format!("ttl_secs must be between 1 and {}", agent.max_ttl_secs));
        }
        let label = req.label.map(|l| l.chars().filter(|c| !c.is_control()).take(120).collect());

        let token = secret::new_link_token();
        let at = now();
        let link = Link {
            id: secret::new_id("L"),
            token_hash: hex(&secret::hash(&token)),
            agent: agent.name.clone(),
            repos,
            permissions,
            push_refs,
            label,
            created: at,
            expires: at + ttl,
            revoked: false,
        };

        let mut links = self.links.lock().unwrap();
        links.retain(|_, l| l.expires > at);
        let live = links.values().filter(|l| l.agent == agent.name && l.live(at)).count();
        if live >= agent.max_links {
            return Err(format!("this agent already has {live} live links; revoke one first"));
        }
        links.insert(link.token_hash.clone(), link.clone());
        self.save(&links)?;
        Ok((link, token))
    }

    /// Look a token up. `None` for unknown, expired or revoked.
    pub fn resolve(&self, token: &str) -> Option<Link> {
        if !token.starts_with(secret::LINK_PREFIX) || token.len() > 128 {
            return None;
        }
        let key = hex(&secret::hash(token));
        let links = self.links.lock().unwrap();
        links.get(&key).filter(|l| l.live(now())).cloned()
    }

    /// Links of one agent, or all when `agent` is `None`.
    pub fn list(&self, agent: Option<&str>) -> Vec<Link> {
        let links = self.links.lock().unwrap();
        links
            .values()
            .filter(|l| agent.is_none_or(|a| l.agent == a))
            .cloned()
            .collect()
    }

    /// Revoke by id. With `agent` set, only that agent's links.
    pub fn revoke(&self, agent: Option<&str>, id: &str) -> Result<bool, String> {
        let mut links = self.links.lock().unwrap();
        let mut found = false;
        for link in links.values_mut() {
            if link.id == id && agent.is_none_or(|a| link.agent == a) {
                link.revoked = true;
                found = true;
            }
        }
        if found {
            self.save(&links)?;
        }
        Ok(found)
    }
}

/// A requested repo must be an exact name the agent's patterns cover, or
/// one of the agent's own patterns verbatim.
fn check_repo_request(agent: &Agent, entry: &str) -> Result<(), String> {
    if agent.repos.iter().any(|p| p == entry) {
        return Ok(());
    }
    let name = RepoName::parse(entry).ok_or(format!("'{entry}' is not owner/repo"))?;
    if agent.repos.iter().any(|p| glob::matches(&p.to_ascii_lowercase(), &name.full())) {
        Ok(())
    } else {
        Err(format!("'{entry}' is outside this agent's repositories"))
    }
}

#[cfg(unix)]
fn write_private(path: &Path, body: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(body)?;
    file.sync_all()
}

#[cfg(not(unix))]
fn write_private(path: &Path, body: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent() -> Agent {
        Agent {
            name: "claude".into(),
            secret_hash: [0; 32],
            forgejo_user: "agent-claude".into(),
            forgejo_token: "t".into(),
            repos: vec!["alex/*".into()],
            push_refs: vec!["refs/heads/agents/claude/*".into()],
            perms: Permission::DEFAULT.into_iter().collect(),
            default_ttl_secs: 600,
            max_ttl_secs: 3600,
            max_links: 2,
        }
    }

    fn store(name: &str) -> (LinkStore, PathBuf) {
        let dir = std::env::temp_dir().join(format!("fgw-links-{name}-{}", hex(&crate::util::random_bytes::<6>())));
        (LinkStore::open(&dir).unwrap(), dir)
    }

    #[test]
    fn mint_resolve_revoke() {
        let (s, _) = store("basic");
        let (link, token) = s.mint(&agent(), MintRequest::default()).unwrap();
        assert!(token.starts_with("fgl_"));
        assert_eq!(s.resolve(&token).unwrap().id, link.id);
        assert!(s.resolve("fgl_nope").is_none());
        assert!(s.resolve(&link.token_hash).is_none(), "the hash is not a token");
        assert!(s.revoke(Some("other"), &link.id).unwrap() == false);
        assert!(s.revoke(Some("claude"), &link.id).unwrap());
        assert!(s.resolve(&token).is_none());
    }

    #[test]
    fn survives_reopen_without_storing_the_token() {
        let (s, dir) = store("reopen");
        let (_, token) = s.mint(&agent(), MintRequest::default()).unwrap();
        let on_disk = std::fs::read_to_string(dir.join("links.json")).unwrap();
        assert!(!on_disk.contains(&token));
        let reopened = LinkStore::open(&dir).unwrap();
        assert!(reopened.resolve(&token).is_some());
    }

    #[test]
    fn requests_cannot_exceed_the_agent() {
        let (s, _) = store("limits");
        let a = agent();
        let bad_repo = MintRequest { repos: Some(vec!["eve/x".into()]), ..Default::default() };
        assert!(s.mint(&a, bad_repo).is_err());
        let bad_perm = MintRequest { permissions: Some(vec![Permission::Merge]), ..Default::default() };
        assert!(s.mint(&a, bad_perm).is_err());
        let bad_ttl = MintRequest { ttl_secs: Some(99_999), ..Default::default() };
        assert!(s.mint(&a, bad_ttl).is_err());
        let ok = MintRequest { repos: Some(vec!["alex/demo".into()]), permissions: Some(vec![Permission::Read]), ..Default::default() };
        let (link, _) = s.mint(&a, ok).unwrap();
        assert!(!link.grant(&a).has(Permission::Push));
    }

    #[test]
    fn wider_refs_in_a_link_are_still_capped_by_the_agent() {
        let (s, _) = store("refs");
        let a = agent();
        let req = MintRequest { push_refs: Some(vec!["refs/heads/*".into()]), ..Default::default() };
        let (link, _) = s.mint(&a, req).unwrap();
        let g = link.grant(&a);
        assert!(g.check_push_ref("refs/heads/main").is_err());
        assert!(g.check_push_ref("refs/heads/agents/claude/x").is_ok());
    }

    #[test]
    fn link_cap_and_config_narrowing() {
        let (s, _) = store("cap");
        let mut a = agent();
        let (link, _) = s.mint(&a, MintRequest::default()).unwrap();
        s.mint(&a, MintRequest::default()).unwrap();
        assert!(s.mint(&a, MintRequest::default()).is_err(), "max_links is 2");
        a.perms.remove(&Permission::Push);
        assert!(!link.grant(&a).has(Permission::Push), "config changes narrow old links");
    }
}
