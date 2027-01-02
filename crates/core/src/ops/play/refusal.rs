//! The sentences a person reads on the client for a refused launch or
//! resume: what the head answers Moonlight.

use std::path::Path;

use podstage_proto::host::{Failure, HostCode};
use podstage_proto::{Code, Sid};

use crate::error::Error;
use crate::i18n::{code_sentence, tr};
use crate::sandbox::HOME_FOLDER;
use crate::session::hostlink::no_codec;

use super::device::{HOLDER, SANDBOX};

/// What the head answers Moonlight for a refused call, in `lang`: the
/// sentence a person reads on the client. `in_use` (with the holder's
/// name where known) for a sandbox another device streams, else
/// `launch_failed` carrying the refusal's HTTP status.
pub fn failure(e: &Error, lang: &str) -> Failure {
    let sandbox = e.extra.get(SANDBOX).and_then(|v| v.as_str());
    let name = sandbox.unwrap_or("podstage");
    let holder = e.extra.get(HOLDER).and_then(|v| v.as_str());
    // A streamer that probed no codec: the probe's cause, not the code's
    // sentence (which names the vendor gate).
    if let Some(problem) = no_codec::problem_of(e) {
        return Failure {
            code: HostCode::LaunchFailed.into(),
            status: e.code.http_status(),
            text: no_codec::sentence(lang, name, &problem),
        };
    }
    let text = match (e.code, holder) {
        (Code::Busy, Some(device)) => {
            let text = if device.is_empty() {
                tr(
                    lang,
                    "{sandbox} is in use by another device. Disconnect there first.",
                    &[("sandbox", name)],
                )
            } else {
                tr(
                    lang,
                    "{sandbox} is in use by {device}. Disconnect there first.",
                    &[("sandbox", name), ("device", device)],
                )
            };
            return Failure::new(HostCode::InUse, text);
        }
        (Code::Forbidden, _) => tr(
            lang,
            "This device may not open {sandbox}.",
            &[("sandbox", name)],
        ),
        (Code::Blocked, _) => blocker_sentence(e, lang).unwrap_or_else(|| e.detail.clone()),
        (Code::Invalid, _) if other_range(e) => tr(
            lang,
            "{sandbox} runs with the other HDR setting. Change HDR in Moonlight, or end the session first.",
            &[("sandbox", name)],
        ),
        (Code::Invalid, _) if e.extra.contains_key(HOME_FOLDER) => {
            // The folder's name only: the path could name the host account.
            let path = e.extra.get(HOME_FOLDER).and_then(|v| v.as_str());
            let folder = path.and_then(|p| Path::new(p).file_name()?.to_str());
            tr(
                lang,
                "The HOME of {sandbox} cannot be reached: the folder {folder} is missing. Connect its drive or change the HOME on the host.",
                &[("sandbox", name), ("folder", folder.unwrap_or("/"))],
            )
        }
        (Code::NotFound, _) if sandbox.is_none() => {
            tr(lang, "This app is no longer on the host.", &[])
        }
        (Code::NotFound, _) => tr(
            lang,
            "{sandbox} does not run. Open it again.",
            &[("sandbox", name)],
        ),
        (Code::NoAnswer, _) if sandbox.is_some() => still_starting_text(lang, name),
        (code, _) => code_sentence(lang, code)
            .unwrap_or_else(|| tr(lang, "The start of '{name}' failed.", &[("name", name)])),
    };
    Failure {
        code: HostCode::LaunchFailed.into(),
        status: e.code.http_status(),
        text,
    }
}

/// The running session has the other dynamic range.
pub(super) fn other_range(e: &Error) -> bool {
    let fields = e.extra.get("fields");
    fields.is_some_and(|fields| fields.get("hdr").is_some())
}

/// The answer for a launch whose start still runs when Moonlight's wait
/// ends: the session keeps starting and the idle stop ends it unless a
/// launch comes.
pub fn still_starting_text(lang: &str, sandbox: &str) -> String {
    tr(
        lang,
        "{sandbox} is still starting. Open it again in a moment.",
        &[("sandbox", sandbox)],
    )
}

pub(super) fn still_starting(sid: &Sid) -> Error {
    Error::new(
        Code::NoAnswer,
        format!("{sid} started after Moonlight's wait ended"),
    )
    .with(SANDBOX, sid.as_str())
}

/// The sentence of one blocker of a `blocked` refusal: `other_session`
/// when it is among them, since no other answer helps while that session
/// runs, else the first in contract order.
fn blocker_sentence(e: &Error, lang: &str) -> Option<String> {
    let blockers: Vec<podstage_proto::Blocker> =
        serde_json::from_value(e.extra.get("blockers")?.clone()).ok()?;
    let first = blockers
        .iter()
        .find(|b| b.code == Code::OtherSession)
        .or(blockers.first())?;
    code_sentence(lang, first.code).or_else(|| Some(first.detail.clone()))
}
