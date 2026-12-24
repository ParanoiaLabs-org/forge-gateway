//! forge-gateway: capability links, a git smart-HTTP and API front, bundles
//! and MCP tools for a private Forgejo.
//!
//! Layout, one concern per module:
//! - `config`   what the operator declares (agents, repos, limits)
//! - `state`    minted links and staged files
//! - `scope`    the pure decisions: may this link touch this repo/ref/API path
//! - `pktline`  git's pkt-line framing
//! - `http`     server, router, upstream client
//! - `gitproxy` smart-HTTP front with per-ref push rules
//! - `apiproxy` Forgejo REST front
//! - `bundle`   git bundle <-> smart-HTTP translation, no git binary
//! - `agentapi` plain REST for agents that do not speak MCP
//! - `mcp`      the same operations as MCP tools

pub mod agentapi;
pub mod apiproxy;
pub mod app;
pub mod audit;
pub mod bundle;
pub mod cli;
pub mod config;
pub mod gitproxy;
pub mod http;
pub mod mcp;
pub mod pktline;
pub mod scope;
pub mod state;
pub mod util;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const AGENT_STRING: &str = concat!("forge-gateway/", env!("CARGO_PKG_VERSION"));
