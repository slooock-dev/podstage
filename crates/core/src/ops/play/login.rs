//! The streamed login (F-SES-02, F-SES-03): a session that shows Steam's
//! sign-in over the stream, with no provisioning and no game, streamed
//! like any session (a ticket, Moonlight's launch); and its finish, which
//! stops that login session and starts the regular one in its place.
//!
//! No gate keeps a login from signing in to the account of another
//! session: Steam's choice wins (0.11 decision 17), `same_account` judges
//! only sessions whose login is known.

use podstage_proto::api::{FinishLogin, LoginRequest, StartRequest, Started, Surface};
use podstage_proto::{Blocker, Code, Sid};

use crate::auth::{devices, rights};
use crate::config::{self, ASK};
use crate::error::{Error, Result};
use crate::ops::host;
use crate::podman::argv::Host;
use crate::run::{Caller, Ctx, Progress};
use crate::session::state::{self, Record};
use crate::session::{Kind, gates, lifecycle};

use super::device::{held, registered};
use super::{filled, reader, unlocked};

/// The start request of a login.
fn login_start(req: &LoginRequest) -> StartRequest {
    StartRequest {
        sandbox: req.sandbox.clone(),
        resolution: req.resolution.clone(),
        surface: None,
        force: false,
        close_sandbox_steam: req.close_sandbox_steam,
        confirm_desktop_steam: req.confirm_desktop_steam,
        always_close_desktop_steam: req.always_close_desktop_steam,
        leave_out_taken_over: false,
        game: None,
    }
}

/// The refusals of a login that answer before any lane is busy:
/// `Code::Forbidden` for a sandbox the caller may not open (first),
/// `Code::ManageOnly` as [`reader::require`], `Code::NotFound` for an
/// unknown sandbox, `Code::Invalid` for a resolution that names none.
pub fn login_request(ctx: &Ctx, caller: &Caller, req: &LoginRequest) -> Result<()> {
    reader::require(
        ctx,
        caller,
        &req.sandbox,
        [req.confirm_desktop_steam, req.always_close_desktop_steam],
    )?;
    lifecycle::resolution(&config::load(ctx)?, &login_start(req)).map(drop)
}

/// What refuses a login before it is a job: `Code::Forbidden`,
/// `Code::Busy` while another process holds the sandbox's session lock,
/// `Code::Blocked` with the blockers of a login (F-SES-06: no set-up or
/// login gates, no host lock). The login decides again under its lock.
pub fn login_gate(ctx: &Ctx, caller: Caller, req: &LoginRequest) -> Result<()> {
    rights::require(ctx, &caller, &req.sandbox)?;
    unlocked(ctx, &req.sandbox)?;
    let start = login_start(req);
    let found = gates::check_as(ctx, caller, &start, Kind::Login, false, |cfg, facts| {
        filled(ctx, cfg, &start.sandbox, facts)?;
        lifecycle::as_login(&start.sandbox, facts);
        Ok(())
    })?;
    refuse(&req.sandbox, found)
}

/// Starts the login session of `req.sandbox` (`lifecycle::login`).
/// `Code::Forbidden` for a sandbox the caller may not open, checked again
/// here: rights narrowed after the gate refuse the job.
pub fn login(
    ctx: &Ctx,
    caller: Caller,
    req: LoginRequest,
    progress: &dyn Progress,
) -> Result<Started> {
    login_on(ctx, caller, req, progress, &Host::this(ctx))
}

/// [`login`] with the host `on` (a test's host tree).
pub fn login_on(
    ctx: &Ctx,
    caller: Caller,
    req: LoginRequest,
    progress: &dyn Progress,
    on: &Host,
) -> Result<Started> {
    reader::require(
        ctx,
        &caller,
        &req.sandbox,
        [req.confirm_desktop_steam, req.always_close_desktop_steam],
    )?;
    lifecycle::login_on(ctx, caller, &login_start(&req), progress, on)
}

/// What refuses a finished login before it is a job: `Code::Forbidden`,
/// `Code::NotFound` for an unknown sandbox, `Code::Busy` while another
/// process holds the session lock, `Code::NotRunning` unless a login
/// session of the sandbox runs (of the start `since` names, when sent),
/// `Code::Busy` with `in_use_by` while another device holds its stream
/// ([`not_held_by_other`]), `Code::Blocked` with the blockers of the
/// regular start beside that login session (`no_login` while Steam has no
/// sign-in in its HOME). Nothing is stopped here.
pub fn finish_gate(ctx: &Ctx, caller: Caller, req: &FinishLogin) -> Result<()> {
    reader::require(
        ctx,
        &caller,
        &req.sandbox,
        [req.confirm_desktop_steam, req.always_close_desktop_steam],
    )?;
    crate::sandbox::find(&config::load(ctx)?, &req.sandbox)?;
    unlocked(ctx, &req.sandbox)?;
    checked_login(ctx, caller, req).map(drop)
}

