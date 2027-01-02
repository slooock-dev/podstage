//! A Moonlight device's launch, resume and quit as the head relays them
//! (host contract `head.launch`, `head.resume`, `head.cancel`; 0.11
//! design 6.3, 6.8). Each call names its device by the register's entry
//! the head's `cert_sha256` resolves to; the companion looks it up.
//!
//! The rights hold at every step a device could slip past: before
//! anything is read or started (`rights::require`, as every play entry),
//! once more after `prepare` before the RTSP port goes out (a rights read
//! that fails counts as "may not"; [`prepare_on`], the stream ticket's
//! too), and while it streams ([`end_revoked`], driven by the companion's
//! look, for a Moonlight device and a podstage client alike). A device
//! revoked or narrowed during a cold start or a stream would otherwise
//! keep the stream of a sandbox it may no longer open, silently.

use std::time::{Duration, Instant};

use podstage_proto::api::{StartRequest, StopRequest};
use podstage_proto::host::{
    HeadCancel, HeadLaunch, HeadResume, LAUNCH_ANSWER_S, Mode, PAGE_JOIN_REFUSED, PrepareAnswer,
    PrepareRequest,
};
use podstage_proto::{Code, DeviceId, Sid};

use crate::auth::devices::{self, Device};
use crate::auth::rights;
use crate::config::{self, ASK, Config};
use crate::error::{Error, Result};
use crate::ops::host;
use crate::podman::argv::Host;
use crate::run::{Caller, Ctx, Progress};
use crate::session::files::{self, App};
use crate::session::hostlink::{Hello, Link};
use crate::session::state::{self, Record};
use crate::session::{Kind, apps, lifecycle};

use super::queued;
use super::refusal::still_starting;

/// What a connect to a session's streamer waits for its socket.
const CONNECT_WAIT: Duration = Duration::from_secs(5);
/// What `cancel` waits: a launch under way finishes first (the streamer's
/// 60 s bound), then the stream ends.
pub const CANCEL_WAIT: Duration = Duration::from_secs(75);
/// The extra that names the sandbox of a refused call, for [`failure`].
pub(super) const SANDBOX: &str = "sandbox";
/// The extra that marks a sandbox another device holds, for [`failure`]:
/// the holder's name, empty when the register does not know it.
pub(super) const HOLDER: &str = "in_use_by";

/// Launches the sandbox of `call.app_id` for `device`: its rights first
/// (`Code::Forbidden`, nothing read before it but the app id), then its
/// mode (`Code::Invalid` for a zero or out-of-range one); a running
/// session is prepared as it is; a stopped one starts with the device as
/// its origin through the ordinary start and its gates (no answer given:
/// a blocker is the refusal), then is prepared. A sandbox that asks for
/// its resolution starts at the client's mode, the answer Moonlight gave.
/// `Code::Busy` with the holder's name while another device streams it.
/// Returns within [`LAUNCH_ANSWER_S`] or fails: a start that ends later
/// is left running for the idle stop.
pub fn device_launch(ctx: &Ctx, device: &Device, call: HeadLaunch) -> Result<PrepareAnswer> {
    device_launch_on(ctx, device, call, &Host::this(ctx))
}

