//! The host login: a sandbox's Steam opened on the host desktop, to log in
//! or change its settings (F-SBX-09, R-SBX-11). [`prepare`] does
//! everything before that Steam starts and hands out its argv, env and a
//! lease; the caller (the app) starts it; [`finish`] follows its exit.
//!
//! Between the two only the lease ([`lease`]) keeps a start, a
//! provisioning and another login away from the HOME: the Steam runs
//! unlocked, as long as the user keeps it open. A lease ends when its
//! Steam exited and [`finish`] came, or when its Steam was not seen
//! within [`lease::WAIT`].

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::api::{
    HostLoginDone, HostLoginFinish, HostLoginLaunch, HostLoginPrepare, StartAnswer,
};
use podstage_proto::{Blocker, Code, Sid};

use crate::config::{self, Config, SandboxConfig};
use crate::error::{Error, Result};
use crate::fsx;
use crate::games::model::{self, Roots};
use crate::lease::{self, Ended, State};
use crate::locks;
use crate::run::{Caller, Cmd, Ctx, Progress};
use crate::steam::{Fact, login, procs};

use super::{find, login_state, provision, require_no_unfinished_move, require_stopped};

/// What `steam -shutdown` may take to return; the shutdown itself runs on
/// after it and is polled.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the desktop Steam is given to exit, polled once a second.
const SHUTDOWN_POLLS: u32 = 20;

/// The folders of the desktop launcher that `steam` resolves before
/// `$XDG_DATA_HOME/Steam`.
const LAUNCHER_LINKS: [&str; 2] = [".steam/steam", ".steam/root"];

/// The blockers [`prepare`] would raise for sandbox `sid`, nothing
/// touched. Refuses as [`prepare`] does while a rename or root move of it
/// was cut short or a session may use the HOME (`require_stopped`): no
/// question is asked then. A `busy` blocker while another call holds the
/// sandbox's session lock.
pub fn check(
    ctx: &Ctx,
    sid: &Sid,
    caller: &Caller,
    req: &HostLoginPrepare,
) -> Result<Vec<Blocker>> {
    let cfg = config::load(ctx)?;
    let sandbox = find(&cfg, sid)?;
    require_no_unfinished_move(ctx, &cfg, sid)?;
    require_stopped(ctx, sid)?;
    let mut out = gates(ctx, &cfg, sandbox, caller, req)?;
    if !out.iter().any(|b| b.code == Code::SteamOff)
        && !locks::held_here(Some(sid))
        && locks::sandbox_busy(ctx, sid)
    {
        out.push(Blocker::new(
            Code::Busy,
            format!("another operation on sandbox {sid} runs"),
            Vec::new(),
        ));
    }
    Ok(out)
}

