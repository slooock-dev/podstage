//! The Steam clients a start closes before its container (R-SES-01): the
//! sandbox's own Steam on the desktop (the answer `close_sandbox_steam`)
//! and the desktop's Steam (the setting `close_desktop_steam`, or the
//! answer `confirm_desktop_steam`). A Steam of the HOME beside the session
//! rewrites the files the session's Steam writes; a desktop Steam with the
//! sandbox's account makes every taken-over game fail on both sides.

use std::path::Path;

use podstage_proto::api::{BLOCKERS, StartRequest};
use podstage_proto::{Blocker, Code, Sid};

use crate::config::Config;
use crate::error::{Error, Result};
use crate::run::{Ctx, Progress};
use crate::sandbox::hostlogin::{
    close_desktop_steam, desktop_steam_close_failed, same_account, sandbox_homes, shutdown_steam,
    steam_env,
};
use crate::steam::{Fact, procs};

use crate::session::gates;

/// How long the sandbox's Steam is given to exit, polled once a second.
const SANDBOX_POLLS: u32 = 30;

/// Closes the Steam of `sid` (HOME `home`) on the desktop: `steam
/// -shutdown` with the HOME's environment, then polled (`shutdown_steam`).
/// Not known to be closed after [`SANDBOX_POLLS`] seconds:
/// `Code::SandboxSteamCloseFailed`.
pub(super) fn close_sandbox(
    ctx: &Ctx,
    sid: &Sid,
    home: &Path,
    progress: &dyn Progress,
) -> Result<()> {
    if procs::sandbox_steam_open(ctx, home) == Fact::No {
        return Ok(());
    }
    progress.step(&format!("closing the Steam of {sid} on the desktop"));
    let closed = || procs::sandbox_steam_open(ctx, home) == Fact::No;
    if shutdown_steam(ctx, &steam_env(home)?, SANDBOX_POLLS, closed) {
        return Ok(());
    }
    Err(Error::new(
        Code::SandboxSteamCloseFailed,
        format!("the Steam of {sid} did not close; close it on the desktop"),
    ))
}

/// The desktop Steam before a start that runs Steam in `sid` (HOME
/// `home`): closed with the setting on or the answer `confirm_desktop_steam`.
/// Then, while the sandbox shows a taken-over game (`taken_over`) and the
/// desktop Steam runs with its account: `Code::DesktopSteamCloseFailed`
/// after a close, the take-overs left out with the answer
/// `leave_out_taken_over` (true), else `Code::Blocked` with
/// `desktop_steam_account` (it started since the gates). False: nothing
/// is left out.
pub(super) fn desktop(
    ctx: &Ctx,
    cfg: &Config,
    req: &StartRequest,
    home: &Path,
    taken_over: bool,
    progress: &dyn Progress,
) -> Result<bool> {
    let homes = sandbox_homes(ctx, cfg);
    let close = cfg.host.close_desktop_steam || req.confirm_desktop_steam;
    if close {
        let _ = close_desktop_steam(ctx, &homes, progress);
    }
    if !taken_over || !same_account(ctx, &homes, home) {
        return Ok(false);
    }
    if close {
        return Err(desktop_steam_close_failed());
    }
    if req.leave_out_taken_over {
        progress.step("the desktop Steam runs with the same account: taken-over games left out");
        return Ok(true);
    }
    let code = Code::DesktopSteamAccount;
    let answers = BLOCKERS
        .iter()
        .find(|(c, _)| *c == code)
        .map(|(_, a)| a.to_vec())
        .unwrap_or_default();
    let blocker = Blocker::new(
        code,
        "the desktop Steam runs with the same account; taken-over games would fail on both \
         sides (close it, or leave them out)",
        answers,
    );
    Err(gates::blocked(&req.sandbox, vec![blocker]))
}
