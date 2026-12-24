//! Repository names as they appear in URLs, checked before use.

use std::fmt;

/// `owner/repo`, lowercased, with a trailing `.git` removed.
/// Forgejo treats names case-insensitively, so comparisons use this form.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepoName {
    pub owner: String,
    pub repo: String,
}

fn valid_part(part: &str) -> bool {
    !part.is_empty()
        && part.len() <= 100
        && part != "."
        && part != ".."
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

impl RepoName {
    pub fn new(owner: &str, repo: &str) -> Option<Self> {
        let repo = repo.strip_suffix(".git").unwrap_or(repo);
        if !valid_part(owner) || !valid_part(repo) {
            return None;
        }
        Some(Self {
            owner: owner.to_ascii_lowercase(),
            repo: repo.to_ascii_lowercase(),
        })
    }

    /// Parse `owner/repo` or `owner/repo.git`.
    pub fn parse(text: &str) -> Option<Self> {
        let (owner, repo) = text.split_once('/')?;
        Self::new(owner, repo)
    }

    pub fn full(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }
}

impl fmt::Display for RepoName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.repo)
    }
}

/// A repo pattern is `owner/repo` or uses `*`, for example `alex/*`.
pub fn valid_pattern(pattern: &str) -> bool {
    let Some((owner, repo)) = pattern.split_once('/') else {
        return false;
    };
    let ok = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'*'))
    };
    ok(owner) && ok(repo) && !repo.contains('/')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_normalises() {
        let r = RepoName::parse("Alex/Demo.git").unwrap();
        assert_eq!(r.full(), "alex/demo");
        assert!(RepoName::parse("alex").is_none());
        assert!(RepoName::parse("alex/..").is_none());
        assert!(RepoName::parse("../demo").is_none());
        assert!(RepoName::parse("alex/de mo").is_none());
        assert!(RepoName::parse("alex/demo/extra").is_none());
        assert!(RepoName::parse("alex/%2e%2e").is_none());
    }

    #[test]
    fn patterns() {
        assert!(valid_pattern("alex/*"));
        assert!(valid_pattern("alex/demo"));
        assert!(!valid_pattern("alex"));
        assert!(!valid_pattern("alex/a/b"));
        assert!(!valid_pattern("/demo"));
    }
}
