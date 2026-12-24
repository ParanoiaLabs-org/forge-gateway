//! One body type for everything the gateway sends, in either direction.

use std::pin::Pin;

use bytes::Bytes;
use futures_util::{Stream, StreamExt, TryStreamExt};
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Empty, Full, StreamBody};
use hyper::body::{Frame, Incoming};

pub type BoxError = Box<dyn std::error::Error + Send + Sync>;
pub type Body = UnsyncBoxBody<Bytes, BoxError>;
pub type ByteStream = Pin<Box<dyn Stream<Item = Result<Bytes, BoxError>> + Send>>;

pub fn full(bytes: impl Into<Bytes>) -> Body {
    Full::new(bytes.into()).map_err(|never| match never {}).boxed_unsync()
}

pub fn empty() -> Body {
    Empty::<Bytes>::new().map_err(|never| match never {}).boxed_unsync()
}

pub fn from_stream(stream: ByteStream) -> Body {
    BodyExt::boxed_unsync(StreamBody::new(stream.map_ok(Frame::data)))
}

pub fn into_stream(body: Incoming) -> ByteStream {
    Box::pin(body.into_data_stream().map_err(|e| Box::new(e) as BoxError))
}

/// `first`, then everything left in `rest`.
pub fn prepend(first: Vec<Bytes>, rest: ByteStream) -> ByteStream {
    let head = futures_util::stream::iter(first.into_iter().filter(|b| !b.is_empty()).map(Ok));
    Box::pin(head.chain(rest))
}

/// Collect a stream up to `max` bytes. `Err(true)` means it was too large,
/// `Err(false)` that reading failed.
pub async fn collect(mut stream: ByteStream, max: usize) -> Result<Bytes, bool> {
    let mut out = bytes::BytesMut::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| false)?;
        if out.len() + chunk.len() > max {
            return Err(true);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out.freeze())
}

/// Read and discard the rest of a stream, so a reply can be sent cleanly.
pub async fn drain(mut stream: ByteStream) {
    while let Some(Ok(_)) = stream.next().await {}
}

/// Fail the stream once more than `max` bytes have passed.
pub fn limit(stream: ByteStream, max: u64) -> ByteStream {
    let mut seen = 0u64;
    Box::pin(stream.map(move |chunk| {
        let chunk = chunk?;
        seen += chunk.len() as u64;
        if seen > max {
            return Err(format!("larger than the {max} byte limit").into());
        }
        Ok(chunk)
    }))
}

/// Stream a file in 64 KiB chunks.
pub fn file_stream(file: tokio::fs::File) -> ByteStream {
    use tokio::io::AsyncReadExt;
    Box::pin(futures_util::stream::unfold(Some(file), |state| async move {
        let mut file = state?;
        let mut buf = vec![0u8; 64 * 1024];
        match file.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok(Bytes::from(buf)), Some(file)))
            }
            Err(e) => Some((Err(Box::new(e) as BoxError), None)),
        }
    }))
}
