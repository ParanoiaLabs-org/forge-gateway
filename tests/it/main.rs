//! End-to-end tests against a real Forgejo.
//!
//! Each test starts its own throwaway Forgejo (sqlite, temp dir, random
//! port) and an in-process gateway, then drives them with the real `git`
//! binary and, where set, the real `fj`.
//!
//! Set `FORGEJO_BIN` to a forgejo binary to run them; without it every test
//! here reports "skipped" and passes. `FJ_BIN` enables the fj test.

mod api_front;
mod bundles;
mod fj;
mod git_front;
mod harness;
mod links;
mod mcp;
