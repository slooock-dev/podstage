//! Whether a start of a sandbox may run: one pure function over the
//! config, the sessions that run and the facts (0.11 design 6.8). The
//! cheap check every surface shows and the admission step under the lock
//! both call it, so they never disagree.
//!
//! The blockers come one per code, in the order of the contract's table
//! (`api::BLOCKERS`). A blocker whose answers the request sends is
//! cleared. The rules between sessions (`other_session`, `max_sessions`,
//! `library_rw_exclusive`, `same_account`, `shared_rw_path`, `no_answer`,
//! `busy`) name no answers, so no request field passes them.
//!
//! A part of the facts nobody read (`Listing::NotListed`,
//! `HostLock::NotRead`, `GameWrites::NotRead`) refuses with `no_answer`:
//! a check that lacks it says so instead of passing.
//!
//! A start of the runtime session (`Sid::RUNTIME`) meets only the rules
//! that need no sandbox: the image (present; its contract label is not
//! asked), the GPU, and whether anything runs.

use std::path::PathBuf;

use podstage_proto::api::{BLOCKERS, StartAnswer};
use podstage_proto::host::CONTRACT;
use podstage_proto::{Blocker, Code, Sid};

use crate::config::{ASK, Config, SandboxConfig, Surface};
use crate::paths::GPU_VENDOR_VAR;
use crate::podman::calls::{Inspect, OLD_CONTAINER};
use crate::steam::Fact;

mod between;

use between::between_sessions;

use super::{
    CONTRACT_LABEL, Facts, GameWrites, HostLock, Image, Kind, LAUNCHER_LABEL, Listing,
    RESOLUTION_PRESETS, SessionInfo,
};

/// The blockers a start of `sid` of `kind` meets, given the sessions that
/// run and `facts`; empty when it may start. `running` may hold dead and
/// stale entries; only those that count ([`SessionInfo::counts`]) do. A
/// counting entry of `sid` itself is `busy`.
pub fn blockers(
    cfg: &Config,
    sid: &Sid,
    kind: Kind,
    running: &[SessionInfo],
    facts: &Facts,
) -> Vec<Blocker> {
    let mut out = Found::default();
    if let Some(sandbox) = find(cfg, sid) {
        sandbox_gates(cfg, sandbox, kind, facts, &mut out);
    }
    machine_gates(sid, facts, &mut out);
    between_sessions(cfg, sid, kind, running, facts, &mut out);
    out.finish(&facts.answers)
}

/// The blockers found so far, one per code.
#[derive(Default)]
struct Found(Vec<Blocker>);

impl Found {
    /// A blocker of `code`. A second one of the same code joins the first:
    /// details joined, answers those both name, so an answer clears it only
    /// if it clears each part.
    fn add(&mut self, code: Code, detail: impl Into<String>, answers: Vec<StartAnswer>) {
        let detail = detail.into();
        match self.0.iter_mut().find(|b| b.code == code) {
            Some(b) => {
                b.detail = format!("{}; {detail}", b.detail);
                b.answers.retain(|a| answers.contains(a));
            }
            None => self.0.push(Blocker::new(code, detail, answers)),
        }
    }

    /// Those the request does not answer, in the contract's order.
    fn finish(mut self, sent: &[StartAnswer]) -> Vec<Blocker> {
        self.0
            .retain(|b| !b.answers.iter().any(|a| sent.contains(a)));
        self.0.sort_by_key(|b| rank(b.code));
        self.0
    }
}

/// The answers the contract's table names for `code`.
fn table(code: Code) -> Vec<StartAnswer> {
    BLOCKERS
        .iter()
        .find(|(c, _)| *c == code)
        .map(|(_, answers)| answers.to_vec())
        .unwrap_or_default()
}

fn rank(code: Code) -> usize {
    BLOCKERS
        .iter()
        .position(|(c, _)| *c == code)
        .unwrap_or(BLOCKERS.len())
}

fn find<'a>(cfg: &'a Config, sid: &Sid) -> Option<&'a SandboxConfig> {
    cfg.sandboxes.iter().find(|s| &s.name == sid)
}

/// The gates of the sandbox itself (F-SES-06).
fn sandbox_gates(
    cfg: &Config,
    sandbox: &SandboxConfig,
    kind: Kind,
    facts: &Facts,
    out: &mut Found,
) {
    let name = &sandbox.name;
    let login = kind == Kind::Login;
    // A login is Big Picture's sign-in, whatever surface was asked for.
    let podstage = !login && facts.surface == Surface::Podstage;
    let steam = !podstage && sandbox.steam;
    if steam && !login {
        set_up(name, facts, out);
    }
    if !podstage && !sandbox.steam {
        out.add(
            Code::SteamOff,
            format!("{name} has no Steam; start it with the podstage surface"),
            Vec::new(),
        );
    }
    if podstage
        && matches!(
            facts.image,
            Image::Present {
                launcher: false,
                ..
            }
        )
    {
        out.add(
            Code::LauncherImage,
            format!("the session image has no podstage launcher (label {LAUNCHER_LABEL})"),
            Vec::new(),
        );
    }
    sandbox_steam(name, facts, out);
    if sandbox.resolution == ASK {
        let mut blocker = Blocker::new(
            Code::ResolutionNeeded,
            format!("{name} asks for its resolution at each start; send one"),
            table(Code::ResolutionNeeded),
        );
        let presets = RESOLUTION_PRESETS.iter().map(|p| p.0.to_owned());
        blocker.choices = Some(presets.collect());
        out.0.push(blocker);
    }
    match &facts.host_lock {
        _ if login => {}
        HostLock::Read(held) if held.is_empty() => {}
        HostLock::Read(held) => out.add(
            Code::HostLock,
            format!(
                "running on the desktop, a start would break them: {}",
                held.join(", ")
            ),
            table(Code::HostLock),
        ),
        HostLock::NotRead => out.add(
            Code::NoAnswer,
            format!("the games the desktop holds were not read for {name}"),
            Vec::new(),
        ),
    }
    desktop_steam(cfg, name, login, steam, facts, out);
}

