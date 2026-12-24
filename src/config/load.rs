//! Read, validate and resolve the config file.

use std::collections::BTreeMap;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::scope::grant::sane_refname;
use crate::scope::{repo, Permission};

use super::schema::{AgentConfig, Config};
use super::settings::{Agent, Settings};

pub fn load(path: &Path) -> Result<Settings, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    let config: Config = serde_json::from_str(&text).map_err(|e| format!("parsing {}: {e}", path.display()))?;
    resolve(config)
}

pub fn resolve(config: Config) -> Result<Settings, String> {
    let public_url = check_url("public_url", &config.public_url, true)?;
    let forgejo_url = check_url("forgejo_url", &config.forgejo_url, false)?;
    if config.agents.is_empty() {
        return Err("no agents declared".into());
    }
    let mut agents = BTreeMap::new();
    for (name, agent) in &config.agents {
        agents.insert(name.clone(), resolve_agent(name, agent).map_err(|e| format!("agent '{name}': {e}"))?);
    }
    let admin_secret_hash = secret_hash("admin", &config.admin_secret_hash, &config.admin_secret_file, false)?;
    Ok(Settings {
        listen: config.listen,
        public_url,
        forgejo_url,
        state_dir: config.state_dir,
        admin_secret_hash,
        limits: config.limits,
        agents,
    })
}

fn check_url(key: &str, value: &str, allow_https: bool) -> Result<String, String> {
    let trimmed = value.trim_end_matches('/');
    let rest = if let Some(r) = trimmed.strip_prefix("http://") {
        r
    } else if let Some(r) = trimmed.strip_prefix("https://") {
        if !allow_https {
            return Err(format!(
                "{key}: the gateway speaks plain HTTP to Forgejo; point it at Forgejo's local address (http://127.0.0.1:3000)"
            ));
        }
        r
    } else {
        return Err(format!("{key}: must start with http:// or https://"));
    };
    if rest.is_empty() || rest.contains('/') || rest.contains('@') || rest.contains('?') {
        return Err(format!("{key}: expected scheme://host[:port] with no path"));
    }
    Ok(trimmed.to_string())
}

fn valid_agent_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn resolve_agent(name: &str, cfg: &AgentConfig) -> Result<Agent, String> {
    if !valid_agent_name(name) {
        return Err("names use lowercase letters, digits, '-' and '_'".into());
    }
    let secret_hash = secret_hash("agent", &cfg.secret_hash, &cfg.secret_file, true)?.expect("required");
    let forgejo_token = std::fs::read_to_string(&cfg.forgejo_token_file)
        .map_err(|e| format!("reading forgejo_token_file {}: {e}", cfg.forgejo_token_file.display()))?
        .trim()
        .to_string();
    if forgejo_token.is_empty() || forgejo_token.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control()) {
        return Err("forgejo_token_file is empty or holds more than one token".into());
    }
    if cfg.forgejo_user.is_empty() || cfg.forgejo_user.contains(':') {
        return Err("forgejo_user is empty or contains ':'".into());
    }
    if cfg.repos.is_empty() {
        return Err("no repos listed".into());
    }
    for pattern in &cfg.repos {
        if !repo::valid_pattern(pattern) {
            return Err(format!("repo pattern '{pattern}' is not owner/repo or owner/*"));
        }
    }
    let push_refs = cfg
        .push_refs
        .clone()
        .unwrap_or_else(|| vec![format!("refs/heads/agents/{name}/*")]);
    for pattern in &push_refs {
        if !sane_refname(&pattern.replace('*', "x")) {
            return Err(format!("push ref pattern '{pattern}' is not a ref under refs/"));
        }
    }
    let perms = cfg
        .permissions
        .clone()
        .unwrap_or_else(|| Permission::DEFAULT.to_vec())
        .into_iter()
        .collect();
    if cfg.max_ttl_secs == 0 || cfg.default_ttl_secs == 0 {
        return Err("ttl values must be above zero".into());
    }
    Ok(Agent {
        name: name.to_string(),
        secret_hash,
        forgejo_user: cfg.forgejo_user.clone(),
        forgejo_token,
        repos: cfg.repos.clone(),
        push_refs,
        perms,
        default_ttl_secs: cfg.default_ttl_secs.min(cfg.max_ttl_secs),
        max_ttl_secs: cfg.max_ttl_secs,
        max_links: cfg.max_links,
    })
}

