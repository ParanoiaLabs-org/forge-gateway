//! Secret generation. Tokens are 256 random bits; only their SHA-256 is stored.

use sha2::{Digest, Sha256};

use crate::util::{b64url, random_bytes};

pub const LINK_PREFIX: &str = "fgl_";
pub const AGENT_PREFIX: &str = "fga_";

pub fn new_link_token() -> String {
    format!("{LINK_PREFIX}{}", b64url(&random_bytes::<32>()))
}

pub fn new_agent_secret() -> String {
    format!("{AGENT_PREFIX}{}", b64url(&random_bytes::<32>()))
}

pub fn hash(secret: &str) -> [u8; 32] {
    Sha256::digest(secret.as_bytes()).into()
}

pub fn new_id(prefix: &str) -> String {
    format!("{prefix}{}", crate::util::hex(&random_bytes::<8>()))
}
