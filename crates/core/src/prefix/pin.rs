//! The Proton of a shared prefix (F-SRC-07).
//!
//! A game in mode shared runs one prefix in every sandbox, so the Proton
//! that runs it is pinned in `compat_tool`. A custom tool is one build
//! everywhere; Steam's own Proton is per sandbox (an overlay sandbox may
//! have updated it in its upper, or installed its own copy), so the same
//! name can be another build. The baseline `proton-build` is the build
//! that last ran the prefix; [`drift`] compares it at a session start with
//! the build the sandbox is about to run and marks a change that comes
//! from another sandbox or goes back: Proton then upgrades or downgrades
//! the prefix without asking, and a downgrade can break it silently.

use std::time::Duration;

use podstage_proto::session_files::limits::{
    PROTON_BUILD_FILE_BYTES, PROTON_CHANGE_FILE_BYTES, PROTON_CHANGE_FILE_WAIT,
};
use podstage_proto::session_files::paths::{PROTON_BUILD, PROTON_CHANGE};
use podstage_proto::session_files::{ProtonBuildFile, ProtonChangeFile};
use podstage_proto::{Code, GameId};

use super::gamedir::{GameDir, Got};
use crate::config::{GameKind, RawGame, SandboxConfig};
use crate::error::{Error, Result};
use crate::games::model::{Game, Kind, PrefixMode};
use crate::run::Ctx;
use crate::sources::proton;

/// Why a shared umu game got no pin.
pub const UNPINNED_UMU: &str =
    crate::tr_key!("no Proton on the host to pin, it runs on umu-run's own");

/// False with `proton_drift_ok` and for umu with its own `PROTONPATH`:
/// neither build is podstage's to pin.
pub fn wants_pin(drift_ok: bool, kind: GameKind, env_has_protonpath: bool) -> bool {
    !(drift_ok || (kind == GameKind::Umu && env_has_protonpath))
}

fn wants(game: &Game) -> bool {
    wants_pin(
        game.proton_drift_ok,
        game.kind,
        game.env.contains_key("PROTONPATH"),
    )
}

/// The Proton shared game `game` is pinned to: `found` (the tool that ran
/// its prefix), else its `compat_tool`, else the host's default pin;
/// empty where [`wants_pin`] is false. Unpinned, Steam's moving default
/// would upgrade the one prefix under every other sandbox. umu: only its
/// own `compat_tool` or a tool the host has, else empty
/// ([`UNPINNED_UMU`]): a sandbox's own copy does not count, the shared
/// prefix runs in every sandbox.
pub fn pin_for(ctx: &Ctx, game: &Game, found: &str) -> Result<String> {
    if !wants(game) {
        return Ok(String::new());
    }
    pick(ctx, game.kind, game.compat_tool.trim(), found)
}

fn pick(ctx: &Ctx, kind: GameKind, own: &str, found: &str) -> Result<String> {
    if kind != Kind::Umu {
        if !found.is_empty() {
            return Ok(found.to_owned());
        }
        if !own.is_empty() {
            return Ok(own.to_owned());
        }
        return proton::default_pin(ctx);
    }
    for tool in [found.to_owned(), own.to_owned(), proton::default_pin(ctx)?] {
        if !tool.is_empty() && (tool == own || proton::host_has(ctx, &tool)?) {
            return Ok(tool);
        }
    }
    Ok(String::new())
}

/// The pin a save of entry `new` writes before the config checks it
/// (R-GAM-09): a proton or umu entry becoming shared without
/// `compat_tool` gets the tool [`pin_for`] picks; an entry that was
/// shared before (`before`) keeps its `compat_tool` as the save names it,
/// empty included, so a save never moves the Proton of a prefix in use.
/// None: nothing to set.
pub fn on_save(ctx: &Ctx, before: Option<&RawGame>, new: &RawGame) -> Result<Option<String>> {
    let was_shared = before.is_some_and(|b| b.prefix_mode == PrefixMode::Shared);
    if was_shared
        || new.prefix_mode != PrefixMode::Shared
        || new.kind == Kind::Native
        || !new.compat_tool.trim().is_empty()
        || !wants_pin(
            new.proton_drift_ok,
            new.kind,
            new.env.contains_key("PROTONPATH"),
        )
    {
        return Ok(None);
    }
    let pin = pick(ctx, new.kind, "", "")?;
    Ok((!pin.is_empty()).then_some(pin))
}

