//! Route matching: which request gets which answer.

use podstage_proto::contract::check_sample;
use serde_json::Value;

use super::{PREVIEW_PNG, ROUTES, Response, Scenario, error};

/// The captures of `path` against `template`, None when it does not match.
fn captures<'a>(template: &str, path: &'a str) -> Option<Vec<&'a str>> {
    let (mut want, mut got) = (template.split('/'), path.split('/'));
    let mut out = Vec::new();
    loop {
        match (want.next(), got.next()) {
            (None, None) => return Some(out),
            (Some(w), Some(g)) if w.starts_with('{') && !g.is_empty() => out.push(g),
            (Some(w), Some(g)) if w == g => {}
            _ => return None,
        }
    }
}

impl Scenario {
    /// The answer to one request. `path` has no query.
    pub fn answer(&self, method: &str, path: &str, body: &[u8]) -> Response {
        let known: Vec<_> = ROUTES
            .iter()
            .filter_map(|r| captures(r.1, path).map(|c| (r, c)))
            .collect();
        let Some(((_, _, file), caps)) = known.iter().find(|(r, _)| r.0 == method) else {
            return if known.is_empty() {
                error(404, "not_found", &format!("no route {method} {path}"), None)
            } else {
                let allow: Vec<&str> = known.iter().map(|(r, _)| r.0).collect();
                error(
                    405,
                    "method_not_allowed",
                    &format!("{path} does not take {method}"),
                    Some(&allow),
                )
            };
        };
        match file {
            None => Response {
                status: 200,
                content_type: "image/png",
                body: PREVIEW_PNG.to_vec(),
                allow: None,
            },
            Some("state") => self
                .shape_state(self.after_start("state", &["state_starting", "state_after_start"])),
            Some("sandboxes") => self.after_start("sandboxes", &["sandboxes_after_start"]),
            Some("sizes_run") => self.sizes_run(caps.first().copied().unwrap_or_default(), body),
            Some("sizes") => self.sizes(caps.first().copied().unwrap_or_default()),
            Some("start_blocked") => self.start(),
            Some("job_running") => self.job(caps.first().copied().unwrap_or_default()),
            Some(file) => self.recorded(file),
        }
    }

    /// A request body as `object`, or the contract's `bad_json`.
    pub(super) fn body_of(&self, object: &str, body: &[u8]) -> Result<Value, Response> {
        let bad = |detail: String| error(400, "bad_json", &detail, None);
        let value: Value = serde_json::from_slice(body).map_err(|e| bad(format!("{e}")))?;
        check_sample(&self.contract, object, &value).map_err(bad)?;
        Ok(value)
    }
}
