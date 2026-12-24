//! HTTP plumbing shared by every front: body types, small responses,
//! the upstream client, the server loop and the router.

pub mod auth;
pub mod body;
pub mod respond;
pub mod router;
pub mod server;
pub mod upstream;

pub use body::{BoxError, Body, ByteStream};
pub use upstream::{ForgejoAuth, Upstream};

pub type Request = hyper::Request<hyper::body::Incoming>;
pub type Response = hyper::Response<Body>;
