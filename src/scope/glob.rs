//! The one wildcard the config understands: `*` matches any run of
//! characters, including `/`. Everything else is literal.

pub fn matches(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

pub fn matches_any<S: AsRef<str>>(patterns: &[S], text: &str) -> bool {
    patterns.iter().any(|p| matches(p.as_ref(), text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_and_star() {
        assert!(matches("refs/heads/agents/claude/*", "refs/heads/agents/claude/fix/x"));
        assert!(!matches("refs/heads/agents/claude/*", "refs/heads/agents/claudette/x"));
        assert!(!matches("refs/heads/agents/claude/*", "refs/heads/main"));
        assert!(matches("alex/*", "alex/demo"));
        assert!(!matches("alex/*", "alexa/demo"));
        assert!(matches("*", "anything/at/all"));
        assert!(matches("a*c*e", "abcde"));
        assert!(!matches("a*c*e", "abcdf"));
        assert!(matches("exact", "exact"));
        assert!(!matches("exact", "exact2"));
        assert!(!matches("", "x"));
        assert!(matches("", ""));
    }
}
