//! A game of the global list as the list shows it: its stored fields and
//! its view per sandbox (shown, autostart, status, why the start leaves it
//! out). Reads what a listing may: the target's existence, each HOME's
//! Steam login, the prefix journals and the paths of the pictures; never a
//! prefix lock, a vault or a backup list (design 6.13).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use podstage_proto::api::{self, ArtSlot, EntryStatus, GameAppearance, GameSource, SavePair};
use podstage_proto::{GameId, Sid};

use crate::config::{Config, RawGame, trim_space};
use crate::error::Result;
use crate::fsx::{self, Place};
use crate::games::art;
use crate::games::model::{self, Facts, Game, GameFacts, Kind, PrefixMode, Roots, Status};
use crate::games::own;
use crate::ops::fs::{self as host_fs, Reach};
use crate::prefix;
use crate::run::Ctx;
use crate::sources;
use crate::steam::Fact;
use crate::steam::login;

use super::write::runtime_tool;

/// The line of `problems` for a Steam Linux Runtime as the tool: refused
/// when written, only reported when stored (R-GAM-05).
pub(super) const RUNTIME_PIN: &str =
    "compat_tool is a Steam Linux Runtime, no Proton: pick a Proton build";

/// Why a game cannot become shared: a save pair outside the prefix.
const SHARED_BLOCKED: &str = "save folder outside the prefix";

/// What one listing knows of every sandbox, gathered once.
pub(super) struct View {
    roots: Roots,
    games: BTreeMap<GameId, Game>,
    /// The games whose start file is not on the host.
    gone: BTreeSet<GameId>,
    seats: Vec<Seat>,
    reach: Reach,
}

/// One sandbox as the list shows it.
struct Seat {
    sid: Sid,
    autostart: Option<GameId>,
    hidden: Vec<GameId>,
    logged_in: bool,
    /// Per left-out game the first reason, as `left_out` lists them.
    left_out: BTreeMap<GameId, String>,
}

impl View {
    /// The view of `cfg`: every game parsed, each sandbox's leave-out with
    /// the facts a listing reads. A sandbox whose HOME does not resolve is
    /// its error: the config holds no such sandbox once it loaded.
    pub(super) fn new(ctx: &Ctx, cfg: &Config) -> Result<View> {
        let roots = Roots::resolve(&ctx.paths);
        let parsed = model::all(cfg, &roots)?;
        let homes_root = fsx::canonicalize_lax(&cfg.sandbox_root(&ctx.paths)?);
        let games_dir = fsx::canonicalize_lax(&ctx.paths.games_dir());
        let facts: BTreeMap<GameId, GameFacts> = parsed
            .iter()
            .map(|g| (g.id.clone(), facts(ctx, g)))
            .collect();
        let mut seats = Vec::new();
        for sc in &cfg.sandboxes {
            let home = cfg.home_dir(&ctx.paths, sc)?;
            let shown: Vec<Game> = parsed.iter().filter(|g| sc.shows(&g.id)).cloned().collect();
            let mut at = Facts::new(
                fsx::canonicalize_lax(&home),
                homes_root.clone(),
                games_dir.clone(),
            );
            at.games = facts.clone();
            let left_out = model::left_out(sc, &shown, &at)
                .into_iter()
                .filter_map(|(id, why)| Some((id, why.first()?.detail())))
                .collect();
            seats.push(Seat {
                sid: sc.name.clone(),
                autostart: sc.autostart_game.clone(),
                hidden: sc.hidden_games.clone(),
                logged_in: login::logged_in(&home) == Fact::Yes,
                left_out,
            });
        }
        Ok(View {
            reach: host_fs::listing_reach(ctx, cfg),
            gone: facts
                .into_iter()
                .filter_map(|(id, f)| f.gone.then_some(id))
                .collect(),
            games: parsed.into_iter().map(|g| (g.id.clone(), g)).collect(),
            roots,
            seats,
        })
    }

