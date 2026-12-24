//! Encoding.

use bytes::{BufMut, BytesMut};

use super::MAX_PAYLOAD;

pub const FLUSH: &[u8] = b"0000";
pub const DELIM: &[u8] = b"0001";

/// Append one data packet. Panics if the payload is over the protocol limit,
/// which callers avoid by chunking.
pub fn data(out: &mut BytesMut, payload: &[u8]) {
    assert!(payload.len() <= MAX_PAYLOAD, "pkt-line payload too large");
    out.put_slice(format!("{:04x}", payload.len() + 4).as_bytes());
    out.put_slice(payload);
}

/// Append a text line as a packet, adding the trailing newline.
pub fn line(out: &mut BytesMut, text: &str) {
    let mut payload = Vec::with_capacity(text.len() + 1);
    payload.extend_from_slice(text.as_bytes());
    payload.push(b'\n');
    data(out, &payload);
}

pub fn flush(out: &mut BytesMut) {
    out.put_slice(FLUSH);
}

pub fn delim(out: &mut BytesMut) {
    out.put_slice(DELIM);
}

/// Append `payload` on side-band `band`, split into as many packets as needed.
pub fn band(out: &mut BytesMut, band: u8, payload: &[u8]) {
    for chunk in payload.chunks(MAX_PAYLOAD - 1) {
        out.put_slice(format!("{:04x}", chunk.len() + 5).as_bytes());
        out.put_u8(band);
        out.put_slice(chunk);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes() {
        let mut out = BytesMut::new();
        line(&mut out, "hello");
        flush(&mut out);
        assert_eq!(&out[..], b"000ahello\n0000");
        let mut out = BytesMut::new();
        band(&mut out, 2, b"hi");
        assert_eq!(&out[..], b"0007\x02hi");
    }
}
