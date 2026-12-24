//! Which Forgejo API calls a grant may make.
//!
//! The table is an allowlist. Anything that could move a ref outside the
//! agent's namespace through the API (file contents, branches, tags,
//! releases) is simply absent, so those go through git, where refs are
//! checked.

use super::grant::Grant;
use super::perm::Permission;
use super::repo::RepoName;
use crate::util::percent_decode;

#[derive(Debug, PartialEq, Eq)]
pub enum ApiDecision {
    Allow,
    Deny(String),
}

fn deny(msg: impl Into<String>) -> ApiDecision {
    ApiDecision::Deny(msg.into())
}

/// Readable without naming a repository.
const GLOBAL_GET: &[&[&str]] = &[
    &["version"],
    &["user"],
    &["settings", "api"],
    &["settings", "ui"],
    &["settings", "repository"],
    &["settings", "attachment"],
];

/// Never readable through a link, even with `read`.
const REPO_GET_DENY: &[&[&str]] = &[
    &["hooks"],
    &["keys"],
    &["push_mirrors"],
    &["actions", "secrets"],
    &["actions", "variables"],
    &["actions", "runners"],
];

/// Writes: method, path under `repos/{owner}/{repo}/` (`{}` is one segment), permission.
const REPO_WRITE: &[(&str, &[&str], Permission)] = &[
    ("POST", &["issues"], Permission::Issues),
    ("PATCH", &["issues", "{}"], Permission::Issues),
    ("POST", &["issues", "{}", "comments"], Permission::Issues),
    ("PATCH", &["issues", "comments", "{}"], Permission::Issues),
    ("DELETE", &["issues", "comments", "{}"], Permission::Issues),
    ("POST", &["issues", "{}", "labels"], Permission::Issues),
    ("PUT", &["issues", "{}", "labels"], Permission::Issues),
    ("DELETE", &["issues", "{}", "labels", "{}"], Permission::Issues),
    ("POST", &["issues", "{}", "reactions"], Permission::Issues),
    ("DELETE", &["issues", "{}", "reactions"], Permission::Issues),
    ("POST", &["issues", "comments", "{}", "reactions"], Permission::Issues),
    ("DELETE", &["issues", "comments", "{}", "reactions"], Permission::Issues),
    ("POST", &["pulls"], Permission::Pulls),
    ("PATCH", &["pulls", "{}"], Permission::Pulls),
    ("POST", &["pulls", "{}", "reviews"], Permission::Pulls),
    ("POST", &["pulls", "{}", "reviews", "{}"], Permission::Pulls),
    ("POST", &["pulls", "{}", "reviews", "{}", "comments"], Permission::Pulls),
    ("POST", &["pulls", "{}", "requested_reviewers"], Permission::Pulls),
    ("DELETE", &["pulls", "{}", "requested_reviewers"], Permission::Pulls),
    ("POST", &["pulls", "{}", "merge"], Permission::Merge),
    ("DELETE", &["pulls", "{}", "merge"], Permission::Merge),
];

fn segs_match(pattern: &[&str], segs: &[String]) -> bool {
    pattern.len() == segs.len()
        && pattern
            .iter()
            .zip(segs)
            .all(|(p, s)| (*p == "{}" && !s.is_empty()) || *p == s)
}

fn starts_with(prefix: &[&str], segs: &[String]) -> bool {
    segs.len() >= prefix.len() && prefix.iter().zip(segs).all(|(p, s)| *p == s)
}

/// Decode and check the path below `/api/v1/`. `None` means the path is
/// malformed (bad escapes, dot segments, encoded slashes, empty segments).
pub fn split_path(rest: &str) -> Option<Vec<String>> {
    let rest = rest.trim_end_matches('/');
    if rest.is_empty() {
        return None;
    }
    rest.split('/')
        .map(|raw| {
            let seg = percent_decode(raw)?;
            let bad = seg.is_empty()
                || seg == "."
                || seg == ".."
                || seg.contains('/')
                || seg.contains('\\')
                || seg.bytes().any(|b| b < 0x20 || b == 0x7f);
            (!bad).then_some(seg)
        })
        .collect()
}

