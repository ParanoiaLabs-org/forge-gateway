//! Decide which bundle refs go where, before anything is sent.

use serde::Deserialize;

use crate::scope::Grant;
use crate::util::b64;

use super::header::BundleHeader;

/// Open a pull request with Forgejo's AGit flow instead of pushing a branch.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrSpec {
    /// Branch the pull request targets, e.g. `main`.
    pub base: String,
    /// Name for the pull request's head; pushing the same topic again updates it.
    pub topic: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// Which bundle ref to use, when the bundle holds more than one branch.
    #[serde(default)]
    pub from: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct PushSpec {
    /// `(bundle ref, destination ref)`. Empty means every branch and tag in
    /// the bundle, under the same name.
    pub refs: Vec<(String, String)>,
    /// Allow replacing a branch tip the bundle was not built on.
    pub allow_overwrite: bool,
    pub pull_request: Option<PrSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub from: String,
    pub to: String,
    pub oid: String,
}

#[derive(Debug, Default)]
pub struct Plan {
    pub updates: Vec<Update>,
    pub push_options: Vec<String>,
}

/// `main` means `refs/heads/main`; full names pass through.
pub fn full_ref(name: &str) -> String {
    if name.starts_with("refs/") {
        name.to_string()
    } else {
        format!("refs/heads/{name}")
    }
}

fn find<'a>(header: &'a BundleHeader, name: &str) -> Option<&'a (String, String)> {
    let full = full_ref(name);
    header
        .refs
        .iter()
        .find(|(_, n)| *n == full)
        .or_else(|| header.refs.iter().find(|(_, n)| *n == format!("refs/tags/{name}")))
}

fn branches(header: &BundleHeader) -> Vec<&(String, String)> {
    header.refs.iter().filter(|(_, n)| n.starts_with("refs/heads/")).collect()
}

/// AGit option values are single-line; anything else travels base64-encoded.
fn option_value(text: &str) -> String {
    if text.contains('\n') || text.contains('\r') || text.starts_with("{base64}") {
        format!("{{base64}}{}", b64(text.as_bytes()))
    } else {
        text.to_string()
    }
}

pub fn build(header: &BundleHeader, spec: &PushSpec, grant: &Grant) -> Result<Plan, String> {
    let mut plan = Plan::default();

    if let Some(pr) = &spec.pull_request {
        let source = match &pr.from {
            Some(name) => find(header, name).ok_or(format!("the bundle has no ref '{name}'"))?,
            None => {
                let heads = branches(header);
                match heads.as_slice() {
                    [one] => *one,
                    [] => return Err("the bundle holds no branch to open a pull request from".into()),
                    _ => return Err("the bundle holds several branches; say which with 'from'".into()),
                }
            }
        };
        let base = pr.base.strip_prefix("refs/heads/").unwrap_or(&pr.base);
        if base.is_empty() || pr.topic.is_empty() {
            return Err("a pull request needs both base and topic".into());
        }
        plan.updates.push(Update {
            from: source.1.clone(),
            to: format!("refs/for/{base}/{}", pr.topic),
            oid: source.0.clone(),
        });
        if let Some(title) = &pr.title {
            plan.push_options.push(format!("title={}", option_value(title)));
        }
        if let Some(description) = &pr.description {
            plan.push_options.push(format!("description={}", option_value(description)));
        }
        if spec.allow_overwrite {
            plan.push_options.push("force-push=true".into());
        }
    } else if spec.refs.is_empty() {
        for (oid, name) in &header.refs {
            if name.starts_with("refs/heads/") || name.starts_with("refs/tags/") {
                plan.updates.push(Update { from: name.clone(), to: name.clone(), oid: oid.clone() });
            }
        }
        if plan.updates.is_empty() {
            return Err("the bundle holds no branches or tags".into());
        }
    } else {
        for (from, to) in &spec.refs {
            let source = find(header, from).ok_or(format!("the bundle has no ref '{from}'"))?;
            plan.updates.push(Update { from: source.1.clone(), to: full_ref(to), oid: source.0.clone() });
        }
    }

    let refused: Vec<String> = plan
        .updates
        .iter()
        .filter_map(|u| grant.check_push_ref(&u.to).err().map(|why| format!("{}: {}", u.to, why.0)))
        .collect();
    if !refused.is_empty() {
        return Err(format!(
            "refused before sending anything: {}. Name destinations with 'refs', e.g. from 'main' to 'agents/{}/main', or open a pull request.",
            refused.join("; "),
            grant.agent
        ));
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scope::Permission;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn grant() -> Grant {
        Grant {
            agent: "claude".into(),
            link_id: None,
            repo_layers: vec![vec!["alex/*".into()]],
            ref_layers: vec![vec!["refs/heads/agents/claude/*".into()]],
            perms: Permission::DEFAULT.into_iter().collect(),
        }
    }

    fn header(refs: &[&str]) -> BundleHeader {
        BundleHeader {
            object_format: "sha1".into(),
            prerequisites: vec![],
            refs: refs.iter().map(|r| (A.to_string(), r.to_string())).collect(),
        }
    }

    #[test]
    fn default_mapping_keeps_names_and_is_scope_checked() {
        let ok = build(&header(&["refs/heads/agents/claude/x", "HEAD"]), &PushSpec::default(), &grant()).unwrap();
        assert_eq!(ok.updates.len(), 1, "HEAD is not pushed");
        let err = build(&header(&["refs/heads/main"]), &PushSpec::default(), &grant()).unwrap_err();
        assert!(err.contains("refs/heads/main") && err.contains("agents/claude"));
    }

    #[test]
    fn explicit_mapping_accepts_short_names() {
        let spec = PushSpec { refs: vec![("main".into(), "agents/claude/main".into())], ..Default::default() };
        let plan = build(&header(&["refs/heads/main"]), &spec, &grant()).unwrap();
        assert_eq!(plan.updates[0].to, "refs/heads/agents/claude/main");
        let missing = PushSpec { refs: vec![("nope".into(), "agents/claude/x".into())], ..Default::default() };
        assert!(build(&header(&["refs/heads/main"]), &missing, &grant()).is_err());
    }

    #[test]
    fn pull_request_plan() {
        let pr = PrSpec { base: "main".into(), topic: "fix-1".into(), title: Some("Fix it".into()), description: Some("two\nlines".into()), from: None };
        let spec = PushSpec { pull_request: Some(pr), ..Default::default() };
        let plan = build(&header(&["refs/heads/work"]), &spec, &grant()).unwrap();
        assert_eq!(plan.updates[0].to, "refs/for/main/fix-1");
        assert_eq!(plan.push_options[0], "title=Fix it");
        assert!(plan.push_options[1].starts_with("description={base64}"));
        let many = build(&header(&["refs/heads/a", "refs/heads/b"]), &spec, &grant());
        assert!(many.is_err(), "ambiguous source");
    }
}
