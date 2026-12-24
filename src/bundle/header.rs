//! The bundle header: `# v2 git bundle`, optional `@capability` lines (v3),
//! `-<oid>` prerequisites, `<oid> <ref>` tips, then an empty line.

use bytes::{Bytes, BytesMut};
use futures_util::StreamExt;

use crate::http::body::{prepend, ByteStream};
use crate::util::is_oid;

/// Upper bound on header size: room for tens of thousands of refs.
pub const MAX_HEADER: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BundleHeader {
    /// `sha1` or `sha256`.
    pub object_format: String,
    /// Commits the receiver must already have.
    pub prerequisites: Vec<String>,
    /// `(oid, refname)` in file order.
    pub refs: Vec<(String, String)>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    /// Header and the number of bytes it occupies.
    Complete(BundleHeader, usize),
    NeedMore,
}

pub fn parse(buf: &[u8]) -> Result<Parsed, String> {
    let mut header = BundleHeader { object_format: "sha1".into(), ..Default::default() };
    let mut pos = 0usize;
    let mut first = true;
    let mut version = 0u8;
    loop {
        let Some(nl) = buf[pos..].iter().position(|b| *b == b'\n') else {
            return if buf.len() > MAX_HEADER { Err("bundle header too large".into()) } else { Ok(Parsed::NeedMore) };
        };
        let line = std::str::from_utf8(&buf[pos..pos + nl]).map_err(|_| "bundle header is not text")?;
        pos += nl + 1;
        if first {
            version = match line {
                "# v2 git bundle" => 2,
                "# v3 git bundle" => 3,
                _ => return Err("not a git bundle (expected '# v2 git bundle' or '# v3 git bundle')".into()),
            };
            first = false;
            continue;
        }
        if line.is_empty() {
            return Ok(Parsed::Complete(header, pos));
        }
        if let Some(cap) = line.strip_prefix('@') {
            if version < 3 {
                return Err("capability line in a v2 bundle".into());
            }
            match cap.split_once('=') {
                Some(("object-format", fmt @ ("sha1" | "sha256"))) => header.object_format = fmt.to_string(),
                Some(("filter", _)) => return Err("partial (filtered) bundles cannot be pushed".into()),
                _ => return Err(format!("unsupported bundle capability '{cap}'")),
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix('-') {
            let oid = rest.split(' ').next().unwrap_or("");
            if !is_oid(oid) {
                return Err("malformed prerequisite line".into());
            }
            header.prerequisites.push(oid.to_ascii_lowercase());
            continue;
        }
        let Some((oid, name)) = line.split_once(' ') else {
            return Err("malformed ref line in bundle header".into());
        };
        if !is_oid(oid) || name.is_empty() {
            return Err("malformed ref line in bundle header".into());
        }
        header.refs.push((oid.to_ascii_lowercase(), name.to_string()));
    }
}

/// Serialise a header. SHA-256 repositories need the v3 form.
pub fn write(header: &BundleHeader) -> Bytes {
    let mut out = String::new();
    if header.object_format == "sha256" {
        out.push_str("# v3 git bundle\n@object-format=sha256\n");
    } else {
        out.push_str("# v2 git bundle\n");
    }
    for oid in &header.prerequisites {
        out.push_str(&format!("-{oid}\n"));
    }
    for (oid, name) in &header.refs {
        out.push_str(&format!("{oid} {name}\n"));
    }
    out.push('\n');
    Bytes::from(out)
}

/// Read the header off the front of a bundle stream and hand back the rest,
/// which is the packfile. Checks the pack signature.
pub async fn read(mut stream: ByteStream) -> Result<(BundleHeader, ByteStream), String> {
    let mut buf = BytesMut::new();
    let (header, used) = loop {
        match parse(&buf)? {
            Parsed::Complete(header, used) => break (header, used),
            Parsed::NeedMore => match stream.next().await {
                Some(Ok(chunk)) => buf.extend_from_slice(&chunk),
                Some(Err(e)) => return Err(format!("reading the bundle: {e}")),
                None => return Err("the bundle ended inside its header".into()),
            },
        }
    };
    let mut pack = buf.split_off(used);
    while pack.len() < 4 {
        match stream.next().await {
            Some(Ok(chunk)) => pack.extend_from_slice(&chunk),
            Some(Err(e)) => return Err(format!("reading the bundle: {e}")),
            None => break,
        }
    }
    if !pack.starts_with(b"PACK") {
        return Err("the bundle has no packfile after its header".into());
    }
    Ok((header, prepend(vec![pack.freeze()], stream)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    #[test]
    fn parses_v2_with_prerequisites() {
        let text = format!("# v2 git bundle\n-{A} earlier commit subject\n{B} refs/heads/topic\n{B} HEAD\n\nPACKrest");
        let Parsed::Complete(h, used) = parse(text.as_bytes()).unwrap() else { panic!() };
        assert_eq!(h.prerequisites, vec![A]);
        assert_eq!(h.refs.len(), 2);
        assert_eq!(&text.as_bytes()[used..], b"PACKrest");
    }

    #[test]
    fn needs_more_until_the_blank_line() {
        let text = format!("# v2 git bundle\n{B} refs/heads/topic\n");
        assert_eq!(parse(text.as_bytes()).unwrap(), Parsed::NeedMore);
        assert_eq!(parse(b"# v2 git").unwrap(), Parsed::NeedMore);
    }

    #[test]
    fn rejects_non_bundles_and_filters() {
        assert!(parse(b"PACK\x00\x00\x00\x02\n").is_err());
        assert!(parse(b"# v3 git bundle\n@filter=blob:none\n\n").is_err());
        assert!(parse(b"# v2 git bundle\n@object-format=sha256\n\n").is_err());
        assert!(parse(b"# v2 git bundle\nnot-an-oid refs/heads/x\n\n").is_err());
    }

    #[test]
    fn write_then_parse_round_trips() {
        let h = BundleHeader {
            object_format: "sha1".into(),
            prerequisites: vec![A.into()],
            refs: vec![(B.into(), "refs/heads/x".into())],
        };
        let bytes = write(&h);
        assert_eq!(parse(&bytes).unwrap(), Parsed::Complete(h, bytes.len()));
        let h256 = BundleHeader { object_format: "sha256".into(), prerequisites: vec![], refs: vec![("c".repeat(64), "refs/heads/y".into())] };
        let bytes = write(&h256);
        assert!(bytes.starts_with(b"# v3 git bundle\n@object-format=sha256\n"));
        assert_eq!(parse(&bytes).unwrap(), Parsed::Complete(h256, bytes.len()));
    }

    #[tokio::test]
    async fn read_splits_header_from_pack() {
        let text = format!("# v2 git bundle\n{B} refs/heads/t\n\nPACK1234");
        let (a, b) = text.as_bytes().split_at(30);
        let stream: ByteStream = Box::pin(futures_util::stream::iter(vec![
            Ok(Bytes::copy_from_slice(a)),
            Ok(Bytes::copy_from_slice(b)),
        ]));
        let (h, pack) = read(stream).await.unwrap();
        assert_eq!(h.refs[0].1, "refs/heads/t");
        let rest = crate::http::body::collect(pack, 100).await.unwrap();
        assert_eq!(&rest[..], b"PACK1234");
    }
}
