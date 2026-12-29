//! The notices of a session: the game a lock refused and the games that run
//! without save sync, as the runner writes them into the HOME.
//!
//! Code in the session writes both files, a game included: they are read
//! with no link followed, and only games the sandbox shows are named, so a
//! planted id names nothing else.

use std::path::Path;

use podstage_proto::api::GameNotice;
use podstage_proto::session_files::limits::{
    REFUSED_FILE_BYTES, SAVES_ELSEWHERE_FILE_BYTES, SAVES_ELSEWHERE_FILE_ITEMS,
};
use podstage_proto::session_files::paths::{REFUSED, SAVES_ELSEWHERE};
use podstage_proto::session_files::{RefusedFile, SavesElsewhereFile};
use podstage_proto::{GameId, Sid};

use crate::config::Config;
use crate::fsx::beneath;
use crate::games::model::{self, Game, Roots};
use crate::prefix::lock;
use crate::run::Ctx;
use crate::saves::status::save_lock;
use crate::session::state::Record;

/// How long a refusal shows.
const REFUSED_S: u64 = 60;

/// The refused game of the last [`REFUSED_S`] and the games without save
/// sync of this start, each with the sandbox that holds its lock, the
/// session's own included; none for a holder no record names.
pub(super) fn read(
    ctx: &Ctx,
    cfg: &Config,
    sid: &Sid,
    record: &Record,
) -> (Vec<GameNotice>, Vec<GameNotice>) {
    let refused = refused(record);
    let elsewhere = elsewhere(record);
    if refused.is_none() && elsewhere.is_empty() {
        return Default::default();
    }
    let shown = match model::shown(cfg, &Roots::resolve(&ctx.paths), sid) {
        Ok(shown) => shown,
        Err(e) => {
            log::warn!("cannot read the games of {sid}: {}", e.detail);
            return Default::default();
        }
    };
    let now = super::unix_now(ctx);
    let find = |id: &GameId| shown.iter().find(|g| &g.id == id);
    let refused = refused
        .filter(|r| now.saturating_sub(r.since) < REFUSED_S)
        .and_then(|r| {
            let game = find(&r.game)?;
            let holder = prefix_holder(ctx, game);
            Some(notice(game, holder, r.since))
        });
    let elsewhere = elsewhere
        .into_iter()
        .filter_map(|(id, since)| {
            let game = find(&id)?;
            let holder = save_lock(ctx, &game.id).and_then(|l| l.sandbox);
            Some(notice(game, holder, since))
        })
        .collect();
    (refused.into_iter().collect(), elsewhere)
}

fn notice(game: &Game, holder: Option<Sid>, at: u64) -> GameNotice {
    GameNotice {
        game: game.id.clone(),
        name: game.name.clone(),
        holder,
        at,
    }
}

fn prefix_holder(ctx: &Ctx, game: &Game) -> Option<Sid> {
    let host = game.prefix().host_folder()?;
    lock::holder(ctx, host.path()).map(|(sid, _)| sid)
}

fn refused(record: &Record) -> Option<RefusedFile> {
    let bytes = beneath::read(&record.home, Path::new(REFUSED), REFUSED_FILE_BYTES).ok()??;
    serde_json::from_slice(&bytes).ok()
}

/// The games of `saves-elsewhere.json` that name this start, with since.
fn elsewhere(record: &Record) -> Vec<(GameId, u64)> {
    let file: Option<SavesElsewhereFile> = beneath::read(
        &record.home,
        Path::new(SAVES_ELSEWHERE),
        SAVES_ELSEWHERE_FILE_BYTES,
    )
    .ok()
    .flatten()
    .and_then(|b| serde_json::from_slice(&b).ok());
    let file = file.unwrap_or_default();
    if file.len() as u64 > SAVES_ELSEWHERE_FILE_ITEMS {
        return Vec::new();
    }
    file.into_iter()
        .filter(|(_, r)| r.started == record.started)
        .map(|(id, r)| (id, r.since))
        .collect()
}
