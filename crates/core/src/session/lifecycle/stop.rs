//! The stop of a session: the final save reconcile, the streamer told to
//! stop, `podman stop`, the state removed once podman said the container
//! stopped or is absent. One under its session lock, every session of this
//! instance, and the stop of a checked login session before its regular
//! session starts.

use podstage_proto::api::SaveScope;
use podstage_proto::{Code, GameId, Sid};

use crate::config;
use crate::error::{Error, Result};
use crate::games::model::{self, Game, Roots};
use crate::locks;
use crate::podman::calls::{self, Stopped};
use crate::run::Ctx;
use crate::saves;

use super::STOP_GRACE_S;
use super::link;
use crate::session::Kind;
use crate::session::state::{self, Record};

/// What a stop did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StopReport {
    /// A session of that start was there.
    pub stopped: bool,
    /// Why the final save reconcile failed, for some games or all, when
    /// it did: the stop went on, those games are recorded as pending
    /// (`saves::pending`).
    pub saves_failed: Option<String>,
}

/// [`stop_with`] with [`STOP_GRACE_S`].
pub fn stop(ctx: &Ctx, sid: &Sid, started: Option<u64>) -> Result<bool> {
    stop_with(ctx, sid, started, STOP_GRACE_S)
}

/// [`stop_report`] with [`STOP_GRACE_S`]; true when a session of that start
/// was there.
pub fn stop_with(ctx: &Ctx, sid: &Sid, started: Option<u64>, grace: u32) -> Result<bool> {
    stop_report(ctx, sid, started, grace).map(|r| r.stopped)
}

/// Stops the session of `sid` under its session lock (R-RUN-10, F-SES-04).
/// `started` names the start the caller saw: when the state names another
/// one (or none), nothing is touched and the answer is false, so a stop
/// meant for a session that was replaced never ends the new one. Then the
/// final save reconcile through `podman exec` in the container (R-SAV-30;
/// a failure is recorded as pending saves, the stop goes on: the watcher
/// dies with the container, the reconcile cannot run after it), `podman stop -t
/// <grace>`, and the state removed once podman said the container stopped
/// or is absent. podman silent on the stop is `Code::NoAnswer`, a refusal
/// or a missing podman its error ([`calls::stop_failure`]), each with the
/// state kept: the container may run, and the monitor and the next stop
/// read it from that state. The container is the one the state names, else this
/// instance's own live row; podman silent while no state names one is
/// `Code::NoAnswer`, nothing touched. Between the reconcile and `podman
/// stop` the streamer, proven to be the container's, is told to `stop`;
/// the container ends with it, so a container podman no longer knows
/// afterwards was there. The report says whether a session of that start
/// was there and why the final save reconcile failed, if it did; only a
/// caller that removes what the session wrote (the uninstall) acts on the
/// latter. A failure whose pending-saves record cannot be written ends the
/// stop before the streamer is told: the session runs on with its state,
/// so `require_stopped` refuses every delete of its HOME, and the next
/// stop runs the reconcile again. Stopped with the state kept, the HOME
/// would be deletable (the delete reads podman's live list, the reap drops
/// the state of a dead container) and its unsynced saves lost silently.
/// A live session whose state does not read records every syncing game
/// its sandbox shows pending ([`unknown_games`]); a session whose
/// container is gone records what it left ([`ended_unstopped`]).
pub fn stop_report(ctx: &Ctx, sid: &Sid, started: Option<u64>, grace: u32) -> Result<StopReport> {
    let wanted = |record: Option<&Record>| match started {
        Some(want) if record.map(|r| r.started) != Some(want) => {
            log::info!("{sid}: no session of the start at {want} runs; nothing stopped");
            false
        }
        _ => true,
    };
    let stopped = stop_if(ctx, sid, grace, wanted)?;
    Ok(stopped.map(|(report, _)| report).unwrap_or_default())
}

/// Stops the login session of `sid` that started at `started` (F-SES-03,
/// T-SES-07), as [`stop_report`] with [`STOP_GRACE_S`]: under the session
/// lock, only while the state names a login of that start; a play session
/// or another start is not touched (None). Its state as it was, for what
/// the regular session takes over from it.
pub fn stop_login(ctx: &Ctx, sid: &Sid, started: u64) -> Result<Option<Record>> {
    let wanted = |record: Option<&Record>| {
        let login = record.is_some_and(|r| r.kind == Kind::Login && r.started == started);
        if !login {
            log::info!("{sid}: no login session of the start at {started} runs; nothing stopped");
        }
        login
    };
    Ok(stop_if(ctx, sid, STOP_GRACE_S, wanted)?.and_then(|(_, record)| record))
}