/// Everything before the Steam of sandbox `sid` opens on the host, under
/// its session lock: the gates ([`check`]), `always_close_desktop_steam`
/// stored, the HOME created, launcher links leading out of the HOME
/// dropped, the desktop Steam closed per `close_desktop_steam`, the
/// library provisioned once Steam ran there ([`provision::run_steps`]: an
/// overlay upper reached through a link skips its purge with a line, the
/// login's Steam never mounts the overlay), and a lease taken last.
/// Refused with `Code::MoveUnfinished` while a rename or root move of
/// `sid` was cut short ([`require_no_unfinished_move`]): the HOME made here
/// would be a second one beside the HOME the move left elsewhere.
/// `require_stopped` is asked at the start and again after the close (the
/// provisioning asks it once more). A provisioning failure that guards
/// nothing ([`skippable`]) is logged and skipped, the login is what is
/// asked for; every other refusal stops the prepare.
/// `Code::Blocked` for a gate, also for a sandbox Steam the provisioning
/// finds open (`sandbox_steam_open` without answers);
/// `Code::DesktopSteamCloseFailed` when the desktop Steam with the
/// sandbox's account did not close.
pub fn prepare(
    ctx: &Ctx,
    sid: &Sid,
    caller: &Caller,
    req: &HostLoginPrepare,
    progress: &dyn Progress,
) -> Result<HostLoginLaunch> {
    let _lock = locks::sandbox(ctx, sid, locks::SESSION_WAIT)?;
    let cfg = config::load(ctx)?;
    let sandbox = find(&cfg, sid)?;
    require_no_unfinished_move(ctx, &cfg, sid)?;
    require_stopped(ctx, sid)?;
    let blockers = gates(ctx, &cfg, sandbox, caller, req)?;
    if !blockers.is_empty() {
        return Err(blocked(sid, blockers));
    }
    let home = cfg.home_dir(&ctx.paths, sandbox)?;
    // Before the lease: a failure after the take would leave a waiting
    // lease that blocks every start for its wait.
    let env = steam_env(&home)?;
    if req.always_close_desktop_steam && !cfg.host.close_desktop_steam_remote {
        config::update(ctx, |c| {
            c.host.close_desktop_steam_remote = true;
            Ok(())
        })?;
    }
    super::make_home(&ctx.paths, &home, &cfg.home_keys(sandbox))?;
    for link in drop_foreign_links(&home)? {
        progress.step(&format!(
            "dropped {}: it leads out of the sandbox HOME and would open the desktop's Steam",
            link.display()
        ));
    }
    let homes = sandbox_homes(ctx, &cfg);
    if cfg.host.close_desktop_steam {
        let _ = close_desktop_steam(ctx, &homes, progress);
    }
    if taken_over(ctx, &cfg, sid) && same_account(ctx, &homes, &home) {
        if cfg.host.close_desktop_steam {
            return Err(desktop_steam_close_failed());
        }
        return Err(blocked(sid, vec![account_blocker()]));
    }
    // Asked again: the close may have taken 50 s, and a session of another
    // version does not take this lock.
    require_stopped(ctx, sid)?;
    // A lease file that cannot be used is replaced by the take below; it
    // goes first, or it holds the provisioning off as a login under way.
    // Read with an unknown Steam: that records no sighting.
    if lease::read(ctx, sid, Fact::Unknown).is_err() {
        lease::end(ctx, sid, None)?;
    }
    if login::bootstrapped(&home) != Fact::No {
        match provision::run_steps(ctx, sid, progress) {
            Ok(_) => {}
            // Opened since the gates (the close may take 50 s): the gate's
            // refusal, which the route answers as `blocked`; the bare code
            // is no answer of this job.
            Err(e) if e.code == Code::SandboxSteamOpen => {
                return Err(blocked(sid, vec![open_blocker(sid)]));
            }
            Err(e) if skippable(&e) => {
                log::warn!("host login of {sid}: provisioning skipped: {e}");
                progress.step(&format!("provisioning skipped: {}", e.detail));
            }
            Err(e) => return Err(e),
        }
    } else {
        progress.step("first login: Steam sets itself up; games are provisioned at the finish");
    }
    let taken = lease::take(ctx, sid, procs::sandbox_steam_open(ctx, &home))?;
    Ok(HostLoginLaunch {
        argv: vec!["steam".to_owned()],
        env,
        lease: taken.id,
        lease_wait_s: u32::try_from(taken.wait_s).unwrap_or(u32::MAX),
    })
}