/// [`device_launch`] with the host `on` (a test's host tree).
pub fn device_launch_on(
    ctx: &Ctx,
    device: &Device,
    call: HeadLaunch,
    on: &Host,
) -> Result<PrepareAnswer> {
    let deadline = Instant::now() + Duration::from_secs(LAUNCH_ANSWER_S);
    let cfg = config::load(ctx)?;
    let sid = sandbox_of(&cfg, call.app_id)?;
    let caller = Caller::Device(device.id.clone());
    rights::require(ctx, &caller, &sid).map_err(|e| e.with(SANDBOX, sid.as_str()))?;
    // Before any start or prepare: the streamer refuses a zero mode only
    // after the call reached it, and a crafted one must not get that far.
    let (w, h, fps) = (call.mode.width, call.mode.height, call.mode.fps);
    let mode = super::stream::checked(w, h, fps, call.mode.fps_millihz)
        .map_err(|e| e.with(SANDBOX, sid.as_str()))?;
    let record = match state::load_session(ctx, &sid)? {
        Some(record) if record.container.is_some() => record,
        Some(_) => {
            return Err(
                Error::new(Code::Busy, format!("{sid} is starting")).with(SANDBOX, sid.as_str())
            );
        }
        None => {
            let entry = cfg.sandboxes.iter().find(|s| s.name == sid);
            let asks = entry.is_some_and(|s| s.resolution == ASK);
            let mode = &call.mode;
            let req = StartRequest {
                sandbox: sid.clone(),
                resolution: asks.then(|| format!("{}x{}@{}", mode.width, mode.height, mode.fps)),
                surface: None,
                force: false,
                close_sandbox_steam: false,
                confirm_desktop_steam: false,
                always_close_desktop_steam: false,
                leave_out_taken_over: false,
                game: None,
            };
            let progress = Logged(&sid);
            lifecycle::start_for_device(ctx, caller.clone(), &req, &progress, on)
                .map_err(|e| e.with(SANDBOX, sid.as_str()))?;
            if Instant::now() >= deadline {
                return Err(still_starting(&sid));
            }
            started(ctx, &sid)?
        }
    };
    let hdr = call.hdr && cfg.experimental.contains("hdr");
    let queued = queued::pending(ctx, &sid, &record);
    let app = files::app_command(App::of(record.kind, record.surface), queued);
    let req = PrepareRequest {
        id: 0,
        device: Some(call.device.clone()),
        app_id: call.app_id,
        mode,
        keys: call.keys,
        audio: call.audio,
        hdr,
        bitrate_kbps: call.bitrate_kbps,
        app: Some(app),
        own_guide: false,
        sealed: false,
        lets_in: false,
        beside: None,
        peer: call.peer,
    };
    let answer = prepare(ctx, &sid, &record, &caller, req, deadline)?;
    queued::sent(ctx, &sid, &record, queued, !answer.resumed);
    Ok(answer)
}

/// A resume of the running stream session of `call.app_id` for `device`
/// with new keys: its rights first, then `prepare` without an app.
/// `Code::NotFound` when the sandbox's session does not run.
pub fn device_resume(ctx: &Ctx, device: &Device, call: HeadResume) -> Result<PrepareAnswer> {
    let deadline = Instant::now() + Duration::from_secs(LAUNCH_ANSWER_S);
    let cfg = config::load(ctx)?;
    let sid = sandbox_of(&cfg, call.app_id)?;
    let caller = Caller::Device(device.id.clone());
    rights::require(ctx, &caller, &sid).map_err(|e| e.with(SANDBOX, sid.as_str()))?;
    let record = started(ctx, &sid)?;
    let mode = host::stream(ctx, &sid)
        .and_then(|s| s.mode)
        .unwrap_or_else(|| record_mode(&record));
    let req = PrepareRequest {
        id: 0,
        device: Some(call.device.clone()),
        app_id: call.app_id,
        mode,
        keys: call.keys,
        audio: call.audio,
        hdr: call.hdr && cfg.experimental.contains("hdr"),
        bitrate_kbps: None,
        app: None,
        own_guide: false,
        sealed: false,
        lets_in: false,
        beside: None,
        peer: call.peer,
    };
    prepare(ctx, &sid, &record, &caller, req, deadline)
}

/// Moonlight's quit: ends each stream session `call.device` holds
/// (`cancel` naming the device, then a session the device started is
/// stopped through [`super::stop`], its final save sync included; the stop
/// runs also when the cancel failed, it ends the stream too). A device's
/// login session only loses its stream: the client finishes the sign-in
/// after the stream ended, and the idle stop ends a login nobody finishes.
/// Every sandbox is tried; a failure in one is reported with all others at
/// the end, never stops the rest. Ok also when none runs.
pub fn device_cancel(ctx: &Ctx, call: &HeadCancel) -> Result<()> {
    let mut failed = Vec::new();
    for sid in state::sids(ctx)? {
        let holder = host::stream(ctx, &sid)
            .and_then(host::streamer_of)
            .filter(|d| d.eq_ignore_ascii_case(&call.device));
        let Some(holder) = holder else {
            continue;
        };
        let record = match state::load(ctx, &sid) {
            Ok(Some(record)) => record,
            Ok(None) => continue,
            Err(e) => {
                failed.push(e.with(SANDBOX, sid.as_str()));
                continue;
            }
        };
        let Some(container) = &record.container else {
            continue;
        };
        if let Err(e) = cancel_stream(ctx, &sid, container, Some(&holder)) {
            failed.push(e.with(SANDBOX, sid.as_str()));
        }
        if record.origin == podstage_proto::api::Origin::Device && record.kind != Kind::Login {
            let stop = StopRequest {
                sandbox: sid.clone(),
                since: Some(record.started),
            };
            if let Err(e) = super::stop(ctx, Caller::Local, stop) {
                failed.push(e.with(SANDBOX, sid.as_str()));
            }
        }
    }
    let Some(first) = failed.first() else {
        return Ok(());
    };
    let detail = failed
        .iter()
        .map(|e| {
            let sid = e.extra.get(SANDBOX).and_then(|v| v.as_str()).unwrap_or("?");
            format!("{sid}: {}", e.detail)
        })
        .collect::<Vec<_>>()
        .join("; ");
    let mut all = Error::new(first.code, detail);
    all.extra = first.extra.clone();
    Err(all)
}