/// The login session [`finish_gate`] checks, once the regular start beside
/// it meets no blocker.
fn checked_login(ctx: &Ctx, caller: Caller, req: &FinishLogin) -> Result<Record> {
    let login = running_login(ctx, &req.sandbox, req.since)?;
    not_held_by_other(ctx, &caller, &req.sandbox, &login)?;
    let start = regular_start(&config::load(ctx)?, req, &login);
    let found = gates::check_as(ctx, caller, &start, Kind::Play, true, |cfg, facts| {
        filled(ctx, cfg, &start.sandbox, facts)
    })?;
    refuse(&req.sandbox, found)?;
    Ok(login)
}

/// Replaces the login session of `req.sandbox` with its regular session
/// (F-SES-03): the login session and the blockers checked as in
/// [`finish_gate`] (nothing is stopped for a start that is blocked), stopped
/// only while the state still names that login (`lifecycle::stop_login`,
/// T-SES-07: a session started since keeps running and the answer is
/// `Code::NotRunning`), then the regular start on Big Picture (the login
/// is Steam's, its continue shows the library the login made), its
/// surface not stored, a sandbox that asks for its resolution at the
/// login's. A gate that comes up between the stop and the start refuses
/// the start with the login session gone.
pub fn finish_login(
    ctx: &Ctx,
    caller: Caller,
    req: FinishLogin,
    progress: &dyn Progress,
) -> Result<Started> {
    finish_login_on(ctx, caller, req, progress, &Host::this(ctx))
}

/// [`finish_login`] with the host `on` (a test's host tree).
pub fn finish_login_on(
    ctx: &Ctx,
    caller: Caller,
    req: FinishLogin,
    progress: &dyn Progress,
    on: &Host,
) -> Result<Started> {
    let sid = &req.sandbox;
    reader::require(
        ctx,
        &caller,
        sid,
        [req.confirm_desktop_steam, req.always_close_desktop_steam],
    )?;
    let checked = checked_login(ctx, caller.clone(), &req)?;
    let Some(login) = lifecycle::stop_login(ctx, sid, checked.started)? else {
        return Err(not_running(sid, "a session started since runs instead"));
    };
    progress.step("the login session stopped");
    let start = regular_start(&config::load(ctx)?, &req, &login);
    lifecycle::start_after_login(ctx, caller, &start, progress, on)
}

/// The state of the login session of `sid` that runs, of the start
/// `since` when sent; `Code::NotRunning` otherwise.
fn running_login(ctx: &Ctx, sid: &Sid, since: Option<u64>) -> Result<Record> {
    match state::load(ctx, sid)? {
        Some(record)
            if record.kind == Kind::Login
                && record.container.is_some()
                && since.is_none_or(|s| s == record.started) =>
        {
            Ok(record)
        }
        _ => Err(not_running(sid, "no login session of it runs")),
    }
}

/// `Code::Busy` with `in_use_by` (the holder's name where the register
/// knows it) while another device holds the stream of `login` (starting,
/// streaming or grace): in grace any device may resume a stream, and a
/// finish then would cut that device's login stream before its sign-in
/// settled, silently. The holder is matched to the caller by device id,
/// never by name: two devices can share one. A Moonlight certificate is
/// the caller's own when the caller paired it; one the host's
/// owner paired is another's. The caller's own hold passes (its grace
/// after a disconnect), and so does the host's owner. A register that
/// does not read refuses.
fn not_held_by_other(ctx: &Ctx, caller: &Caller, sid: &Sid, login: &Record) -> Result<()> {
    let Caller::Device(id) = caller else {
        return Ok(());
    };
    // A file from before this start is another session's.
    let Some(file) = host::stream(ctx, sid).filter(|f| f.since >= login.started) else {
        return Ok(());
    };
    let Some(holder) = host::holder_of(file) else {
        return Ok(());
    };
    let known = registered(ctx, &holder)?;
    if known.as_ref().is_some_and(|d| &d.id == id) {
        return Ok(());
    }
    if host::is_cert(&holder) && devices::paired_by(ctx, &holder)?.as_ref() == Some(id) {
        return Ok(());
    }
    Err(held(sid, known.map(|d| d.name)))
}

fn not_running(sid: &Sid, why: &str) -> Error {
    Error::new(Code::NotRunning, format!("{sid}: {why}"))
}

/// The regular start after `login`: Big Picture, the request's answers,
/// and for a sandbox that asks for its resolution the login's.
fn regular_start(cfg: &config::Config, req: &FinishLogin, login: &Record) -> StartRequest {
    let asks = cfg
        .sandboxes
        .iter()
        .any(|s| s.name == req.sandbox && s.resolution == ASK);
    StartRequest {
        sandbox: req.sandbox.clone(),
        resolution: (asks && !login.resolution.is_empty()).then(|| login.resolution.clone()),
        surface: Some(Surface::Bigpicture),
        force: req.force,
        close_sandbox_steam: req.close_sandbox_steam,
        confirm_desktop_steam: req.confirm_desktop_steam,
        always_close_desktop_steam: req.always_close_desktop_steam,
        leave_out_taken_over: req.leave_out_taken_over,
        game: None,
    }
}

/// `Code::Blocked` with `found`, none: ok.
fn refuse(sid: &Sid, found: Vec<Blocker>) -> Result<()> {
    if found.is_empty() {
        Ok(())
    } else {
        Err(gates::blocked(sid, found))
    }
}