/// After the Steam of the lease `req.lease` exited: ends the lease and
/// provisions the library once Steam ran there (errors propagate; an
/// overlay upper reached through a link skips its purge with a line, as in
/// [`prepare`]); `provisioned` says the desktop's games were shared, false
/// before Steam ran in the HOME and when no desktop library could be read.
/// Under the sandbox's session lock, once no session uses the HOME
/// (`require_stopped` here, and again by the provisioning).
/// `Code::SandboxSteamOpen` while that Steam runs or may run (the lease
/// stays); `Code::LeaseEnded` when the lease ran out, was ended, is not
/// the one stored, or the file holds no lease; a lease that cannot be
/// read keeps the code of its error.
pub fn finish(
    ctx: &Ctx,
    sid: &Sid,
    req: &HostLoginFinish,
    progress: &dyn Progress,
) -> Result<HostLoginDone> {
    let _lock = locks::sandbox(ctx, sid, locks::SESSION_WAIT)?;
    let cfg = config::load(ctx)?;
    let sandbox = find(&cfg, sid)?;
    let home = cfg.home_dir(&ctx.paths, sandbox)?;
    require_stopped(ctx, sid)?;
    let open = procs::sandbox_steam_open(ctx, &home);
    held(ctx, sid, open, &req.lease)?;
    if open.possible() {
        return Err(Error::new(
            Code::SandboxSteamOpen,
            format!("the Steam of sandbox {sid} is still open on the host; close it first"),
        ));
    }
    lease::end(ctx, sid, Some(&req.lease))?;
    let provisioned = match login::bootstrapped(&home) {
        Fact::No => false,
        _ => match provision::run_steps(ctx, sid, progress) {
            Ok(report) => report.desktop_read,
            // Steam's folder went between the look and the run: as before
            // Steam ran there.
            Err(e) if e.code == Code::NotSetUp => false,
            Err(e) => return Err(e),
        },
    };
    Ok(HostLoginDone {
        sandbox: sid.clone(),
        login: login_state(&home),
        provisioned,
    })
}

/// [`Code::LeaseEnded`] of [`finish`] without a lock, for a front end to
/// answer before it starts the finish: the lease is not the one stored,
/// ran out or was ended. `Code::NotFound` for an unknown sandbox.
pub fn check_finish(ctx: &Ctx, sid: &Sid, req: &HostLoginFinish) -> Result<()> {
    let cfg = config::load(ctx)?;
    let home = cfg.home_dir(&ctx.paths, find(&cfg, sid)?)?;
    held(ctx, sid, procs::sandbox_steam_open(ctx, &home), &req.lease)
}

/// `Code::LeaseEnded` unless the lease `lease_id` of `sid` can still be
/// finished; `open` is what is known of the sandbox's Steam.
fn held(ctx: &Ctx, sid: &Sid, open: Fact, lease_id: &str) -> Result<()> {
    let ended = |why: &str| {
        Error::new(
            Code::LeaseEnded,
            format!("the host login lease of {sid} {why}; start the login again"),
        )
    };
    // A file that is no lease holds no lease of this login; one that
    // cannot be read (I/O, the lease lock busy) keeps its own code: it may
    // hold it.
    let state = match lease::read(ctx, sid, open) {
        Ok(state) => state,
        Err(e) if e.code == Code::StoreInvalid => return Err(ended("is not the one stored")),
        Err(e) => return Err(e),
    };
    match state {
        State::Waiting { id, .. }
        | State::Ended {
            id,
            why: Ended::Exited,
        } if id == lease_id => Ok(()),
        State::Seen { id } if id == lease_id => Ok(()),
        State::Ended {
            id,
            why: Ended::RanOut,
        } if id == lease_id => Err(ended("ran out before its Steam was seen")),
        State::None => Err(ended("was ended")),
        _ => Err(ended("is not the one stored")),
    }
}