/// Decide one API request. `rest` is the raw path below `/api/v1/`.
pub fn decide(grant: &Grant, method: &str, rest: &str) -> ApiDecision {
    let Some(segs) = split_path(rest) else {
        return deny("malformed API path");
    };
    let is_get = method == "GET" || method == "HEAD";

    if segs[0] != "repos" {
        let refs: Vec<&str> = segs.iter().map(String::as_str).collect();
        return if is_get && GLOBAL_GET.iter().any(|p| *p == refs.as_slice()) {
            ApiDecision::Allow
        } else {
            deny("only repository endpoints under repos/{owner}/{repo} are open through the gateway")
        };
    }

    if segs.len() < 3 {
        return deny("name a repository: repos/{owner}/{repo}/...");
    }
    let Some(repo) = RepoName::new(&segs[1], &segs[2]) else {
        return deny("not a valid repository name");
    };
    if !grant.allows_repo(&repo) {
        return deny(format!("{repo} is outside this link's repositories"));
    }
    let tail = &segs[3..];

    if is_get {
        if !grant.has(Permission::Read) {
            return deny("this link may not read");
        }
        if REPO_GET_DENY.iter().any(|p| starts_with(p, tail)) {
            return deny("this endpoint is closed through the gateway");
        }
        return ApiDecision::Allow;
    }

    for (m, pattern, perm) in REPO_WRITE {
        if *m == method && segs_match(pattern, tail) {
            return if grant.has(*perm) {
                ApiDecision::Allow
            } else {
                deny(format!("this link lacks the '{}' permission", perm.as_str()))
            };
        }
    }
    deny("this write is not open through the gateway; use git for anything that changes refs or files")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(perms: &[Permission]) -> Grant {
        Grant {
            agent: "claude".into(),
            link_id: None,
            repo_layers: vec![vec!["alex/*".into()]],
            ref_layers: vec![vec!["refs/heads/agents/claude/*".into()]],
            perms: perms.iter().copied().collect(),
        }
    }

    fn allowed(g: &Grant, m: &str, p: &str) -> bool {
        decide(g, m, p) == ApiDecision::Allow
    }

    #[test]
    fn global_reads() {
        let g = grant(&[]);
        assert!(allowed(&g, "GET", "version"));
        assert!(allowed(&g, "GET", "user"));
        assert!(!allowed(&g, "GET", "user/repos"));
        assert!(!allowed(&g, "GET", "repos/search"));
        assert!(!allowed(&g, "GET", "admin/users"));
        assert!(!allowed(&g, "POST", "user/repos"));
        assert!(!allowed(&g, "DELETE", "user"));
    }

    #[test]
    fn repo_reads_need_read_and_scope() {
        let g = grant(&[Permission::Read]);
        assert!(allowed(&g, "GET", "repos/alex/demo"));
        assert!(allowed(&g, "GET", "repos/Alex/Demo/pulls"));
        assert!(allowed(&g, "GET", "repos/alex/demo/contents/src/my%20file.rs"));
        assert!(!allowed(&g, "GET", "repos/eve/demo"));
        assert!(!allowed(&grant(&[]), "GET", "repos/alex/demo"));
    }

    #[test]
    fn sensitive_reads_closed_even_when_encoded() {
        let g = grant(&[Permission::Read]);
        assert!(!allowed(&g, "GET", "repos/alex/demo/hooks"));
        assert!(!allowed(&g, "GET", "repos/alex/demo/%68ooks"));
        assert!(!allowed(&g, "GET", "repos/alex/demo/actions/secrets"));
        assert!(!allowed(&g, "GET", "repos/alex/demo/keys/1"));
    }

    #[test]
    fn traversal_and_bad_escapes() {
        let g = grant(&[Permission::Read]);
        assert!(!allowed(&g, "GET", "repos/alex/demo/../../eve/x"));
        assert!(!allowed(&g, "GET", "repos/alex/%2e%2e/x"));
        assert!(!allowed(&g, "GET", "repos/alex/demo%2Fx"));
        assert!(!allowed(&g, "GET", "repos/alex//demo"));
        assert!(!allowed(&g, "GET", "repos/alex/demo/%zz"));
        assert!(!allowed(&g, "GET", ""));
    }

    #[test]
    fn writes_by_permission() {
        let issues = grant(&[Permission::Issues]);
        assert!(allowed(&issues, "POST", "repos/alex/demo/issues"));
        assert!(allowed(&issues, "POST", "repos/alex/demo/issues/3/comments"));
        assert!(!allowed(&issues, "POST", "repos/alex/demo/pulls"));

        let pulls = grant(&[Permission::Pulls]);
        assert!(allowed(&pulls, "POST", "repos/alex/demo/pulls"));
        assert!(allowed(&pulls, "PATCH", "repos/alex/demo/pulls/7"));
        assert!(!allowed(&pulls, "POST", "repos/alex/demo/pulls/7/merge"));

        let merge = grant(&[Permission::Merge]);
        assert!(allowed(&merge, "POST", "repos/alex/demo/pulls/7/merge"));
    }

    #[test]
    fn ref_changing_api_writes_are_absent() {
        let g = grant(&[Permission::Read, Permission::Push, Permission::Pulls, Permission::Issues, Permission::Merge]);
        assert!(!allowed(&g, "POST", "repos/alex/demo/contents/README.md"));
        assert!(!allowed(&g, "PUT", "repos/alex/demo/contents/README.md"));
        assert!(!allowed(&g, "DELETE", "repos/alex/demo/branches/main"));
        assert!(!allowed(&g, "POST", "repos/alex/demo/branches"));
        assert!(!allowed(&g, "POST", "repos/alex/demo/tags"));
        assert!(!allowed(&g, "POST", "repos/alex/demo/releases"));
        assert!(!allowed(&g, "DELETE", "repos/alex/demo"));
        assert!(!allowed(&g, "PATCH", "repos/alex/demo"));
        assert!(!allowed(&g, "POST", "repos/alex/demo/pulls/7/update"));
        assert!(!allowed(&g, "PUT", "repos/alex/demo/collaborators/eve"));
    }
}