/// Ends the stream session on `sid`'s streamer (`cancel` on the proven
/// link of `container`), with `device` only that device's; the session
/// itself runs on.
pub fn cancel_stream(ctx: &Ctx, sid: &Sid, container: &str, device: Option<&str>) -> Result<()> {
    proven(ctx, sid, container, CANCEL_WAIT)?.0.cancel(device)
}

/// The client that streams `sid`, or streams beside that one, while it may
/// no longer open the sandbox (revoked, or narrowed to others), as
/// `stream.json` names it: a Moonlight device's `cert_sha256` or a podstage
/// client's device id. The one that plays comes first: its end ends the one
/// beside it too. None when nobody streams it or each client may open it;
/// an error when the register or the rights do not read (the caller judges
/// again).
pub fn revoked_stream(ctx: &Ctx, sid: &Sid) -> Result<Option<String>> {
    let Some(stream) = host::stream(ctx, sid) else {
        return Ok(None);
    };
    let beside = stream.beside.clone().map(|guest| guest.device);
    for client in host::holder_of(stream).into_iter().chain(beside) {
        let allowed = match registered(ctx, &client)? {
            Some(device) => rights::may_open(ctx, &Caller::Device(device.id), sid)?,
            None => false,
        };
        if !allowed {
            return Ok(Some(client));
        }
    }
    Ok(None)
}

/// Ends the stream session of `device` on `sid`, or its stream beside
/// another device's, when it still streams there and still may not open the
/// sandbox: `cancel` naming it on the proven streamer, the stream state and
/// the rights read once more right after the proof (the wait for the link is
/// time for a re-pairing or a new holder). The session stays: a device's
/// session stops through the idle watch once its stream ended, a surface's
/// runs on. True when it cancelled.
pub fn end_revoked(ctx: &Ctx, sid: &Sid, device: &str) -> Result<bool> {
    let still = |ctx: &Ctx| -> Result<Option<String>> {
        let now = revoked_stream(ctx, sid)?;
        Ok(now.filter(|d| d.eq_ignore_ascii_case(device)))
    };
    if still(ctx)?.is_none() {
        return Ok(false);
    }
    let record = started(ctx, sid)?;
    let container = record.container.as_deref().unwrap_or_default();
    let (mut link, _) = proven(ctx, sid, container, CANCEL_WAIT)?;
    let Some(holder) = still(ctx)? else {
        return Ok(false);
    };
    link.cancel(Some(&holder))?;
    log::info!("{sid}: the stream of a device that may no longer open it ended");
    Ok(true)
}

/// The register's entry of a stream's holder: by certificate for a
/// Moonlight device, by id for a podstage client. None for a holder the
/// register does not know.
pub(super) fn registered(ctx: &Ctx, holder: &str) -> Result<Option<Device>> {
    if host::is_cert(holder) {
        return devices::by_cert(ctx, holder);
    }
    match DeviceId::parse(holder) {
        Ok(id) => devices::find(ctx, &id),
        Err(_) => Ok(None),
    }
}

/// The sandbox of `app_id`: `Code::NotFound` (no sandbox extra) when no
/// sandbox, or two, carry it.
fn sandbox_of(cfg: &Config, app_id: i32) -> Result<Sid> {
    apps::sid_of(cfg.sandboxes.iter().map(|s| &s.name), app_id).ok_or_else(|| {
        Error::new(
            Code::NotFound,
            format!("no sandbox has the app id {app_id}"),
        )
    })
}

/// The state of `sid`'s session with its container; `Code::NotFound`
/// while none runs.
pub(super) fn started(ctx: &Ctx, sid: &Sid) -> Result<Record> {
    match state::load_session(ctx, sid)? {
        Some(record) if record.container.is_some() => Ok(record),
        _ => {
            Err(Error::new(Code::NotFound, format!("{sid} does not run"))
                .with(SANDBOX, sid.as_str()))
        }
    }
}