/// Ends the leases that gate nothing any more, for the service at its
/// start: ended ones, files that cannot be used, and those of sandboxes
/// no longer configured. A waiting or seen lease stays: the app that took
/// it may still start or watch its Steam. A sandbox whose session lock is
/// held is skipped. The sandboxes whose lease was removed.
pub fn sweep_leases(ctx: &Ctx) -> Result<Vec<Sid>> {
    let dir = ctx.paths.leases_dir();
    let names = match fsx::Folder::open_beneath(&dir, &[], false).and_then(|f| f.names()) {
        Ok(names) => names,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io("list", &dir, &e)),
    };
    let mut sids: Vec<Sid> = Vec::new();
    for name in names {
        let sid = name
            .to_str()
            .and_then(|n| n.strip_suffix(".json"))
            .and_then(|n| Sid::parse(n).ok());
        sids.extend(sid);
    }
    sids.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    let mut swept = Vec::new();
    for sid in sids {
        let _lock = match locks::sandbox(ctx, &sid, Duration::ZERO) {
            Ok(lock) => lock,
            Err(e) if e.code == Code::Busy => continue,
            Err(e) => return Err(e),
        };
        // Under the lock: a rename of the sandbox cannot come in between.
        let cfg = config::load(ctx)?;
        let home = find(&cfg, &sid).ok().map(|sc| cfg.home_dir(&ctx.paths, sc));
        let removed = match home {
            None => lease::end(ctx, &sid, None)?,
            Some(Err(e)) => {
                log::warn!("lease of {sid} kept, its HOME is not known: {}", e.detail);
                false
            }
            Some(Ok(home)) => {
                let steam = procs::sandbox_steam_open(ctx, &home);
                match lease::read(ctx, &sid, steam) {
                    Ok(State::Ended { id, .. }) => lease::end(ctx, &sid, Some(&id))?,
                    Ok(_) => false,
                    // A lease that does not read would gate every start. It
                    // goes only while the sandbox's Steam is known to be
                    // closed; while that Steam may run it is kept and gates.
                    Err(_) if steam == Fact::No => lease::end(ctx, &sid, None)?,
                    Err(e) => {
                        log::warn!("lease of {sid} kept, it does not read: {}", e.detail);
                        false
                    }
                }
            }
        };
        if removed {
            swept.push(sid);
        }
    }
    Ok(swept)
}

/// The environment a Steam of `home` runs with, added to the caller's
/// own: HOME and every XDG data folder in the HOME (R-SBX-12). Never
/// `XDG_RUNTIME_DIR`: the session bus, audio and the display socket live
/// there. A HOME that is no UTF-8 is `Code::Invalid`.
pub fn steam_env(home: &Path) -> Result<BTreeMap<String, String>> {
    let text = |p: &Path| {
        p.to_str().map(str::to_owned).ok_or_else(|| {
            Error::new(
                Code::Invalid,
                format!(
                    "{} is no UTF-8 path; Steam cannot be pointed at it",
                    p.display()
                ),
            )
        })
    };
    let mut env = BTreeMap::new();
    env.insert("HOME".to_owned(), text(home)?);
    for (key, rel) in [
        ("XDG_DATA_HOME", ".local/share"),
        ("XDG_CONFIG_HOME", ".config"),
        ("XDG_CACHE_HOME", ".cache"),
        ("XDG_STATE_HOME", ".local/state"),
    ] {
        env.insert(key.to_owned(), text(&home.join(rel))?);
    }
    Ok(env)
}

/// Unlinks the launcher links `.steam/steam` and `.steam/root` of `home`
/// that resolve outside it, and `.steam` itself when it is such a link
/// (its links are then another Steam's, left as they are). The launcher
/// takes `.steam/steam` as the install before `$XDG_DATA_HOME/Steam`: a
/// link into the desktop's install opens the desktop's Steam with its
/// login. The container's own link (to `/home/player/...`) resolves
/// outside too and goes; Steam writes it again. The links removed, each by
/// name from its folder opened below the HOME with no link followed: a
/// session writes the HOME, and a removal by path through a planted
/// `.steam` link would remove a file outside.
pub fn drop_foreign_links(home: &Path) -> Result<Vec<PathBuf>> {
    let root = crate::paths::resolve(home);
    let outside = |link: &Path| {
        fs::symlink_metadata(link).is_ok_and(|m| m.file_type().is_symlink())
            && !crate::paths::resolve(link).starts_with(&root)
    };
    let dot_steam = home.join(".steam");
    let candidates: Vec<PathBuf> = if outside(&dot_steam) {
        vec![dot_steam]
    } else {
        LAUNCHER_LINKS.iter().map(|rel| home.join(rel)).collect()
    };
    let mut dropped = Vec::new();
    for link in candidates {
        if !outside(&link) {
            continue;
        }
        let rel = link.strip_prefix(home).unwrap_or(&link);
        let (Some(dir), Some(name)) = (rel.parent(), rel.file_name()) else {
            continue;
        };
        let removed = fsx::beneath::find_dir(home, dir)
            .and_then(|folder| folder.map_or(Ok(false), |f| f.remove(name)));
        match removed {
            Ok(true) => dropped.push(link),
            Ok(false) => {}
            Err(e) => return Err(Error::io("remove", &link, &e)),
        }
    }
    Ok(dropped)
}

