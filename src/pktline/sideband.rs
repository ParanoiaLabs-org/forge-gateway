//! Side-band-64k: each data packet starts with a band byte.
//! 1 is payload, 2 is progress text, 3 is a fatal error message.

use bytes::Bytes;

pub enum Band {
    Data(Bytes),
    Progress(Bytes),
    Error(Bytes),
}

/// Split one data packet into its band. `None` for an empty or unknown band.
pub fn split(mut payload: Bytes) -> Option<Band> {
    if payload.is_empty() {
        return None;
    }
    let band = payload[0];
    let rest = payload.split_off(1);
    match band {
        1 => Some(Band::Data(rest)),
        2 => Some(Band::Progress(rest)),
        3 => Some(Band::Error(rest)),
        _ => None,
    }
}