/// The mode of a session whose sandbox asks for its size and got none:
/// the config's default, `deck`.
const FALLBACK_MODE: Mode = Mode {
    width: 1280,
    height: 800,
    fps: 60,
    fps_millihz: None,
};

/// The mode of a session's state, [`FALLBACK_MODE`] for one that asked.
pub(super) fn record_mode(record: &Record) -> Mode {
    crate::sandbox::dimensions(&record.resolution).map_or(FALLBACK_MODE, |(width, height, fps)| {
        Mode {
            width,
            height,
            fps,
            fps_millihz: None,
        }
    })
}

/// A link to the streamer of `sid`'s session, its `hello` naming `sid`
/// and the listener proven to be the streamer of `container`; the hello
/// with it. Only `hello` reaches a listener that fails the proof.
pub(super) fn proven(
    ctx: &Ctx,
    sid: &Sid,
    container: &str,
    wait: Duration,
) -> Result<(Link, Hello)> {
    let mut link = Link::connect(&ctx.paths.share_dir(sid), CONNECT_WAIT)?;
    link.set_timeout(wait);
    let hello = link.hello()?;
    if hello.session != *sid {
        return Err(Error::new(
            Code::Forbidden,
            format!("the streamer of {sid} names the session {}", hello.session),
        )
        .with(SANDBOX, sid.as_str()));
    }
    link.prove(ctx, container)?;
    Ok((link, hello))
}

/// `prepare` on `sid`'s streamer within `deadline` ([`prepare_on`]). A
/// streamer that fails its proof ([`proven`]) fails the start: the device
/// passed its rights check, so the rights sentence would send its user to
/// the wrong fix. The detail goes on for the service log.
fn prepare(
    ctx: &Ctx,
    sid: &Sid,
    record: &Record,
    caller: &Caller,
    mut req: PrepareRequest,
    deadline: Instant,
) -> Result<PrepareAnswer> {
    let tag = |e: Error| e.with(SANDBOX, sid.as_str());
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(still_starting(sid));
    }
    let container = record.container.as_deref().unwrap_or_default();
    let (mut link, hello) = proven(ctx, sid, container, left).map_err(|e| tag(unproven(e)))?;
    req.mode = taken(req.mode, &hello);
    req.hdr &= match req.app {
        // A session from before the setting came on has an SDR picture.
        Some(_) => hello.capabilities.hdr,
        None => keeps_range(&hello),
    };
    prepare_on(ctx, sid, container, &mut link, caller, req)
}

/// `mode` as the streamer of `hello` takes it: one from before the exact rate,
/// in a session that runs since before an update, refuses the key.
pub(super) fn taken(mode: Mode, hello: &Hello) -> Mode {
    Mode {
        fps_millihz: mode.fps_millihz.filter(|_| hello.capabilities.fps_millihz),
        ..mode
    }
}

/// Whether the streamer of `hello` can stream HDR and refuses the other
/// range than its session's before it changes anything (`other_range`). One
/// from before that, which offers no `sealed` stream either, fails the
/// resume (`launch_failed`), and the cancel that follows ends the game.
pub(super) fn keeps_range(hello: &Hello) -> bool {
    hello.capabilities.hdr && hello.capabilities.sealed
}

/// A refused proof as a failed start, `Code::Internal` with its detail:
/// a Moonlight device has no other sentence for it.
fn unproven(e: Error) -> Error {
    match e.code {
        Code::Forbidden => Error {
            code: Code::Internal,
            ..e
        },
        _ => e,
    }
}

/// `prepare` on the proven `link` of `sid`'s streamer (container
/// `container`), then the rights of `caller` once more: a device revoked
/// or narrowed meanwhile gets no port, and its stream session is
/// cancelled. `Code::Busy` naming the holder while another device holds
/// the stream ([`in_use`]). A prepare without an answer or answered
/// `launch_failed` is cancelled for its own device before its error
/// returns; any other refusal is returned as it is.
pub(super) fn prepare_on(
    ctx: &Ctx,
    sid: &Sid,
    container: &str,
    link: &mut Link,
    caller: &Caller,
    req: PrepareRequest,
) -> Result<PrepareAnswer> {
    let device = req.device.clone();
    prepare_with(ctx, sid, container, link, caller, device, |l| {
        l.prepare(req)
    })
}