/// The host login's gates, in this order (R-SBX-11): `steam_off` alone;
/// `sandbox_steam_open` without answers (a second `steam` hands over to
/// the open one and exits, and the provisioning would run under it), also
/// while a lease lives; `desktop_steam` for a caller away from the host
/// only (at the host the setting is the standing answer);
/// `desktop_steam_account` without answers. No seat rule: this Steam opens
/// on the host's display. A lease file that cannot be used is no blocker:
/// the login replaces it.
fn gates(
    ctx: &Ctx,
    cfg: &Config,
    sandbox: &SandboxConfig,
    caller: &Caller,
    req: &HostLoginPrepare,
) -> Result<Vec<Blocker>> {
    let sid = &sandbox.name;
    if !sandbox.steam {
        return Ok(vec![Blocker::new(
            Code::SteamOff,
            format!("sandbox {sid} runs without Steam"),
            Vec::new(),
        )]);
    }
    let home = cfg.home_dir(&ctx.paths, sandbox)?;
    // A HOME that cannot be spelled for Steam's environment refuses here,
    // before the job: `Code::Invalid`.
    steam_env(&home)?;
    let mut out = Vec::new();
    let open = procs::sandbox_steam_open(ctx, &home);
    let lives = lease::read(ctx, sid, open).is_ok_and(|s| s.lives());
    if open.possible() || lives {
        out.push(open_blocker(sid));
    }
    let homes = sandbox_homes(ctx, cfg);
    let host = &cfg.host;
    if matches!(caller, Caller::Device(_))
        && host.close_desktop_steam
        && !(req.confirm_desktop_steam
            || req.always_close_desktop_steam
            || host.close_desktop_steam_remote)
        && procs::desktop_steam_running(ctx, &homes).possible()
    {
        out.push(Blocker::new(
            Code::DesktopSteam,
            "the desktop Steam runs and is closed when the Steam login opens",
            vec![
                StartAnswer::ConfirmDesktopSteam,
                StartAnswer::AlwaysCloseDesktopSteam,
            ],
        ));
    }
    if !host.close_desktop_steam && taken_over(ctx, cfg, sid) && same_account(ctx, &homes, &home) {
        out.push(account_blocker());
    }
    Ok(out)
}

/// `sandbox_steam_open` without answers: the host login closes no Steam
/// of the sandbox.
fn open_blocker(sid: &Sid) -> Blocker {
    Blocker::new(
        Code::SandboxSteamOpen,
        format!("the Steam of sandbox {sid} is open on the host or about to open; close it first"),
        Vec::new(),
    )
}

fn account_blocker() -> Blocker {
    Blocker::new(
        Code::DesktopSteamAccount,
        "the desktop Steam runs with the same account; taken-over games would fail on both \
         sides (close it first)",
        Vec::new(),
    )
}

fn blocked(sid: &Sid, blockers: Vec<Blocker>) -> Error {
    Error::new(Code::Blocked, format!("the host login of {sid} is blocked")).blockers(blockers)
}

/// Every configured sandbox HOME that resolves: a Steam of one of them is
/// not the desktop's.
pub(crate) fn sandbox_homes(ctx: &Ctx, cfg: &Config) -> Vec<PathBuf> {
    cfg.sandboxes
        .iter()
        .filter_map(|sc| cfg.home_dir(&ctx.paths, sc).ok())
        .collect()
}

