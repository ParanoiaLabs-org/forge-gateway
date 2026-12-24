//! A refusal the git client can print per ref: a normal receive-pack result
//! where every ref is `ng`, wrapped in side-band when the client asked for it.

use bytes::BytesMut;
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE};
use hyper::StatusCode;

use crate::http::body::full;
use crate::http::Response;
use crate::pktline::write;

use super::commands::CommandList;

/// `refusals` maps ref name to reason; refs not listed are refused "with the others".
pub fn response(list: &CommandList, refusals: &[(String, String)]) -> Response {
    let mut report = BytesMut::new();
    write::line(&mut report, "unpack ok");
    for command in &list.commands {
        let reason = refusals
            .iter()
            .find(|(name, _)| *name == command.refname)
            .map(|(_, why)| why.clone())
            .unwrap_or_else(|| "refused together with another ref in this push".into());
        write::line(&mut report, &format!("ng {} forge-gateway: {}", command.refname, one_line(&reason)));
    }
    write::flush(&mut report);

    let mut body = BytesMut::new();
    if list.wants("side-band-64k") || list.wants("side-band") {
        write::band(&mut body, 2, b"forge-gateway: push refused, nothing was sent to the forge\n");
        write::band(&mut body, 1, &report);
        write::flush(&mut body);
    } else {
        body = report;
    }
    hyper::Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/x-git-receive-pack-result")
        .header(CACHE_CONTROL, "no-cache")
        .body(full(body.freeze()))
        .expect("static response")
}

fn one_line(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}