/// Stops the session of `sid` that started at `started`, whose game is over,
/// as [`stop`]: only while its state still says that it ends with its game.
/// Another game may have gone into it since the end was seen
/// (`ops::play::into`), and runs on.
pub fn stop_with_game(ctx: &Ctx, sid: &Sid, started: u64) -> Result<bool> {
    let wanted = |record: Option<&Record>| {
        let ends = record.is_some_and(|r| r.ends_with_app && r.started == started);
        if !ends {
            log::info!("{sid}: the session started at {started} ends with no game; it runs on");
        }
        ends
    };
    let stopped = stop_if(ctx, sid, STOP_GRACE_S, wanted)?;
    Ok(stopped.is_some_and(|(report, _)| report.stopped))
}

/// The stop of [`stop_report`] and its siblings: under the session lock,
/// `wanted` judges the state first (false: nothing touched, None). Then
/// the report and the state the session had.
fn stop_if(
    ctx: &Ctx,
    sid: &Sid,
    grace: u32,
    wanted: impl FnOnce(Option<&Record>) -> bool,
) -> Result<Option<(StopReport, Option<Record>)>> {
    let _guard = locks::sandbox(ctx, sid, locks::SESSION_WAIT)?;
    let loaded = state::load(ctx, sid);
    let unread = loaded.is_err();
    let record = loaded.unwrap_or_else(|e| {
        log::warn!("{sid}: {e}");
        None
    });
    if !wanted(record.as_ref()) {
        return Ok(None);
    }
    let Some(container) = state::own_container(ctx, sid, record.as_ref())? else {
        let stopped = record.is_some();
        let saves_failed = match stopped || unread {
            true => ended_unstopped(ctx, sid, record.as_ref().map(|r| r.kept.as_slice()))?,
            false => None,
        };
        state::clear(ctx, sid, None)?;
        let report = StopReport {
            stopped,
            saves_failed,
        };
        return Ok(Some((report, record)));
    };
    let saves_failed = match &record {
        Some(record) => final_reconcile(ctx, sid, &container, record)?,
        None => unknown_games(ctx, sid)?,
    };
    let said_stop = link::farewell(ctx, sid, &container);
    let ran = match calls::stop(ctx, &container, grace) {
        Stopped::Done => true,
        Stopped::Absent => said_stop,
        Stopped::NoAnswer => {
            return Err(Error::new(
                Code::NoAnswer,
                format!("podman did not answer the stop of {container}; the session may still run"),
            )
            .with("sandbox", sid.as_str()));
        }
        Stopped::Failed(other) => {
            let e = calls::stop_failure(&container, grace, other);
            return Err(e.with("sandbox", sid.as_str()));
        }
    };
    state::clear(ctx, sid, None)?;
    let report = StopReport {
        stopped: ran,
        saves_failed,
    };
    Ok(Some((report, record)))
}

