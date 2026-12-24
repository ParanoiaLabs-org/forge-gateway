//! git bundles without a git binary.
//!
//! A bundle is a short text header (prerequisites and ref tips) followed by
//! a packfile. Pushing one is a matter of sending that same pack in a
//! receive-pack request; making one is a fetch whose pack gets a header.

pub mod advert;
pub mod header;
pub mod http;
pub mod plan;
pub mod pull;
pub mod push;

pub use header::BundleHeader;
pub use plan::{PrSpec, PushSpec};
pub use pull::{pull, PullSpec, Pulled};
pub use push::{push, PushFailure, PushReport};