/// A shared game on an official pin: the games [`drift`] compares.
pub(crate) fn applies(game: &Game) -> bool {
    game.prefix().mode() == PrefixMode::Shared
        && wants(game)
        && proton::is_official(game.compat_tool.trim())
}

fn iso(ctx: &Ctx) -> String {
    super::now_iso(ctx)
}

/// Records `build` as the one that last ran `game`'s prefix, in sandbox
/// `sandbox`, under tool `tool`: the baseline a switch writes for the
/// chosen sandbox.
pub fn record(ctx: &Ctx, game: &GameId, sandbox: &str, tool: &str, build: &str) -> Result<()> {
    let dir = GameDir::open(ctx, game, true)?
        .ok_or_else(|| Error::new(Code::Internal, format!("no game folder for {game}")))?;
    let file = ProtonBuildFile {
        build: build.to_owned(),
        sandbox: sandbox.to_owned(),
        tool: tool.to_owned(),
        at: iso(ctx),
    };
    dir.write(PROTON_BUILD, &super::json(&file)?)
}

fn stamp(build: &str) -> Option<u64> {
    let head = build.split_whitespace().next().unwrap_or_default();
    (!head.is_empty() && head.bytes().all(|b| b.is_ascii_digit()))
        .then(|| head.parse().ok())
        .flatten()
}

fn label(build: &str) -> &str {
    match build.split_once(char::is_whitespace) {
        Some((_, name)) if stamp(build).is_some() => name.trim_start(),
        _ => build,
    }
}

