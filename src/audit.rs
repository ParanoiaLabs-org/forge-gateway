//! One JSON line per decision on stderr, for journald.

use serde_json::{json, Value};

/// Write an audit line. `fields` must be a JSON object; never put a secret in it.
pub fn log(event: &str, fields: Value) {
    let mut line = json!({ "ts": crate::util::now(), "event": event });
    if let (Some(out), Some(extra)) = (line.as_object_mut(), fields.as_object()) {
        for (k, v) in extra {
            out.insert(k.clone(), v.clone());
        }
    }
    eprintln!("{line}");
}
