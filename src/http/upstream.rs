//! The client side: requests to Forgejo with the bot's real credentials.
//! Only an allowlist of request headers is forwarded, and hop-by-hop and
//! cookie headers are stripped from replies.

use hyper::body::Incoming;
use hyper::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, HOST, USER_AGENT};
use hyper::Method;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;

use crate::config::Agent;
use crate::util::b64;

use super::body::Body;
use super::Response;

/// How to present the bot to Forgejo.
pub enum ForgejoAuth<'a> {
    /// git smart-HTTP: Basic with the token as password.
    Basic(&'a Agent),
    /// REST API: `Authorization: token ...`.
    Token(&'a Agent),
}

impl ForgejoAuth<'_> {
    fn header(&self) -> HeaderValue {
        let text = match self {
            ForgejoAuth::Basic(a) => format!("Basic {}", b64(format!("{}:{}", a.forgejo_user, a.forgejo_token).as_bytes())),
            ForgejoAuth::Token(a) => format!("token {}", a.forgejo_token),
        };
        let mut value = HeaderValue::from_str(&text).expect("token validated at load");
        value.set_sensitive(true);
        value
    }
}

/// Request headers that may travel from a caller to Forgejo.
const FORWARD_REQUEST: &[&str] = &[
    "accept",
    "accept-encoding",
    "accept-language",
    "content-type",
    "content-length",
    "content-encoding",
    "git-protocol",
    "if-none-match",
    "if-modified-since",
    "range",
];

/// Response headers that never travel back.
const STRIP_RESPONSE: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "set-cookie",
    "www-authenticate",
];

pub struct Upstream {
    client: Client<HttpConnector, Body>,
    /// `host:port` of Forgejo.
    authority: String,
}

impl Upstream {
    pub fn new(forgejo_url: &str) -> Self {
        let authority = forgejo_url
            .strip_prefix("http://")
            .unwrap_or(forgejo_url)
            .trim_end_matches('/')
            .to_string();
        let client = Client::builder(TokioExecutor::new()).build(HttpConnector::new());
        Self { client, authority }
    }

    /// Copy only the allowlisted request headers.
    pub fn filter_request_headers(from: &HeaderMap) -> HeaderMap {
        let mut out = HeaderMap::new();
        for name in FORWARD_REQUEST {
            if let Some(value) = from.get(*name) {
                out.insert(HeaderName::from_static(name), value.clone());
            }
        }
        out
    }

    /// Send one request. `path_and_query` starts with `/`.
    pub async fn send(
        &self,
        method: Method,
        path_and_query: &str,
        mut headers: HeaderMap,
        auth: ForgejoAuth<'_>,
        body: Body,
    ) -> Result<hyper::Response<Incoming>, String> {
        let uri = format!("http://{}{}", self.authority, path_and_query);
        headers.insert(AUTHORIZATION, auth.header());
        headers.insert(HOST, HeaderValue::from_str(&self.authority).map_err(|e| e.to_string())?);
        headers.insert(USER_AGENT, HeaderValue::from_static(crate::AGENT_STRING));
        let mut request = hyper::Request::builder().method(method).uri(uri);
        *request.headers_mut().expect("builder") = headers;
        let request = request.body(body).map_err(|e| format!("building upstream request: {e}"))?;
        self.client
            .request(request)
            .await
            .map_err(|e| format!("Forgejo did not answer: {e}"))
    }

    /// Turn an upstream reply into a reply for the caller, streaming the body.
    pub fn relay(response: hyper::Response<Incoming>) -> Response {
        let (mut parts, body) = response.into_parts();
        for name in STRIP_RESPONSE {
            parts.headers.remove(*name);
        }
        hyper::Response::from_parts(parts, super::body::from_stream(super::body::into_stream(body)))
    }
}
