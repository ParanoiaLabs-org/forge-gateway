//! Pull a credential out of request headers.

use hyper::header::{HeaderMap, AUTHORIZATION};

use crate::util::b64_decode;

/// The secret a caller presented, from `Authorization`:
/// `Basic` (the password; the user name is ignored), `token X` or `Bearer X`.
pub fn header_credential(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, rest) = value.split_once(' ')?;
    let rest = rest.trim();
    match scheme.to_ascii_lowercase().as_str() {
        "basic" => {
            let decoded = String::from_utf8(b64_decode(rest)?).ok()?;
            let (user, password) = decoded.split_once(':')?;
            // Accept the token in either slot, so `https://TOKEN@host` works too.
            let secret = if password.is_empty() { user } else { password };
            (!secret.is_empty()).then(|| secret.to_string())
        }
        "token" | "bearer" => (!rest.is_empty()).then(|| rest.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::header::HeaderValue;

    fn with(value: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(AUTHORIZATION, HeaderValue::from_str(value).unwrap());
        h
    }

    #[test]
    fn forms() {
        let basic = format!("Basic {}", crate::util::b64(b"link:fgl_abc"));
        assert_eq!(header_credential(&with(&basic)).as_deref(), Some("fgl_abc"));
        let user_only = format!("Basic {}", crate::util::b64(b"fgl_abc:"));
        assert_eq!(header_credential(&with(&user_only)).as_deref(), Some("fgl_abc"));
        assert_eq!(header_credential(&with("token fgl_x")).as_deref(), Some("fgl_x"));
        assert_eq!(header_credential(&with("Bearer fga_y")).as_deref(), Some("fga_y"));
        assert_eq!(header_credential(&with("Digest zzz")), None);
        assert_eq!(header_credential(&HeaderMap::new()), None);
    }
}
