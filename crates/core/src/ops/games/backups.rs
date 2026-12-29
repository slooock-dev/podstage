//! The folders the prefix switches of a game left in place (F-GAC-14):
//! the list and the delete of one, also for a removed game while its
//! `backups.json` exists.

use podstage_proto::api::{Backup, BackupDelete, BackupList, BackupQuery};
use podstage_proto::{Code, GameId};

use crate::config;
use crate::error::{Error, Result};
use crate::games::model::Roots;
use crate::prefix::backups as engine;
use crate::run::{Caller, Ctx};

use super::switch::backup_line;

/// The backups of game `game` in list order, each with the `index` a
/// delete names and `shown` (`~/...` inside the host home); `measure`
/// walks each folder of the game's own places for its size now, else the
/// sizes are the ones the switch stored. `NotFound` for a game the config
/// does not list and that has no backups list.
pub fn backups(ctx: &Ctx, _caller: Caller, game: &GameId, req: BackupQuery) -> Result<BackupList> {
    let listed = match engine::listing(ctx, game, req.measure)? {
        Some(listed) => listed,
        None if config::load(ctx)?.games.iter().any(|g| &g.id == game) => Vec::new(),
        None => return Err(Error::new(Code::NotFound, format!("no game '{game}'"))),
    };
    let roots = Roots::resolve(&ctx.paths);
    Ok(BackupList {
        backups: listed
            .iter()
            .map(|l| backup_line(game, &roots, l.index, &l.entry))
            .collect(),
    })
}

/// Deletes backup `index` of game `game` ([`engine::delete`]): `req.path`
/// is the folder the caller saw there, another one is `BackupChanged`, an
/// empty one `Invalid`: an index alone would delete whatever stands there
/// after a concurrent change of the list. Refused also with `NotFound`,
/// `BackupKept`, `MoveUnfinished` and `DesktopUsesPrefix`. Returns the
/// deleted entry.
pub fn delete_backup(
    ctx: &Ctx,
    _caller: Caller,
    game: &GameId,
    index: u32,
    req: BackupDelete,
) -> Result<Backup> {
    let at = usize::try_from(index).unwrap_or(usize::MAX);
    if req.path.is_empty() {
        return Err(config::field("path", "the folder seen at the index"));
    }
    let entry = engine::delete(ctx, game, at, &req.path)?;
    Ok(backup_line(game, &Roots::resolve(&ctx.paths), at, &entry))
}
