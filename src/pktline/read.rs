//! Incremental decoding from a stream of byte chunks.

use bytes::{Buf, Bytes, BytesMut};
use futures_util::{Stream, StreamExt};

use crate::http::BoxError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pkt {
    Data(Bytes),
    Flush,
    Delim,
    ResponseEnd,
}

impl Pkt {
    /// Payload as text with one trailing newline removed, for line-oriented parts.
    pub fn text(&self) -> Option<&str> {
        match self {
            Pkt::Data(b) => std::str::from_utf8(b).ok().map(|s| s.strip_suffix('\n').unwrap_or(s)),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub enum PktError {
    /// The length prefix was not four hex digits, or was 3.
    BadLength,
    /// The stream ended inside a packet.
    Truncated,
    /// More bytes were read than the caller's cap allows.
    TooLarge,
    Io(BoxError),
}

impl std::fmt::Display for PktError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PktError::BadLength => write!(f, "malformed pkt-line length"),
            PktError::Truncated => write!(f, "stream ended inside a pkt-line"),
            PktError::TooLarge => write!(f, "pkt-line section larger than allowed"),
            PktError::Io(e) => write!(f, "read failed: {e}"),
        }
    }
}

/// Reads packets from `stream`. With recording on, every consumed byte is
/// kept so the caller can replay it to another peer unchanged.
pub struct PktReader<S> {
    stream: S,
    buf: BytesMut,
    recorded: Option<BytesMut>,
    consumed: usize,
    cap: usize,
}

impl<S> PktReader<S>
where
    S: Stream<Item = Result<Bytes, BoxError>> + Unpin,
{
    /// `cap` bounds the total bytes consumed as packets.
    pub fn new(stream: S, cap: usize) -> Self {
        Self { stream, buf: BytesMut::new(), recorded: None, consumed: 0, cap }
    }

    pub fn recording(stream: S, cap: usize) -> Self {
        Self { stream, buf: BytesMut::new(), recorded: Some(BytesMut::new()), consumed: 0, cap }
    }

    /// Raise or lower the cap, for callers that parse a small header and
    /// then a long body with the same reader.
    pub fn set_cap(&mut self, cap: usize) {
        self.cap = cap;
    }

    async fn fill(&mut self, need: usize) -> Result<bool, PktError> {
        while self.buf.len() < need {
            match self.stream.next().await {
                Some(Ok(chunk)) => self.buf.extend_from_slice(&chunk),
                Some(Err(e)) => return Err(PktError::Io(e)),
                None => return Ok(false),
            }
        }
        Ok(true)
    }

    fn take(&mut self, n: usize) -> Result<Bytes, PktError> {
        self.consumed += n;
        if self.consumed > self.cap {
            return Err(PktError::TooLarge);
        }
        let bytes = self.buf.split_to(n).freeze();
        if let Some(rec) = &mut self.recorded {
            rec.extend_from_slice(&bytes);
        }
        Ok(bytes)
    }

    /// Next packet, or `None` at a clean end of stream.
    pub async fn next(&mut self) -> Result<Option<Pkt>, PktError> {
        if !self.fill(4).await? {
            return if self.buf.is_empty() { Ok(None) } else { Err(PktError::Truncated) };
        }
        let len = std::str::from_utf8(&self.buf[..4])
            .ok()
            .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|s| usize::from_str_radix(s, 16).ok())
            .ok_or(PktError::BadLength)?;
        match len {
            0 => self.take(4).map(|_| Some(Pkt::Flush)),
            1 => self.take(4).map(|_| Some(Pkt::Delim)),
            2 => self.take(4).map(|_| Some(Pkt::ResponseEnd)),
            3 => Err(PktError::BadLength),
            _ => {
                if self.consumed + len > self.cap {
                    return Err(PktError::TooLarge);
                }
                if !self.fill(len).await? {
                    return Err(PktError::Truncated);
                }
                let mut pkt = self.take(len)?;
                pkt.advance(4);
                Ok(Some(Pkt::Data(pkt)))
            }
        }
    }

    /// Give back what was recorded, what is buffered but unparsed, and the stream.
    pub fn into_parts(self) -> (Bytes, Bytes, S) {
        (
            self.recorded.map(BytesMut::freeze).unwrap_or_default(),
            self.buf.freeze(),
            self.stream,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;

    fn chunks(parts: &[&[u8]]) -> impl Stream<Item = Result<Bytes, BoxError>> + Unpin {
        stream::iter(parts.iter().map(|p| Ok(Bytes::copy_from_slice(p))).collect::<Vec<_>>())
    }

    #[tokio::test]
    async fn reads_across_chunk_boundaries() {
        let mut r = PktReader::recording(chunks(&[b"00", b"0ahel", b"lo\n00", b"00PACKdata"]), 1024);
        assert_eq!(r.next().await.unwrap().unwrap().text(), Some("hello"));
        assert_eq!(r.next().await.unwrap(), Some(Pkt::Flush));
        let (recorded, rest, _) = r.into_parts();
        assert_eq!(&recorded[..], b"000ahello\n0000");
        assert_eq!(&rest[..], b"PACKdata");
    }

    #[tokio::test]
    async fn special_packets_and_eof() {
        let mut r = PktReader::new(chunks(&[b"000100020000"]), 1024);
        assert_eq!(r.next().await.unwrap(), Some(Pkt::Delim));
        assert_eq!(r.next().await.unwrap(), Some(Pkt::ResponseEnd));
        assert_eq!(r.next().await.unwrap(), Some(Pkt::Flush));
        assert_eq!(r.next().await.unwrap(), None);
    }

    #[tokio::test]
    async fn rejects_garbage_truncation_and_oversize() {
        let mut r = PktReader::new(chunks(&[b"zzzz"]), 1024);
        assert!(matches!(r.next().await, Err(PktError::BadLength)));
        let mut r = PktReader::new(chunks(&[b"0003"]), 1024);
        assert!(matches!(r.next().await, Err(PktError::BadLength)));
        let mut r = PktReader::new(chunks(&[b"0010abc"]), 1024);
        assert!(matches!(r.next().await, Err(PktError::Truncated)));
        let mut r = PktReader::new(chunks(&[b"00"]), 1024);
        assert!(matches!(r.next().await, Err(PktError::Truncated)));
        let mut r = PktReader::new(chunks(&[b"000ahello\n000ahello\n"]), 12);
        assert!(r.next().await.is_ok());
        assert!(matches!(r.next().await, Err(PktError::TooLarge)));
    }
}