/// The sandbox shows a game in the desktop Steam's prefix
/// (`Game::takes_over`). A list that does not parse counts none, logged,
/// as at a start: the gate guards no data.
fn taken_over(ctx: &Ctx, cfg: &Config, sid: &Sid) -> bool {
    match model::shown(cfg, &Roots::resolve(&ctx.paths), sid) {
        Ok(games) => games.iter().any(model::Game::takes_over),
        Err(e) => {
            log::warn!("cannot read the games of {sid}: {}", e.detail);
            false
        }
    }
}

/// The desktop Steam runs logged into an account the sandbox at `home`
/// may log into, by the rule of the start gates ([`login::candidates`]).
/// Not known is not the same, as at a start (`procs::desktop_account`).
pub(crate) fn same_account(ctx: &Ctx, homes: &[PathBuf], home: &Path) -> bool {
    let Some(desktop) = procs::desktop_account(ctx, homes) else {
        return false;
    };
    login::accounts(home).is_ok_and(|mine| login::candidates(&mine).contains(&desktop.steam_id))
}

/// A provisioning failure the prepare logs and skips: the library is not
/// set up yet (`not_set_up`), or a file operation failed (`internal`, the
/// finish provisions again and raises it). Every other code is a refusal
/// that guards the HOME (a session, a link out of it, a busy lock, podman
/// without an answer) and stops the prepare: skipped, the Steam would
/// open beside what the refusal guards against.
pub(crate) fn skippable(e: &Error) -> bool {
    matches!(e.code, Code::NotSetUp | Code::Internal)
}

/// Shuts the desktop Steam down while it runs or may run (`steam
/// -shutdown`, then polled [`SHUTDOWN_POLLS`] times a second apart); true
/// once it is known not to run. One that stays is logged; the caller's
/// account check after it decides. `homes`: every configured sandbox
/// HOME, whose Steam is no desktop Steam.
pub(crate) fn close_desktop_steam(ctx: &Ctx, homes: &[PathBuf], progress: &dyn Progress) -> bool {
    if !procs::desktop_steam_running(ctx, homes).possible() {
        return true;
    }
    progress.step("closing the desktop Steam: games run from one Steam at a time");
    let closed = || !procs::desktop_steam_running(ctx, homes).possible();
    if shutdown_steam(ctx, &BTreeMap::new(), SHUTDOWN_POLLS, closed) {
        return true;
    }
    log::warn!("the desktop Steam did not close within {SHUTDOWN_POLLS} s");
    false
}

/// `steam -shutdown` with `env` added (empty: the desktop's own Steam),
/// then `closed` asked up to `polls` times a second apart; true once it
/// says so. The command's outcome is not looked at, the poll tells: a
/// `steam` that returns before its client exited is the usual case, and
/// one that does not return is cut after [`SHUTDOWN_TIMEOUT`]. The one
/// close of a Steam on the desktop, for the desktop Steam and a sandbox's.
pub(crate) fn shutdown_steam(
    ctx: &Ctx,
    env: &BTreeMap<String, String>,
    polls: u32,
    closed: impl Fn() -> bool,
) -> bool {
    let mut cmd = Cmd::new("steam").arg("-shutdown").timeout(SHUTDOWN_TIMEOUT);
    for (key, value) in env {
        cmd = cmd.env(key, value);
    }
    let _ = ctx.run.run(&cmd);
    for _ in 0..polls {
        if closed() {
            return true;
        }
        ctx.clock.sleep(Duration::from_secs(1));
    }
    false
}

/// `Code::DesktopSteamCloseFailed`: a close of the desktop Steam was asked
/// and it still runs with the sandbox's account. The one refusal for it,
/// at a host login and at a session start.
pub fn desktop_steam_close_failed() -> Error {
    Error::new(
        Code::DesktopSteamCloseFailed,
        "the desktop Steam did not close; taken-over games would fail on both sides \
         (close it and try again)",
    )
}