/// The final save reconcile of the games `record` kept, in `container`;
/// why it failed for some games or did not run, when it did. Exactly the
/// games whose saves did not reach the host are recorded for the sandbox
/// (`saves::pending::mark`) before the stop clears the state: without the
/// record a later delete of its HOME takes the unsynced saves with it,
/// silently. Only the games the pass reported synced (and those that do
/// not sync) leave that record. A record that cannot be written is the
/// error ([`pending`]).
fn final_reconcile(
    ctx: &Ctx,
    sid: &Sid,
    container: &str,
    record: &Record,
) -> Result<Option<String>> {
    if record.kept.is_empty() {
        return Ok(None);
    }
    let games = config::load(ctx).and_then(|cfg| model::all(&cfg, &Roots::resolve(&ctx.paths)));
    let games = match games {
        Ok(games) => games,
        Err(e) => {
            log::warn!("{sid}: no final save reconcile, the games do not read: {e}");
            let why = format!("the games do not read: {}", e.detail);
            return pending(ctx, sid, &record.kept, why).map(Some);
        }
    };
    let kept: Vec<&Game> = games
        .iter()
        .filter(|g| record.kept.iter().any(|k| k == g.id.as_str()))
        .collect();
    let held: Vec<(GameId, Sid)> = kept
        .iter()
        .filter_map(|g| held_elsewhere(ctx, sid, g).map(|other| (g.id.clone(), other)))
        .collect();
    let done = match saves::host::at_stop(ctx, sid, container, &kept, &held) {
        Ok(done) => done,
        Err(e) => {
            log::warn!("{sid}: the final save reconcile failed, the stop goes on: {e}");
            let syncing: Vec<String> = kept
                .iter()
                .filter(|g| saves::plan::syncs(g))
                .map(|g| g.id.to_string())
                .collect();
            return pending(ctx, sid, &syncing, e.detail).map(Some);
        }
    };
    for line in &done.lines {
        log::info!("{sid}: {line}");
    }
    for (game, other) in &done.held {
        log::info!("{sid}: {game} runs in {other}; its saves are synced by that session");
    }
    let failed = match done.failed.is_empty() {
        true => None,
        false => {
            let ids: Vec<String> = done.failed.iter().map(|(g, _)| g.to_string()).collect();
            let why: Vec<String> = done
                .failed
                .iter()
                .map(|(g, why)| format!("{g}: {why}"))
                .collect();
            let why = why.join("; ");
            log::warn!("{sid}: saves did not reach the host at the stop, the stop goes on: {why}");
            Some(pending(ctx, sid, &ids, why)?)
        }
    };
    // A game that exists and does not sync has nothing pending.
    let settled = |id: &str| {
        done.synced.iter().any(|g| g.as_str() == id)
            || games
                .iter()
                .any(|g| g.id.as_str() == id && !saves::plan::syncs(g))
    };
    if let Err(e) = saves::pending::settle(ctx, sid, settled) {
        log::warn!("{sid}: the record of pending saves stays: {e}");
    }
    Ok(failed)
}

/// A live session of `sid` whose state does not read: which games it kept
/// is not known, so no final reconcile runs, and every game `sid` shows
/// that syncs is recorded pending (a record that cannot be written ends
/// the stop, [`pending`]). Without the record the unsynced saves of a
/// shared vault go with the HOME, silently: the delete looks only at the
/// sandbox vaults. Games that do not read: why, nothing recorded.
fn unknown_games(ctx: &Ctx, sid: &Sid) -> Result<Option<String>> {
    let why = "no state names the session's games; no final save reconcile ran";
    let games =
        config::load(ctx).and_then(|cfg| model::shown(&cfg, &Roots::resolve(&ctx.paths), sid));
    let games = match games {
        Ok(games) => games,
        Err(e) => {
            log::warn!("{sid}: {why}, and the games do not read: {e}");
            return Ok(Some(format!("{why}; the games do not read: {}", e.detail)));
        }
    };
    let ids: Vec<String> = games
        .iter()
        .filter(|g| saves::plan::syncs(g))
        .map(|g| g.id.to_string())
        .collect();
    log::warn!("{sid}: {why}");
    if ids.is_empty() {
        return Ok(None);
    }
    pending(ctx, sid, &ids, why.to_owned()).map(Some)
}

/// The sandbox other than `sid` whose live session holds `game`, for a
/// game whose vault is shared: the holder record of its prefix or save
/// lock names it (`saves::host::holder`) and a session state of it
/// exists. Its marker and its post are that session's. None for a vault
/// of `sid`'s own, a free lock, a holder that is `sid` or not known.
fn held_elsewhere(ctx: &Ctx, sid: &Sid, game: &Game) -> Option<Sid> {
    if saves::plan::scope(game) != SaveScope::Shared {
        return None;
    }
    saves::host::holder(ctx, game)
        .filter(|other| other != sid && matches!(state::load(ctx, other), Ok(Some(_))))
}