/// A secret is declared either as its hash (inline) or as a file holding the secret.
fn secret_hash(
    what: &str,
    inline_hash: &Option<String>,
    file: &Option<std::path::PathBuf>,
    required: bool,
) -> Result<Option<[u8; 32]>, String> {
    match (inline_hash, file) {
        (Some(_), Some(_)) => Err(format!("{what}: give secret_hash or secret_file, not both")),
        (Some(hex), None) => parse_hash(hex).map(Some).ok_or(format!("{what}: secret_hash is not 64 hex characters")),
        (None, Some(path)) => {
            let secret = std::fs::read_to_string(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
            let secret = secret.trim();
            if secret.len() < 32 {
                return Err(format!("{what}: the secret in {} is shorter than 32 characters", path.display()));
            }
            Ok(Some(Sha256::digest(secret.as_bytes()).into()))
        }
        (None, None) if required => Err(format!("{what}: needs secret_hash or secret_file")),
        (None, None) => Ok(None),
    }
}

fn parse_hash(hex: &str) -> Option<[u8; 32]> {
    let hex = hex.trim();
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(dir: &Path) -> serde_json::Value {
        std::fs::write(dir.join("tok"), "abc123\n").unwrap();
        serde_json::json!({
            "public_url": "https://gw.example.org/",
            "forgejo_url": "http://127.0.0.1:3000",
            "state_dir": dir,
            "agents": { "claude": {
                "secret_hash": "a".repeat(64),
                "forgejo_user": "agent-claude",
                "forgejo_token_file": dir.join("tok"),
                "repos": ["alex/*"]
            }}
        })
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("fgw-cfg-{name}-{}", crate::util::hex(&crate::util::random_bytes::<6>())));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults() {
        let dir = tmp("defaults");
        let s = resolve(serde_json::from_value(base(&dir)).unwrap()).unwrap();
        let a = &s.agents["claude"];
        assert_eq!(s.public_url, "https://gw.example.org");
        assert_eq!(s.public_authority(), "gw.example.org");
        assert_eq!(a.push_refs, vec!["refs/heads/agents/claude/*"]);
        assert!(a.perms.contains(&Permission::Push) && !a.perms.contains(&Permission::Merge));
        assert_eq!(a.forgejo_token, "abc123");
    }

    #[test]
    fn unknown_keys_and_bad_values_are_errors() {
        let dir = tmp("bad");
        let mut v = base(&dir);
        v["agents"]["claude"]["repoz"] = serde_json::json!(["x/y"]);
        assert!(serde_json::from_value::<Config>(v).is_err());

        let mut v = base(&dir);
        v["forgejo_url"] = "https://forge.example.org".into();
        assert!(resolve(serde_json::from_value(v).unwrap()).is_err());

        let mut v = base(&dir);
        v["agents"]["claude"]["repos"] = serde_json::json!(["justaname"]);
        assert!(resolve(serde_json::from_value(v).unwrap()).is_err());

        let mut v = base(&dir);
        v["agents"]["claude"]["push_refs"] = serde_json::json!(["heads/x"]);
        assert!(resolve(serde_json::from_value(v).unwrap()).is_err());

        let mut v = base(&dir);
        v["agents"]["claude"]["secret_hash"] = serde_json::Value::Null;
        assert!(resolve(serde_json::from_value(v).unwrap()).is_err(), "a secret is required");
    }
}
