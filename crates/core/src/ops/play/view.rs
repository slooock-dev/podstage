//! One session as `State` lists it.

use podstage_proto::Sid;
use podstage_proto::api::{
    PreviewState, SessionEntry, SessionGuest, SessionKind, SessionStatus, SessionStream, StreamMode,
};
use podstage_proto::host::{Open, StreamPhase};

use super::device::registered;
use super::surface_out;
use crate::config::Config;
use crate::ops::host;
use crate::podman::calls::{Inspect, OLD_CONTAINER};
use crate::run::Ctx;
use crate::session::state;
use crate::session::{Kind, SessionInfo};

/// One session of this instance as `State` lists it.
pub(super) fn entry(ctx: &Ctx, cfg: &Config, s: &SessionInfo) -> SessionEntry {
    let record = state::load(ctx, &s.sid).ok().flatten();
    let status = match (s.running, s.reserved) {
        (Inspect::Running, _) => SessionStatus::Running,
        (Inspect::NoAnswer, _) => SessionStatus::NoAnswer,
        (_, _) => SessionStatus::Reserved,
    };
    let runtime = s.sid == Sid::RUNTIME;
    let entry = cfg.sandboxes.iter().find(|e| e.name == s.sid);
    SessionEntry {
        sandbox: Some(s.sid.clone()),
        container: s
            .container
            .clone()
            .unwrap_or_else(|| ctx.paths.container_name(&s.sid)),
        foreign: false,
        status,
        kind: s.kind.map(|k| match (k, runtime) {
            (_, true) => SessionKind::Runtime,
            (Kind::Play | Kind::Login | Kind::Orders, false) => SessionKind::Library,
        }),
        login: !runtime && s.kind == Some(Kind::Login),
        origin: s.origin,
        since: s.started,
        surface: s.surface.map(surface_out),
        steam: entry.map(|e| e.steam),
        resolution: record
            .as_ref()
            .map(|r| r.resolution.clone())
            .filter(|r| !r.is_empty()),
        game: None,
        perf: None,
        preview: PreviewState::Off,
        desktop_steam: false,
        desktop_games: Vec::new(),
        refused: Vec::new(),
        saves_elsewhere: Vec::new(),
        stream: None,
        quality: None,
        first_frame: None,
        launch: None,
        mouse_keyboard: record.as_ref().map(|r| r.mouse_keyboard),
        lan: record.and_then(|r| r.lan),
    }
}

/// The container of 0.10: its sandbox is not known, it is never stopped
/// from here.
pub(super) fn foreign_entry() -> SessionEntry {
    SessionEntry {
        sandbox: None,
        container: OLD_CONTAINER.to_owned(),
        foreign: true,
        status: SessionStatus::Running,
        kind: None,
        login: false,
        origin: None,
        since: None,
        surface: None,
        steam: None,
        resolution: None,
        game: None,
        perf: None,
        preview: PreviewState::Off,
        desktop_steam: false,
        desktop_games: Vec::new(),
        refused: Vec::new(),
        saves_elsewhere: Vec::new(),
        stream: None,
        quality: None,
        first_frame: None,
        launch: None,
        mouse_keyboard: None,
        lan: None,
    }
}

/// The device beside the one that plays the session of `sid` started at
/// `started`.
pub fn guest(ctx: &Ctx, sid: &Sid, started: Option<u64>) -> Option<SessionGuest> {
    session_stream(ctx, sid, started)?.beside
}

/// The stream of the session of `sid` started at `started`. The holder and
/// the device beside it are named by the register, never by the id or
/// certificate hash in `stream.json`; one it does not know has no name. A
/// file from before this start is another session's. `can_join` says that
/// its player can be asked now; whom that concerns is the reader's
/// ([`super::reader::state`]).
pub(super) fn session_stream(ctx: &Ctx, sid: &Sid, started: Option<u64>) -> Option<SessionStream> {
    let file = host::stream(ctx, sid)?;
    if started.is_some_and(|s| file.since < s) {
        return None;
    }
    let name = |client: &str| {
        registered(ctx, client)
            .map_err(|e| log::warn!("{sid}: a device of the stream cannot be named: {e}"))
            .ok()?
            .map(|d| d.name)
    };
    let device = host::holder_of(file.clone()).and_then(|holder| name(&holder));
    let beside = file.beside.map(|guest| SessionGuest {
        device: name(&guest.device),
        sends: bounded(guest.sends),
    });
    let can_join = file.lets_in
        && file.state == StreamPhase::Streaming
        && device.is_some()
        && beside.is_none();
    Some(SessionStream {
        state: bounded(file.state),
        device,
        since: file.since,
        mode: file.mode.map(|m| StreamMode {
            width: m.width,
            height: m.height,
            fps: m.fps,
        }),
        codec: file.codec.map(bounded),
        beside,
        can_join,
        hdr: file.hdr,
    })
}

/// The most characters of an unknown value of `stream.json` a reader gets.
const UNKNOWN_CHARS: usize = 64;

/// A game can write `stream.json`: of a value this build does not know,
/// no control character and no more than [`UNKNOWN_CHARS`] reach a reader.
fn bounded<T>(value: Open<T>) -> Open<T> {
    match value {
        Open::Unknown(text) => Open::Unknown(
            text.chars()
                .filter(|c| !c.is_control())
                .take(UNKNOWN_CHARS)
                .collect(),
        ),
        known => known,
    }
}