/// Records the saves a session of `sid` left that ended without its stop
/// (its container died or is gone; its state goes next): every game of
/// `kept` (the state's; every game `sid` shows when the state does not
/// read) that syncs and whose vault keeps a running marker or does not
/// read. That game was running or its post failed, and no final reconcile
/// can run for it any more. A shared vault another live session holds is
/// left out ([`held_elsewhere`]). Why saves are pending, also when the
/// games do not read (nothing recorded then); None when none are. A
/// record that cannot be written is the error and the caller keeps the
/// state, so the next reap or stop tries again: dropped with the state,
/// a shared vault's unsynced saves would lose their guard, silently.
pub(super) fn ended_unstopped(
    ctx: &Ctx,
    sid: &Sid,
    kept: Option<&[String]>,
) -> Result<Option<String>> {
    let roots = Roots::resolve(&ctx.paths);
    let games = config::load(ctx).and_then(|cfg| match kept {
        Some(_) => model::all(&cfg, &roots),
        None => model::shown(&cfg, &roots, sid),
    });
    let games = match games {
        Ok(games) => games,
        Err(e) => {
            let why = format!(
                "the session ended without its stop and its games do not read: {}",
                e.detail
            );
            log::warn!("{sid}: {why}");
            return Ok(Some(why));
        }
    };
    let games: Vec<&Game> = games
        .iter()
        .filter(|g| kept.is_none_or(|k| k.iter().any(|id| id == g.id.as_str())))
        .filter(|g| held_elsewhere(ctx, sid, g).is_none())
        .collect();
    let left = saves::host::unposted(ctx, sid, &games);
    if left.is_empty() {
        return Ok(None);
    }
    let ids: Vec<String> = left.iter().map(|(g, _)| g.to_string()).collect();
    let why: Vec<String> = left.iter().map(|(g, why)| format!("{g}: {why}")).collect();
    let why = format!("the session ended without its stop ({})", why.join("; "));
    log::warn!("{sid}: {why}");
    let kept = "the session's state stays and its next reap or stop tries again: make that \
                folder writable";
    record(ctx, sid, &ids, why, kept).map(Some)
}

/// Records `games` of `sid` as pending with `why` and returns `why`. A
/// record that cannot be written is an error, the stop keeps the session
/// ([`stop_report`]). A record in the way that does not read is not: it
/// refuses every delete of the HOME itself and nothing settles it, so the
/// stop goes on and `why` names it.
fn pending(ctx: &Ctx, sid: &Sid, games: &[String], why: String) -> Result<String> {
    let kept = "the session keeps running, so nothing deletes its HOME: make that folder \
                writable and stop it again";
    record(ctx, sid, games, why, kept)
}

/// [`pending`] with `kept` saying what stays when the record cannot be
/// written.
fn record(ctx: &Ctx, sid: &Sid, games: &[String], why: String, kept: &str) -> Result<String> {
    let Err(e) = saves::pending::mark(ctx, sid, games, &why) else {
        return Ok(why);
    };
    let path = ctx.paths.saves_pending(sid);
    if saves::pending::read(ctx, sid).is_err() {
        log::error!(
            "{sid}: pending saves are not recorded ({e}); {} does not read and refuses \
             every delete of its HOME",
            path.display()
        );
        return Ok(format!(
            "{why}; {} does not read and was not replaced",
            path.display()
        ));
    }
    log::error!("{sid}: pending saves are not recorded ({kept}): {e}");
    Err(Error::new(
        Code::Internal,
        format!(
            "saves of {} in sandbox {sid} did not reach the host ({why}) and {} cannot be \
             written ({}); {kept}",
            games.join(", "),
            path.display(),
            e.detail
        ),
    )
    .with("sandbox", sid.as_str()))
}

/// Stops every session of this instance, each under its own lock: every
/// state and every live container podman lists. Tries all; the first
/// error after that. The sessions stopped.
pub fn stop_all(ctx: &Ctx) -> Result<Vec<Sid>> {
    let mut first = None;
    let mut sids = state::sids(ctx).unwrap_or_else(|e| {
        first = Some(e);
        Vec::new()
    });
    match calls::running(ctx) {
        Ok(now) => sids.extend(now.sids()),
        Err(e) => {
            first.get_or_insert(e);
        }
    }
    sids.sort();
    sids.dedup();
    let mut stopped = Vec::new();
    for sid in sids {
        match stop(ctx, &sid, None) {
            Ok(true) => stopped.push(sid),
            Ok(false) => {}
            Err(e) => {
                first.get_or_insert(e);
            }
        }
    }
    match first {
        Some(e) => Err(e),
        None => Ok(stopped),
    }
}