    /// Entry `raw` of the config this view was made of, with its view per
    /// sandbox.
    pub(super) fn item(&self, ctx: &Ctx, raw: &RawGame) -> api::Game {
        let parsed = self.games.get(&raw.id);
        let gone = self.gone.contains(&raw.id);
        let mut appears_in = Vec::new();
        let mut hidden_in = Vec::new();
        for seat in &self.seats {
            if seat.hidden.contains(&raw.id) {
                hidden_in.push(seat.sid.clone());
                continue;
            }
            let autostart = seat.autostart.as_ref() == Some(&raw.id);
            appears_in.push(GameAppearance {
                sandbox: seat.sid.clone(),
                autostart,
                status: entry_status(model::status(gone, seat.logged_in, autostart)),
                left_out: seat.left_out.get(&raw.id).cloned().unwrap_or_default(),
            });
        }
        let allows = |p: &Path, at: Place| self.reach.allows_at(p, at).is_ok();
        let art_slots = ArtSlot::ALL
            .iter()
            .copied()
            .filter(|slot| art::servable(ctx, &raw.art, slot.as_str(), &allows))
            .collect();
        let mut problems = parsed.map(own::problems).unwrap_or_default();
        if runtime_tool(raw) {
            problems.push(RUNTIME_PIN.to_owned());
        }
        api::Game {
            id: raw.id.clone(),
            name: raw.name.clone(),
            kind: kind(raw.kind),
            target: raw.target.clone(),
            args: raw.args.clone(),
            workdir: raw.workdir.clone(),
            env: raw.env.clone(),
            compat_tool: raw.compat_tool.clone(),
            prefix_mode: mode(raw.prefix_mode),
            prefix_path: raw.prefix_path.clone(),
            prefix_base: mode(raw.prefix_base.mode()),
            mounts: raw.mounts.clone(),
            art: art_map(raw),
            host_lock: raw.host_lock.clone(),
            saves: raw
                .saves
                .iter()
                .map(|p| SavePair {
                    host: p.host.clone(),
                    sandbox: p.sandbox.clone(),
                })
                .collect(),
            own_files: raw.own_files.clone(),
            desktop_appid: raw.desktop_appid,
            source: model::source_of(&raw.source),
            source_ref: raw.source_ref.clone(),
            proton_drift_ok: raw.proton_drift_ok,
            save_sync: raw.save_sync,
            sandbox_count: u32::try_from(appears_in.len()).unwrap_or(u32::MAX),
            appears_in,
            hidden_in,
            takes_over: parsed.is_some_and(Game::takes_over),
            has_source: has_source(raw),
            prefix_shown: self.prefix_shown(raw),
            shared_blocked: match parsed {
                Some(g) if g.kind != Kind::Native && prefix::outside_pair(g).is_some() => {
                    SHARED_BLOCKED.to_owned()
                }
                _ => String::new(),
            },
            problems,
            art_slots,
        }
    }

    /// The desktop prefix to display: `prefix_path` resolved, `~/...` inside
    /// the host home; empty without one.
    fn prefix_shown(&self, raw: &RawGame) -> String {
        let written = trim_space(&raw.prefix_path);
        if written.is_empty() {
            return String::new();
        }
        match self.roots.expand(written) {
            Ok(path) => sources::home_relative(&self.roots, Path::new(&path)),
            Err(_) => written.to_owned(),
        }
    }
}

/// What a listing knows of `game` for the leave-out: the start file, the
/// desktop prefix resolved (a desktop game without it is left out), a
/// prefix change that stopped half way, the first own file without an own
/// copy. What a start
/// alone knows (a desktop process, desktop Steam's account, a missing
/// `pfx/`), the save pairs per sandbox and a link out of the game folders
/// (`games::outward`, walked by the start and the doctor) are not looked
/// at.
fn facts(ctx: &Ctx, game: &Game) -> GameFacts {
    GameFacts {
        gone: game.gone(),
        prefix: game
            .prefix()
            .host_folder()
            .filter(|h| !h.owned())
            .map(|h| fsx::canonicalize_lax(h.path())),
        move_unfinished: prefix::left_out(ctx, game),
        own_files: own::problems(game).into_iter().next(),
        ..GameFacts::default()
    }
}

/// A record of the entry in a known source that the update from source
/// can read again: `source_ref`, or for a desktop entry stored without
/// one its shortcut's appid. None for `manual`.
fn has_source(raw: &RawGame) -> bool {
    let known = raw.source == DESKTOP || sources::registry().iter().any(|s| s.name == raw.source);
    known
        && (!trim_space(&raw.source_ref).is_empty()
            || (raw.source == DESKTOP && raw.desktop_appid != 0))
}

/// The source of the desktop Steam's shortcuts.
const DESKTOP: &str = GameSource::DesktopSteam.as_str();

fn art_map(raw: &RawGame) -> BTreeMap<String, String> {
    let a = &raw.art;
    [
        ("grid", &a.grid),
        ("wide", &a.wide),
        ("hero", &a.hero),
        ("logo", &a.logo),
        ("icon", &a.icon),
    ]
    .into_iter()
    .filter(|(_, v)| !v.is_empty())
    .map(|(k, v)| (k.to_owned(), v.clone()))
    .collect()
}

pub(super) fn kind(k: Kind) -> api::GameKind {
    match k {
        Kind::Proton => api::GameKind::Proton,
        Kind::Native => api::GameKind::Native,
        Kind::Umu => api::GameKind::Umu,
    }
}

pub(super) fn mode(m: PrefixMode) -> api::PrefixMode {
    match m {
        PrefixMode::None => api::PrefixMode::None,
        PrefixMode::Desktop => api::PrefixMode::Desktop,
        PrefixMode::Parallel => api::PrefixMode::Parallel,
        PrefixMode::Shared => api::PrefixMode::Shared,
    }
}

fn entry_status(s: Status) -> EntryStatus {
    match s {
        Status::PathMissing => EntryStatus::PathMissing,
        Status::NeedsLogin => EntryStatus::NeedsLogin,
        Status::Autostart => EntryStatus::Autostart,
        Status::Ready => EntryStatus::Ready,
    }
}