/// [`prepare_on`] for any request of `device` that `ask` sends on the
/// link: `prepare`, or `browser.prepare`, whose ticket holds the session
/// as a launch does.
pub(super) fn prepare_with<T>(
    ctx: &Ctx,
    sid: &Sid,
    container: &str,
    link: &mut Link,
    caller: &Caller,
    device: Option<String>,
    ask: impl FnOnce(&mut Link) -> Result<T>,
) -> Result<T> {
    let tag = |e: Error| e.with(SANDBOX, sid.as_str());
    let answer = match ask(link) {
        Ok(answer) => answer,
        Err(e) if e.code == Code::Busy => return Err(in_use(ctx, sid, e)),
        // No answer, or launch_failed: a launch of this device may still
        // run with keys nobody holds, holding the session for the hold
        // with the RTSP gate armed. Cancelled naming the device, so the
        // streamer never ends another device's stream for it, on a link of
        // its own (this one may be closed or still wait on the answer).
        // Never after a refusal the streamer gives before its admission
        // (bad_request, in_use): nothing of this device runs then.
        Err(e) if matches!(e.code, Code::NoAnswer | Code::SessionDied) => {
            let cancelled = proven(ctx, sid, container, CANCEL_WAIT)
                .and_then(|(mut own, _)| own.cancel(device.as_deref()));
            if let Err(c) = cancelled {
                log::warn!("{sid}: the failed prepare was not cancelled: {c}");
            }
            return Err(tag(e));
        }
        Err(e) => return Err(tag(e)),
    };
    // Fails closed: a register or rights read that fails cancels as a
    // refusal does, the port goes out only for rights read and confirmed.
    let still = match caller {
        Caller::Local => Ok(true),
        Caller::Device(id) => match devices::find(ctx, id) {
            Ok(Some(_)) => rights::may_open(ctx, caller, sid),
            Ok(None) => Ok(false),
            Err(e) => Err(e),
        },
    };
    if let Ok(true) = still {
        return Ok(answer);
    }
    if let Err(e) = link.cancel(device.as_deref()) {
        log::warn!(
            "the stream of {sid} for a device without confirmed rights was not cancelled: {e}"
        );
    }
    Err(match still {
        Err(e) => tag(e),
        Ok(_) => Error::new(
            Code::Forbidden,
            format!("this device may no longer open {sid}"),
        )
        .with(SANDBOX, sid.as_str()),
    })
}

/// The end of the detail of a `busy` browser ticket for a stream Moonlight
/// or the podstage client started or has resumed since a browser started it:
/// a browser joins neither. The web page tells the refusal by it
/// (play_actions.mjs), and a test holds the two equal.
pub const BROWSER_JOIN_REFUSED: &str = "a browser joins only a stream a browser started";

/// The streamer's `in_use`, with the name of the device that holds the
/// stream as the register knows it, in the detail too: the API answers
/// `busy` with its detail only. A page refused for how the stream started
/// names that instead of a holder: no `in_use_by`, the holder may be gone.
fn in_use(ctx: &Ctx, sid: &Sid, e: Error) -> Error {
    if e.detail.ends_with(PAGE_JOIN_REFUSED) {
        let detail =
            format!("{sid} streams to Moonlight or the podstage client; {BROWSER_JOIN_REFUSED}");
        return Error::new(e.code, detail).with(SANDBOX, sid.as_str());
    }
    let holder = host::stream(ctx, sid)
        .and_then(host::holder_of)
        .and_then(|h| registered(ctx, &h).ok().flatten())
        .map(|d| d.name);
    let detail = match &holder {
        Some(name) => format!("{sid} is in use by {name}"),
        None => format!("{sid} is in use by another device"),
    };
    held_by(Error::new(e.code, detail), sid, holder)
}

/// `Code::Busy` for a sandbox another device holds, `holder` its name
/// where known: [`failure`] answers it with `in_use`.
pub fn held(sid: &Sid, holder: Option<String>) -> Error {
    let e = Error::new(Code::Busy, format!("another device holds {sid}"));
    held_by(e, sid, holder)
}

fn held_by(e: Error, sid: &Sid, holder: Option<String>) -> Error {
    e.with(SANDBOX, sid.as_str())
        .with(HOLDER, holder.unwrap_or_default())
}

/// A device start's progress: each line to the log, tagged with the
/// sandbox (nobody watches the start of a launch).
struct Logged<'a>(&'a Sid);

impl Progress for Logged<'_> {
    fn step(&self, line: &str) {
        log::info!("{}: {line}", self.0);
    }
}
