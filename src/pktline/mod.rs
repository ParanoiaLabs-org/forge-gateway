//! git pkt-line framing: four hex digits of length, then payload.
//! `0000` flush, `0001` delimiter, `0002` response end.

pub mod read;
pub mod sideband;
pub mod write;

pub use read::{Pkt, PktError, PktReader};

/// Largest payload one data packet may carry.
pub const MAX_PAYLOAD: usize = 65516;
