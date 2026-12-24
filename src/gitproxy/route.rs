//! Recognise the three smart-HTTP endpoints under `owner/repo[.git]/`.

use crate::scope::RepoName;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitRoute {
    InfoRefs,
    UploadPack,
    ReceivePack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    UploadPack,
    ReceivePack,
}

impl Service {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "git-upload-pack" => Some(Service::UploadPack),
            "git-receive-pack" => Some(Service::ReceivePack),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Service::UploadPack => "git-upload-pack",
            Service::ReceivePack => "git-receive-pack",
        }
    }
}

/// `rest` has no leading slash and no query.
pub fn parse(rest: &str) -> Option<(RepoName, GitRoute)> {
    let mut parts = rest.splitn(3, '/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    let tail = parts.next()?;
    let route = match tail {
        "info/refs" => GitRoute::InfoRefs,
        "git-upload-pack" => GitRoute::UploadPack,
        "git-receive-pack" => GitRoute::ReceivePack,
        _ => return None,
    };
    Some((RepoName::new(owner, repo)?, route))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes() {
        let (repo, route) = parse("Alex/Demo.git/info/refs").unwrap();
        assert_eq!((repo.full().as_str(), route), ("alex/demo", GitRoute::InfoRefs));
        assert_eq!(parse("alex/demo/git-upload-pack").unwrap().1, GitRoute::UploadPack);
        assert_eq!(parse("alex/demo.git/git-receive-pack").unwrap().1, GitRoute::ReceivePack);
        assert!(parse("alex/demo.git/objects/info/packs").is_none());
        assert!(parse("alex/demo.git/info/lfs/objects/batch").is_none());
        assert!(parse("alex/../info/refs").is_none());
        assert!(parse("alex/demo").is_none());
        assert!(parse("alex/%2e%2e/info/refs").is_none());
    }
}
