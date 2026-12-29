//! The refusals every switch checks before it moves anything: the game's
//! kind and mode, a prefix named in `env`, save pairs outside the prefix,
//! an unsettled vault, a desktop process in a folder the switch touches.

use super::desktop;
use super::folders::World;
use crate::config::{PREFIX_VAR, env_prefix_key, trim_space};
use crate::error::{Error, Result};
use crate::fsx::Folder;
use crate::games::model::{Game, PrefixMode};
use crate::run::Ctx;
use podstage_proto::Code;
use podstage_proto::session_files::paths::SAVES_DIR;
use std::ffi::OsStr;
use std::io;
use std::path::{Component, Path, PathBuf};

/// The guard error a step can show in a refusal.
pub(super) fn refused(code: Code, text: impl Into<String>) -> Error {
    Error::new(code, text.into())
}

pub(super) fn kind_name(mode: PrefixMode) -> &'static str {
    match mode {
        PrefixMode::Parallel => "a prefix per sandbox",
        PrefixMode::Shared => "one shared prefix",
        PrefixMode::Desktop => "the desktop's prefix",
        PrefixMode::None => "no prefix",
    }
}

pub(super) fn switchable(game: &Game, mode: PrefixMode) -> Result<()> {
    let now = game.prefix().mode();
    if now == mode {
        return Ok(());
    }
    Err(refused(
        Code::NotSwitchable,
        format!(
            "{} does not run in {} (it runs in {})",
            game.name,
            kind_name(mode),
            kind_name(now)
        ),
    ))
}

/// A prefix named in `env` is the user's folder: no switch moves it.
pub(super) fn env_free(game: &Game) -> Result<()> {
    if game.prefix().from_env() {
        let key = env_prefix_key(game.kind).unwrap_or_default();
        return Err(refused(
            Code::NotSwitchable,
            format!(
                "{} sets its prefix in env ({key}); remove it first",
                game.name
            ),
        ));
    }
    Ok(())
}

/// A save pair outside `${PREFIX}`: one vault serves every sandbox of a
/// shared prefix, a folder outside it differs per sandbox HOME.
pub(super) fn pairs_inside(game: &Game) -> Result<()> {
    match outside_pair(game) {
        Some(side) => Err(refused(
            Code::PairOutsidePrefix,
            format!("save folder outside the prefix: {side}"),
        )),
        None => Ok(()),
    }
}

/// The first save pair of `game` whose sandbox side lies outside the
/// prefix (the host side for a pair without one), as written. Such a game
/// cannot share its prefix, and its vault is per sandbox
/// (`saves::plan::scope`): a folder outside the prefix differs per
/// sandbox, one vault for all would push a sandbox's older copy over the
/// host. Lexical: a `..` that leaves `${PREFIX}` is outside.
pub fn outside_pair(game: &Game) -> Option<&str> {
    game.saves.iter().find_map(|pair| {
        let side = trim_space(&pair.sandbox);
        let inside = if side.is_empty() {
            crate::config::in_wine_user_folder(trim_space(&pair.host))
        } else if side == PREFIX_VAR {
            true
        } else {
            side.strip_prefix(&format!("{PREFIX_VAR}/"))
                .is_some_and(stays_below)
        };
        (!inside).then_some(if side.is_empty() {
            pair.host.as_str()
        } else {
            side
        })
    })
}

/// Whether the relative path `rest` stays below its start: no `..` climbs
/// above it at any point.
fn stays_below(rest: &str) -> bool {
    let mut depth = 0usize;
    for part in Path::new(rest).components() {
        match part {
            Component::Normal(_) => depth += 1,
            Component::ParentDir => match depth.checked_sub(1) {
                Some(d) => depth = d,
                None => return false,
            },
            Component::RootDir | Component::Prefix(_) => return false,
            Component::CurDir => {}
        }
    }
    true
}

/// An open conflict or a running marker in a vault of the game: merged
/// now, the conflict would read as agreed, the running session's saves
/// would be lost. Its next start syncs them. A vault folder that cannot be
/// opened (only a missing one, or a file in its place, is no vault) and a
/// state that does not read refuse (`StoreInvalid`): either could hold a
/// conflict or a marker.
pub(super) fn vaults_settled(world: &World, game: &Game) -> Result<()> {
    for place in &world.places {
        let parts = [
            OsStr::new(SAVES_DIR),
            OsStr::new(place.sid.as_str()),
            OsStr::new(game.id.as_str()),
        ];
        let vault = match Folder::open_beneath(&world.data, &parts, false) {
            Ok(vault) => vault,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(e) => {
                return Err(refused(
                    Code::StoreInvalid,
                    format!(
                        "the save vault {} cannot be opened: {e}",
                        world.v(place.sid.as_str(), &game.id).display()
                    ),
                ));
            }
        };
        let Some(state) = super::vault::state_of(vault, &world.v(place.sid.as_str(), &game.id))?
        else {
            continue;
        };
        let conflict = state
            .pairs
            .values()
            .any(|e| e.status.as_deref() == Some("conflict"));
        if conflict {
            return Err(refused(
                Code::SaveConflict,
                format!("resolve the save conflict in {}", place.sid),
            ));
        }
        if state.running.is_some() {
            return Err(refused(
                Code::SavePending,
                format!(
                    "the last session of {} ended while {} ran; start {} once so its saves sync",
                    place.sid, game.name, place.sid
                ),
            ));
        }
    }
    Ok(())
}

/// Refuses while a desktop process uses one of `folders`.
pub(super) fn no_users(ctx: &Ctx, folders: &[PathBuf]) -> Result<()> {
    if let Some((path, pid)) = desktop::users(ctx, folders).first() {
        return Err(refused(
            Code::DesktopUsesPrefix,
            format!("a desktop process uses {} (pid {pid})", path.display()),
        ));
    }
    Ok(())
}
