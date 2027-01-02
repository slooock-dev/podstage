//! Whether a newer release exists: one anonymous GET of the project's
//! latest release through `curl`, on demand only.
//!
//! The request carries the user agent `podstage/<version>` and nothing else
//! that tells who asks: `-q` keeps curl's config files out (they could add
//! headers or cookies), there is no header, cookie, query or referer. HTTPS
//! only, redirects included; at most 15 seconds and 1 MiB. Only the release
//! tag, the release page's address, the names of its files and a word in its
//! notes are read from the answer.
//!
//! Any answer that cannot be used (no curl, no answer, an HTTP error, a
//! cut or unreadable body, a tag that is no version, a release page
//! address outside [`RELEASE_PAGES`]) is "not checked", never "up to
//! date": a failed check must not tell the person they are current.

use std::time::Duration;

use podstage_proto::Code;
use podstage_proto::api::UpdateInfo;

use crate::error::{Error, Result};
use crate::run::{Cmd, Ctx, Outcome};
use crate::setup::release::{PROTO, RELEASE_PAGES, RELEASES_API};
use crate::setup::selfupdate;

const MAX_BYTES: usize = 1 << 20;
/// How much of the release notes is looked at. A mention further down is
/// not seen: the rebuild hint is a note near the top, and the doctor tells
/// a stale image after the update anyway.
pub const NOTES_READ: usize = 64 << 10;
const MAX_TIME_S: u64 = 15;

/// What the check came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Checked {
    Info(UpdateInfo),
    /// No usable answer; the text says why, for the log and the person.
    NotChecked(String),
}

/// [`check`], with no usable answer as `Code::UpdateFailed`.
pub fn latest(ctx: &Ctx) -> Result<UpdateInfo> {
    match check(ctx) {
        Checked::Info(info) => Ok(info),
        Checked::NotChecked(why) => Err(Error::new(
            Code::UpdateFailed,
            format!("the update check found no answer: {why}"),
        )),
    }
}

/// Asks for the latest release, compares it with this version and says
/// whether a button can install it (`selfupdate::offer`).
pub fn check(ctx: &Ctx) -> Checked {
    let cmd = Cmd::new("curl")
        .args([
            "-q",
            "--silent",
            "--show-error",
            "--fail",
            "--proto",
            PROTO,
            "--proto-redir",
            PROTO,
            "--location",
            "--max-redirs",
            "3",
            "--max-time",
            &MAX_TIME_S.to_string(),
            "--max-filesize",
            &MAX_BYTES.to_string(),
            "--user-agent",
            &format!("podstage/{}", env!("CARGO_PKG_VERSION")),
            RELEASES_API,
        ])
        .timeout(Duration::from_secs(MAX_TIME_S + 5))
        .max_output(MAX_BYTES);
    let body = match ctx.run.run(&cmd) {
        Outcome::Ran {
            status: 0,
            out,
            truncated: false,
            ..
        } => out,
        Outcome::Ran {
            truncated: true, ..
        } => return not_checked("the answer was longer than expected"),
        Outcome::Ran { status, err, .. } => {
            return not_checked(&format!("curl failed (exit {status}): {}", err.trim()));
        }
        Outcome::NoAnswer => return not_checked("no answer in time"),
        Outcome::NotFound => return not_checked("curl is not installed"),
    };
    let Ok(answer) = serde_json::from_str::<serde_json::Value>(&body) else {
        return not_checked("the answer is no JSON");
    };
    let text = |key: &str| answer.get(key).and_then(|v| v.as_str()).map(str::to_owned);
    let Some(tag) = text("tag_name") else {
        return not_checked("the answer names no release");
    };
    let Some(url) = text("html_url").filter(|u| release_page(u)) else {
        return not_checked("the answer's release page is not this project's");
    };
    if version(&tag).is_none() {
        return not_checked("the release tag is no version");
    }
    let latest = tag.trim_start_matches('v').to_owned();
    let files: Vec<String> = answer
        .get("assets")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|a| a.get("name")?.as_str().map(str::to_owned))
        .collect();
    let mut info = UpdateInfo {
        current: env!("CARGO_PKG_VERSION").to_owned(),
        newer: newer(&latest),
        latest,
        url,
        install: false,
        why: None,
        image_rebuild: answer
            .get("body")
            .and_then(|v| v.as_str())
            .is_some_and(mentions_rebuild),
    };
    selfupdate::offer(ctx, &files, &mut info);
    Checked::Info(info)
}

/// Whether `other` is a version above this one.
pub(super) fn newer(other: &str) -> bool {
    match (version(other), version(env!("CARGO_PKG_VERSION"))) {
        (Some(other), Some(own)) => other > own,
        _ => false,
    }
}

/// The notes name an image rebuild: both words, in any case, within the
/// first [`NOTES_READ`] bytes (cut back to a character boundary). A hint,
/// as the version before read it; the doctor's image check is the answer.
fn mentions_rebuild(notes: &str) -> bool {
    let mut end = notes.len().min(NOTES_READ);
    while !notes.is_char_boundary(end) {
        end -= 1;
    }
    let text = notes[..end].to_lowercase();
    text.contains("rebuild") && text.contains("image")
}

/// `url` lies below [`RELEASE_PAGES`] (both surfaces make it a link, so
/// another host, `http:` or a `javascript:` address from the server must
/// never reach them) and holds nothing a link or a shell
/// could read as more than one address: no space, quote, angle bracket,
/// backslash or control character, and no `.` or `..` path segment (also
/// as `%2e`), which a browser resolves to a page above the release pages.
fn release_page(url: &str) -> bool {
    let Some(rest) = url.strip_prefix(RELEASE_PAGES) else {
        return false;
    };
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    let dots = path.split('/').any(|segment| {
        let segment = segment.to_ascii_lowercase().replace("%2e", ".");
        segment == "." || segment == ".."
    });
    !rest.is_empty()
        && !dots
        && !url.chars().any(|c| {
            c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '\\' | '`')
        })
}

fn not_checked(why: &str) -> Checked {
    log::info!("update check: not checked: {why}");
    Checked::NotChecked(why.to_owned())
}

/// `v1.2.3` or `1.2.3` as numbers: one to four parts of at most six digits,
/// trailing zeros dropped so that `1.0` equals `1.0.0`. Anything else (a
/// pre-release suffix, a path) is no version: the tag goes into a URL, so
/// only digits and dots pass.
fn version(tag: &str) -> Option<Vec<u32>> {
    let parts: Vec<&str> = tag.strip_prefix('v').unwrap_or(tag).split('.').collect();
    if parts.len() > 4 {
        return None;
    }
    let mut numbers = parts
        .iter()
        .map(|p| {
            if p.is_empty() || p.len() > 6 || !p.bytes().all(|b| b.is_ascii_digit()) {
                None
            } else {
                p.parse().ok()
            }
        })
        .collect::<Option<Vec<u32>>>()?;
    while numbers.last() == Some(&0) {
        numbers.pop();
    }
    Some(numbers)
}
