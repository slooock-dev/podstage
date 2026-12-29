//! The data folder binds of a sandbox session, in the session-files
//! contract's form (Bases): `DATA_DIR/locks` read-only, and for each game
//! the session keeps on a shared prefix its folder `DATA_DIR/games/<game>`
//! writable with its `.backups.lock` read-only over itself, each at its
//! own path. The runner takes the prefix and save locks from the first
//! and writes the build record into the second; no other game's folder
//! is bound. Each source must be on the host (the service creates the
//! lock folder, the game folders and their `.backups.lock` before the
//! start): podman would create a missing one empty, and the runner would
//! take locks nobody else sees. A session writes its game folders, so a
//! `.backups.lock` that is no plain file refuses the start: a link there
//! would bind whatever it points to into the session.

use std::fs;
use std::path::PathBuf;

use podstage_proto::session_files::paths::BACKUPS_LOCK;
use podstage_proto::{Code, GameId};

use crate::error::{Error, Result};
use crate::games::mounts::{Cause, HomeLink};
use crate::run::Ctx;

use super::Bind;
use super::gather::{absent, must_be_dir, not_found, spellable};
use super::rows::unaliased;
use crate::games::places::Own;

/// The binds of the lock folder and of the folders of `games`. Refused
/// with `Code::NotFound` when one is not on the host, `Code::Invalid` when
/// one cannot be spelled, meets a guarded folder of `own`, or lands where
/// a bind of `taken` lands. A game id names one folder below
/// `DATA_DIR/games`: `GameId` holds neither `/` nor `.`.
pub(super) fn binds(
    ctx: &Ctx,
    games: &[GameId],
    own: &Own,
    link: Option<&HomeLink>,
    taken: &[Bind],
) -> Result<Vec<Bind>> {
    let locks = ctx.paths.locks_dir();
    must_be_dir(&locks, "lock folder")?;
    let mut out = vec![bind(locks, true, link)];
    let mut ids: Vec<&GameId> = games.iter().collect();
    ids.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
    ids.dedup();
    for id in ids {
        let folder = game_folder(ctx, id);
        must_be_dir(&folder, "game folder")?;
        let lock = folder.join(BACKUPS_LOCK);
        match fs::symlink_metadata(&lock) {
            Ok(m) if m.is_file() => {}
            Ok(_) => {
                return Err(Error::new(
                    Code::Invalid,
                    format!(
                        "backups lock {} is no plain file; a session writes its game folder",
                        lock.display()
                    ),
                ));
            }
            Err(e) if absent(&e) => return Err(not_found("backups lock", &lock)),
            Err(e) => return Err(Error::io("look at", &lock, &e)),
        }
        out.push(bind(folder, false, link));
        out.push(bind(lock, true, link));
    }
    for b in &out {
        let why = if !spellable(&b.host, false) || !spellable(&b.dest, false) {
            "a path holds ':' or is not UTF-8".to_owned()
        } else if let Some(folder) = own.hit(&b.host) {
            Cause::OwnFolder(folder).detail()
        } else if taken.iter().any(|t| t.dest == b.dest) {
            "a second bind of one destination".to_owned()
        } else {
            continue;
        };
        return Err(Error::new(
            Code::Invalid,
            format!("data folder bind {}: {why}", b.host.display()),
        ));
    }
    Ok(out)
}

/// The folder of `game` a session that keeps it on a shared prefix binds
/// writable at its own path: `DATA_DIR/games/<game>`.
pub(super) fn game_folder(ctx: &Ctx, game: &GameId) -> PathBuf {
    ctx.paths.games_dir().join(game.as_str())
}

fn bind(host: PathBuf, read_only: bool, link: Option<&HomeLink>) -> Bind {
    Bind {
        dest: unaliased(host.clone(), link),
        host,
        read_only,
    }
}
