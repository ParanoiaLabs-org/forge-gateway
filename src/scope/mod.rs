//! Pure decisions. Nothing here does I/O, so every rule is unit tested.

pub mod api_rules;
pub mod glob;
pub mod grant;
pub mod perm;
pub mod repo;

pub use grant::Grant;
pub use perm::Permission;
pub use repo::RepoName;
