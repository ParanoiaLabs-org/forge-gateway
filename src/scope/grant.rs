//! A grant is the answer to "what may this caller do", already narrowed to
//! the agent's current config. Both links and agent secrets resolve to one.

use std::collections::BTreeSet;

use super::glob;
use super::perm::Permission;
use super::repo::RepoName;

#[derive(Debug, Clone)]
pub struct Grant {
    /// Agent the caller acts as.
    pub agent: String,
    /// Link id, or `None` when the caller used the agent secret itself.
    pub link_id: Option<String>,
    /// Each inner list is one layer; a repo must match every layer.
    pub repo_layers: Vec<Vec<String>>,
    /// Same layering for refs a push may create, move or delete.
    pub ref_layers: Vec<Vec<String>>,
    pub perms: BTreeSet<Permission>,
}

/// Why a ref update was refused, in words a git client can show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefDenied(pub String);

impl Grant {
    pub fn has(&self, perm: Permission) -> bool {
        self.perms.contains(&perm)
    }

    pub fn allows_repo(&self, repo: &RepoName) -> bool {
        let full = repo.full();
        !self.repo_layers.is_empty()
            && self
                .repo_layers
                .iter()
                .all(|layer| layer.iter().any(|p| glob::matches(&p.to_ascii_lowercase(), &full)))
    }

    /// May this caller update `refname` with a push?
    pub fn check_push_ref(&self, refname: &str) -> Result<(), RefDenied> {
        if !sane_refname(refname) {
            return Err(RefDenied("not a valid ref name".into()));
        }
        if refname.starts_with("refs/for/") {
            return if self.has(Permission::Pulls) {
                Ok(())
            } else {
                Err(RefDenied("this link may not open pull requests".into()))
            };
        }
        if !self.has(Permission::Push) {
            return Err(RefDenied("this link may not push".into()));
        }
        let allowed = !self.ref_layers.is_empty()
            && self.ref_layers.iter().all(|layer| glob::matches_any(layer, refname));
        if allowed {
            Ok(())
        } else {
            Err(RefDenied(format!("outside this agent's refs ({})", self.ref_summary())))
        }
    }

    /// The narrowest layer, for messages.
    pub fn ref_summary(&self) -> String {
        self.ref_layers
            .last()
            .map(|l| l.join(", "))
            .unwrap_or_else(|| "none".into())
    }
}

/// Reject names git itself would reject, before they reach pattern matching.
pub fn sane_refname(name: &str) -> bool {
    name.starts_with("refs/")
        && name.len() <= 1024
        && !name.ends_with('/')
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("//")
        && !name.contains("@{")
        && !name
            .bytes()
            .any(|b| b < 0x20 || b == 0x7f || matches!(b, b' ' | b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(perms: &[Permission]) -> Grant {
        Grant {
            agent: "claude".into(),
            link_id: Some("L1".into()),
            repo_layers: vec![vec!["alex/*".into()], vec!["alex/demo".into()]],
            ref_layers: vec![vec!["refs/heads/agents/claude/*".into()]],
            perms: perms.iter().copied().collect(),
        }
    }

    #[test]
    fn repo_must_match_every_layer() {
        let g = grant(&[Permission::Read]);
        assert!(g.allows_repo(&RepoName::parse("alex/demo").unwrap()));
        assert!(g.allows_repo(&RepoName::parse("Alex/Demo.git").unwrap()));
        assert!(!g.allows_repo(&RepoName::parse("alex/other").unwrap()));
        assert!(!g.allows_repo(&RepoName::parse("eve/demo").unwrap()));
    }

    #[test]
    fn empty_layers_allow_nothing() {
        let mut g = grant(&[Permission::Read, Permission::Push]);
        g.repo_layers.clear();
        g.ref_layers.clear();
        assert!(!g.allows_repo(&RepoName::parse("alex/demo").unwrap()));
        assert!(g.check_push_ref("refs/heads/agents/claude/x").is_err());
    }

    #[test]
    fn push_refs() {
        let g = grant(&[Permission::Push]);
        assert!(g.check_push_ref("refs/heads/agents/claude/fix").is_ok());
        assert!(g.check_push_ref("refs/heads/main").is_err());
        assert!(g.check_push_ref("refs/tags/v1").is_err());
        assert!(g.check_push_ref("refs/for/main/topic").is_err(), "no pulls permission");
        assert!(g.check_push_ref("refs/heads/agents/claude/../../main").is_err());
        assert!(g.check_push_ref("HEAD").is_err());
    }

    #[test]
    fn agit_needs_pulls_only() {
        let g = grant(&[Permission::Pulls]);
        assert!(g.check_push_ref("refs/for/main/topic").is_ok());
        assert!(g.check_push_ref("refs/heads/agents/claude/fix").is_err());
    }

    #[test]
    fn refname_sanity() {
        assert!(sane_refname("refs/heads/a/b"));
        assert!(!sane_refname("refs/heads/a b"));
        assert!(!sane_refname("refs/heads/a.lock"));
        assert!(!sane_refname("refs/heads/a\nb"));
        assert!(!sane_refname("refs/heads/"));
        assert!(!sane_refname("refs/heads/*"));
    }
}
