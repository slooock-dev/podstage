//! What a device that only plays reads of a play answer, and what it may
//! ask with a start. One build of the state serves every reader and the
//! refusals of the core are written for the host; both name other
//! sandboxes and paths of the host. This module takes that
//! out at the hand-out, for the state, a job and a refusal alike.
//!
//! The text of a refusal is cut unless its code is in [`OWN_DETAIL`]: a
//! new code is cut until somebody looked at what its detail names.

use std::collections::BTreeMap;

use podstage_proto::api::{Job, StartAnswer, State};
use podstage_proto::{ApiError, Blocker, Code, Sid};

use crate::auth::rights::{self, Access};
use crate::error::{Error, Result};
use crate::i18n::{blocker_sentence, code_sentence};
use crate::run::{Caller, Ctx};

use super::BROWSER_JOIN_REFUSED;

/// The fields of a play request that an `invalid` may name: its detail and
/// its fields judge what the device sent. Every other key is one of the
/// host's setup (`sandbox[0].home`), whose text names a path.
const ASKED: &[&str] = &[
    "app",
    "beside",
    "fps_millihz",
    "game",
    "hdr",
    "kind",
    "lets_in",
    "mode",
    "own_guide",
    "resolution",
    "sandbox",
    "sealed",
    "since",
    "surface",
];

/// Codes whose detail names nothing but what was asked for. `invalid` and
/// `busy` have their own rule ([`names_only_the_asked`]).
const OWN_DETAIL: &[Code] = &[
    Code::BadRequest,
    Code::Declined,
    Code::DesktopSteamCloseFailed,
    Code::ManageOnly,
    Code::NoPreview,
    Code::NotFound,
    Code::NotRunning,
    Code::PortBusy,
    Code::SandboxSteamCloseFailed,
    Code::Unanswered,
    Code::Unauthorized,
];

/// In place of a detail that was cut and has no sentence; a surface says
/// it in its language (web/js/manage/util.mjs, the client).
pub const SEE_HOST: &str = crate::tr_key!("The log on the host names the reason.");

/// `rights::require` for a start, a login or its finish of `sandbox`; and
/// from a device that only plays no answer that closes the desktop's Steam
/// (`Code::ManageOnly`): somebody else may be playing there. `closes` are
/// the request's `confirm_desktop_steam` and `always_close_desktop_steam`,
/// the second a setting of the host as well. Runs at the gate and again in
/// the job, so a device lowered between the two closes nothing either. The
/// host's own settings close it for every device as they say.
pub(super) fn require(ctx: &Ctx, caller: &Caller, sandbox: &Sid, closes: [bool; 2]) -> Result<()> {
    rights::require(ctx, caller, sandbox)?;
    if closes.contains(&true) && rights::access(ctx, caller)?.plays_only() {
        return Err(Error::new(
            Code::ManageOnly,
            "a device that only plays does not close the Steam of the desktop",
        ));
    }
    Ok(())
}

/// `state` as the reader `access` gets it. Every reader: each sandbox
/// marked with whether it may open it, and its own right; a stream it may
/// ask to join is another device's in a sandbox it opens. A device that
/// only plays: the sandboxes it may open and their sessions alone (none of
/// an older install and no runtime session), no name of a sandbox left
/// out, no order for Steam's games, and nothing about the host's setup. Of the other devices it reads
/// those that stream a sandbox it opens too, no other. Its jobs are the
/// service's to choose, which knows who started them.
pub fn state(state: &mut State, access: &Access) {
    state.right = access.right;
    for sandbox in &mut state.sandboxes {
        sandbox.allowed = access.opens(&sandbox.name);
    }
    for session in &mut state.sessions {
        let opens = session.sandbox.as_ref().is_some_and(|s| access.opens(s));
        if let Some(stream) = &mut session.stream {
            stream.can_join &= opens && access.name.is_some() && access.name != stream.device;
        }
    }
    if !access.plays_only() {
        return;
    }
    state.sandboxes.retain(|s| s.allowed);
    for sandbox in &mut state.sandboxes {
        blockers(&mut sandbox.blockers);
    }
    let shown: Vec<Sid> = state.sandboxes.iter().map(|s| s.name.clone()).collect();
    state
        .sessions
        .retain(|s| !s.foreign && s.sandbox.as_ref().is_some_and(|sid| shown.contains(sid)));
    for session in &mut state.sessions {
        for notice in session
            .refused
            .iter_mut()
            .chain(&mut session.saves_elsewhere)
        {
            notice.holder = None;
        }
    }
    state.steam = None;
    state.hint = false;
    state.old_config_present = false;
}

/// The gates of a start for a device that only plays: without the answers
/// [`require`] refuses, and each with its sentence in place of the detail
/// (`i18n::blocker_sentence`: who closes the Steam of the desktop instead).
pub fn blockers(found: &mut [Blocker]) {
    for blocker in found {
        blocker.answers.retain(|a| {
            !matches!(
                a,
                StartAnswer::ConfirmDesktopSteam | StartAnswer::AlwaysCloseDesktopSteam
            )
        });
        blocker.detail = blocker_sentence("en", blocker).unwrap_or_else(|| SEE_HOST.to_owned());
    }
}

/// A refusal for the device `access`, which only plays.
pub fn refusal(e: &mut ApiError, access: &Access) {
    if let Some(blocked) = &mut e.blockers {
        blockers(blocked);
    }
    // The holder stays named: it streams a sandbox both open, and this
    // device has to know which one to disconnect.
    if e.extra.in_use_by.is_some() {
        e.detail = "another device streams this sandbox".to_owned();
    } else if !names_only_the_asked(e) {
        e.detail = sentence(e.code);
        e.extra.fields = None;
    }
    e.extra.container = None;
    e.extra.path = None;
    e.extra.probe_detail = None;
    e.extra.sandboxes = e.extra.sandboxes.take().and_then(|mut named| {
        named.retain(|sid| access.opens(sid));
        (!named.is_empty()).then_some(named)
    });
}

/// Whether the detail and the fields of `e` go out as they are. An
/// `invalid` that names [`ASKED`] fields and no other judges the request;
/// another one can name a path of the host in both.
fn names_only_the_asked(e: &ApiError) -> bool {
    let asked = |fields: &BTreeMap<String, String>| {
        !fields.is_empty() && fields.keys().all(|key| ASKED.contains(&key.as_str()))
    };
    match e.code {
        Code::Invalid => e.extra.fields.as_ref().is_some_and(asked),
        Code::Busy => e.detail.ends_with(BROWSER_JOIN_REFUSED),
        code => OWN_DETAIL.contains(&code),
    }
}

/// A job the device `access`, which only plays, started itself: its log
/// and its steps name whatever the start came across, so they stay at the
/// host, and a failed one reads as [`refusal`]. Its summary in the state
/// carries no step either.
pub fn job(job: &mut Job, access: &Access) {
    job.log = Vec::new();
    job.progress = None;
    let Some(code) = job.code else {
        return;
    };
    let mut e = ApiError {
        code,
        detail: job.error.take().unwrap_or_default(),
        blockers: Some(std::mem::take(&mut job.blockers)),
        extra: std::mem::take(&mut job.extra),
    };
    // The start looked at paths of the host by now.
    if e.code == Code::NotFound {
        e.detail = SEE_HOST.to_owned();
    }
    refusal(&mut e, access);
    job.error = Some(e.detail);
    job.blockers = e.blockers.unwrap_or_default();
    job.extra = e.extra;
}

fn sentence(code: Code) -> String {
    code_sentence("en", code).unwrap_or_else(|| SEE_HOST.to_owned())
}
