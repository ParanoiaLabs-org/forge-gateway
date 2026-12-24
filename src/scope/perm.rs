//! What a link may do, as a small set.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Permission {
    /// Clone, fetch, download bundles, read through the API.
    Read,
    /// Push to the agent's own ref namespace.
    Push,
    /// Open and edit pull requests, including AGit pushes to `refs/for/*`.
    Pulls,
    /// Open and edit issues and comments.
    Issues,
    /// Merge pull requests. Never granted unless the operator lists it.
    Merge,
}

impl Permission {
    pub const DEFAULT: [Permission; 4] = [
        Permission::Read,
        Permission::Push,
        Permission::Pulls,
        Permission::Issues,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Permission::Read => "read",
            Permission::Push => "push",
            Permission::Pulls => "pulls",
            Permission::Issues => "issues",
            Permission::Merge => "merge",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "read" => Permission::Read,
            "push" => Permission::Push,
            "pulls" => Permission::Pulls,
            "issues" => Permission::Issues,
            "merge" => Permission::Merge,
            _ => return None,
        })
    }
}