/// The warning for `game` at a session start in sandbox `sc` (HOME
/// `home`), None for none. Applies only to [`applies`]. An official pin
/// the sandbox cannot resolve is reported at every start. A build other
/// than the recorded one is marked when it comes from another sandbox or
/// is older (leading number of the version line; an unknown order counts
/// as older); a newer build in the same sandbox is Steam's own update.
/// The mark stays until [`clear_change`]; a dismissed change is not
/// marked again. The mark is changed under the game folder's lock; while
/// a session start holds it past the contract's wait the warning is given
/// and nothing is marked. A mark that does not read is named in the
/// warning and never written over.
pub fn drift(
    ctx: &Ctx,
    sc: &SandboxConfig,
    home: &std::path::Path,
    game: &Game,
) -> Result<Option<String>> {
    if !applies(game) {
        return Ok(None);
    }
    let tool = game.compat_tool.trim();
    let build = proton::tool_build(ctx, sc, home, tool)?;
    if build.is_empty() {
        return Ok(Some(format!("Proton {tool} not found in {}", sc.name)));
    }
    let Some(dir) = GameDir::open(ctx, &game.id, false)? else {
        return Ok(None);
    };
    let last = match dir.read(PROTON_BUILD, PROTON_BUILD_FILE_BYTES) {
        Got::Missing => return Ok(None),
        Got::Refused(_) => None,
        Got::Bytes(b) => serde_json::from_slice::<serde_json::Value>(&b).ok(),
    };
    let old = last
        .as_ref()
        .and_then(|v| v.get("build"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let Some(old) = old else {
        return Ok(Some(format!(
            "{}: Proton build record {} is unreadable; the next run writes it again",
            game.name,
            dir.path().join(PROTON_BUILD).display()
        )));
    };
    if old == build {
        return Ok(None);
    }
    let older = match (stamp(&old), stamp(&build)) {
        (Some(a), Some(b)) => b < a,
        _ => true,
    };
    let where_ = last
        .as_ref()
        .and_then(|v| v.get("sandbox"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if where_.as_deref() == Some(sc.name.as_str()) && !older {
        return Ok(None);
    }
    let where_ = where_.unwrap_or_else(|| "an unknown sandbox".into());
    let (mut a, mut b) = (label(&old).to_owned(), label(&build).to_owned());
    if a == b {
        (a, b) = (old.clone(), build.clone());
    }
    let warning = format!(
        "{}: Proton changed from {a} to {b} (last run in {where_}); a prefix can break when a build goes back",
        game.name
    );
    let same = |m: &ProtonChangeFile| {
        (m.from.as_str(), m.to.as_str(), m.sandbox.as_str())
            == (old.as_str(), build.as_str(), where_.as_str())
    };
    let unreadable = |why: String| Ok(Some(format!("{warning}; {why}")));
    let _lock = match dir.lock_folder(Duration::from_millis(PROTON_CHANGE_FILE_WAIT)) {
        Ok(lock) => lock,
        // A session start that holds the folder longer: the start warns
        // and marks nothing, it is never refused for a mark.
        Err(e) if e.code == Code::Busy => {
            log::info!("{}: build change not marked, {}", game.name, e.detail);
            return match read_mark(&dir) {
                Mark::Read(m) if same(&m) && m.dismissed => Ok(None),
                Mark::Unreadable(why) => unreadable(why),
                _ => Ok(Some(warning)),
            };
        }
        Err(e) => return Err(e),
    };
    let mark = match read_mark(&dir) {
        Mark::Unreadable(why) => return unreadable(why),
        Mark::Read(m) => Some(m),
        Mark::Missing => None,
    };
    if mark.as_ref().is_some_and(|m| same(m) && m.dismissed) {
        return Ok(None);
    }
    if !mark.as_ref().is_some_and(same) {
        let sticky = mark.as_ref().is_some_and(|m| m.older && !m.dismissed);
        let file = ProtonChangeFile {
            from: old.clone(),
            to: build.clone(),
            sandbox: where_.clone(),
            older: older || sticky,
            at: iso(ctx),
            dismissed: false,
            extra: Default::default(),
        };
        dir.write(PROTON_CHANGE, &super::json(&file)?)?;
    }
    Ok(Some(warning))
}

/// The build change mark of a game folder as it reads.
enum Mark {
    Missing,
    Read(ProtonChangeFile),
    /// Why it does not read, naming the file. Such a mark is never
    /// written over: a dismissal it holds would be lost, silently.
    Unreadable(String),
}

fn read_mark(dir: &GameDir) -> Mark {
    let file = dir.path().join(PROTON_CHANGE);
    let bad = |why: &str| Mark::Unreadable(format!("{} {why} and stays as it is", file.display()));
    match dir.read(PROTON_CHANGE, PROTON_CHANGE_FILE_BYTES) {
        Got::Missing => Mark::Missing,
        Got::Refused(why) => bad(&why),
        Got::Bytes(b) => match serde_json::from_slice(&b) {
            Ok(m) => Mark::Read(m),
            Err(_) => bad("does not read"),
        },
    }
}

/// The marked build change of `game`, None without one, after a dismiss,
/// or where [`drift`] does not apply.
pub fn change(ctx: &Ctx, game: &Game) -> Result<Option<ProtonChangeFile>> {
    if !applies(game) {
        return Ok(None);
    }
    let Some(dir) = GameDir::open(ctx, &game.id, false)? else {
        return Ok(None);
    };
    Ok(match read_mark(&dir) {
        Mark::Read(m) if !m.dismissed => Some(m),
        _ => None,
    })
}

/// Dismisses the mark: the same change is not marked again, the next
/// other one is. Without a mark nothing is written. `Busy` while a session
/// start holds the game folder's lock longer than the contract's wait,
/// `StoreInvalid` naming the mark when it does not read.
pub fn clear_change(ctx: &Ctx, game: &GameId) -> Result<()> {
    let Some(dir) = GameDir::open(ctx, game, false)? else {
        return Ok(());
    };
    let refuse = |why: String| Err(Error::new(Code::StoreInvalid, why));
    match read_mark(&dir) {
        Mark::Missing => return Ok(()),
        Mark::Unreadable(why) => return refuse(why),
        Mark::Read(_) => {}
    }
    let _lock = dir.lock_folder(Duration::from_millis(PROTON_CHANGE_FILE_WAIT))?;
    match read_mark(&dir) {
        Mark::Read(mut mark) if !mark.dismissed => {
            mark.dismissed = true;
            dir.write(PROTON_CHANGE, &super::json(&mark)?)?;
        }
        Mark::Unreadable(why) => return refuse(why),
        _ => {}
    }
    Ok(())
}