/// `not_set_up` and `no_login` of a play start on Big Picture.
fn set_up(name: &Sid, facts: &Facts, out: &mut Found) {
    let set_up = match facts.bootstrapped {
        Fact::Yes => None,
        Fact::No => Some(format!(
            "{name} is not set up: its Steam never ran; log in through the host login"
        )),
        Fact::Unknown => Some(format!(
            "cannot tell whether {name} is set up: its Steam folder cannot be read"
        )),
    };
    if let Some(detail) = set_up {
        out.add(Code::NotSetUp, detail, Vec::new());
    }
    let login = match facts.logged_in {
        Fact::Yes => None,
        Fact::No => Some(format!(
            "{name} has no Steam login yet; log in through the host login"
        )),
        Fact::Unknown => Some(format!("the Steam login of {name} cannot be read")),
    };
    if let Some(detail) = login {
        out.add(Code::NoLogin, detail, Vec::new());
    }
}

/// `sandbox_steam_open`. A host login lease that waits for its Steam, or
/// one that cannot be read, carries no answer: a start must not free a HOME
/// the desktop is about to start Steam on.
fn sandbox_steam(name: &Sid, facts: &Facts, out: &mut Found) {
    let code = Code::SandboxSteamOpen;
    match (facts.lease_waiting, facts.sandbox_steam) {
        (Fact::Yes, _) => out.add(
            code,
            format!("a host login of {name} waits for its Steam to start"),
            Vec::new(),
        ),
        (Fact::Unknown, _) => out.add(
            code,
            format!(
                "the host login lease of {name} cannot be read; a new host login of {name} replaces it"
            ),
            Vec::new(),
        ),
        (Fact::No, Fact::Yes) => out.add(
            code,
            format!("the Steam of {name} is open on the desktop; it is closed for the start"),
            table(code),
        ),
        (Fact::No, Fact::Unknown) => out.add(
            code,
            format!("cannot tell whether the Steam of {name} is open on the desktop"),
            table(code),
        ),
        (Fact::No, Fact::No) => {}
    }
}

/// `desktop_steam` and `desktop_steam_account`.
fn desktop_steam(
    cfg: &Config,
    name: &Sid,
    login: bool,
    steam: bool,
    facts: &Facts,
    out: &mut Found,
) {
    let host = &cfg.host;
    // Only a device is asked: at the host the setting is the standing
    // answer, and so is the remembered "always close".
    if steam
        && facts.device
        && host.close_desktop_steam
        && !host.close_desktop_steam_remote
        && facts.desktop_steam.possible()
    {
        let detail = match facts.desktop_steam {
            Fact::Yes => "the desktop Steam runs; it is closed when the session starts",
            _ => {
                "the desktop Steam may run (a process cannot be read); it is closed when the session starts"
            }
        };
        out.add(Code::DesktopSteam, detail, table(Code::DesktopSteam));
    }
    // Asked of every caller: with the setting off nothing closes the
    // desktop Steam. A login writes no shortcuts, so those of the last
    // session stay and would launch beside the desktop Steam: no answer.
    // Only a known same account is in the way (see `Facts::desktop_account`).
    if steam && facts.taken_over && !host.close_desktop_steam && facts.desktop_account == Fact::Yes
    {
        let what = format!("the desktop Steam runs with the account of {name}");
        let (answers, way) = if login {
            (Vec::new(), "close it first")
        } else {
            (
                table(Code::DesktopSteamAccount),
                "close it, or leave them out",
            )
        };
        out.add(
            Code::DesktopSteamAccount,
            format!("{what}; games run in the desktop prefix would fail on both sides ({way})"),
            answers,
        );
    }
}

/// `gpu_unknown`, and the image: `image_missing`, or `no_answer` when
/// podman is silent about it. A sandbox start also needs the image's
/// contract label to name this build's host contract: without a streamer
/// of that contract the start would end in a container nobody can talk
/// to. The runtime session runs no streamer and skips that check.
fn machine_gates(sid: &Sid, facts: &Facts, out: &mut Found) {
    if !facts.gpu_known {
        out.add(
            Code::GpuUnknown,
            format!(
                "no GPU of a known vendor (NVIDIA, AMD, Intel) was found; {GPU_VENDOR_VAR} names one"
            ),
            Vec::new(),
        );
    }
    match &facts.image {
        Image::Present { contract, .. }
            if *sid != Sid::RUNTIME && *contract != CONTRACT.to_string() =>
        {
            let detail = if contract.is_empty() {
                format!("the session image carries no streamer (no label {CONTRACT_LABEL})")
            } else {
                format!(
                    "the session image's streamer speaks host contract {contract}, this build {CONTRACT} (label {CONTRACT_LABEL})"
                )
            };
            out.add(Code::ImageMissing, detail, Vec::new());
        }
        Image::Present { .. } => {}
        Image::Missing => out.add(
            Code::ImageMissing,
            "the session image is not built",
            Vec::new(),
        ),
        Image::Unreadable(detail) => out.add(
            Code::ImageMissing,
            format!("the session image cannot be read: {detail}"),
            Vec::new(),
        ),
        Image::NoAnswer(detail) => out.add(
            Code::NoAnswer,
            format!("podman gave no answer about the session image: {detail}"),
            Vec::new(),
        ),
    }
}
