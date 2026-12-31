//! One add or save: the request merged into the stored entry, its
//! refusals, its questions, the one config write and the cleanup after it.
//! Every refusal and every question comes before the first write (the
//! stored pictures, the config); the questions are asked again inside the
//! write, against the config it changes.

use podstage_proto::api::{Confirm, GameNew, GamePatch, GameSaved};
use podstage_proto::{Code, GameId, Sid};
use serde_json::Value;

use crate::config::{
    self, Art, Config, GameKind, PrefixBase, PrefixMode, Problems, RawGame, SandboxConfig,
    has_category_c, trim_space,
};
use crate::error::{Error, Result};
use crate::games::model::{self, Game, Roots};
use crate::games::places::{KeptLibraries, Reach};
use crate::games::{art, carry, mo2, own};
use crate::ops::saves as save_ops;
use crate::prefix::{self, pin};
use crate::run::{Caller, Ctx};
use crate::saves::pairs;

use super::{global, kept};

mod device;

pub(super) use device::switch_refused;

/// The message of a value with a character the list cannot show.
const CATEGORY_C: &str = "must not contain control, format, private-use or unassigned characters";

/// One add (`base` None) or save.
pub(super) struct Write<'a> {
    pub base: Option<&'a GameId>,
    pub patch: &'a GamePatch,
    /// The explicit id of an add.
    pub id: Option<&'a str>,
    pub adopt: bool,
    pub appears: Option<&'a [Sid]>,
    pub confirm: &'a [Confirm],
    pub origin: Origin,
}

/// How a write came about, beside its request.
#[derive(Debug, Clone, Copy)]
pub(super) struct Origin {
    /// The write asks `library_rw` and switches the sandboxes. Off for the
    /// in-place write a batch's copy leaves right after: an overlay
    /// sandbox leaves the take-over out of a start until then.
    pub library_rw: bool,
    /// The paths come from a host source the caller named only by its
    /// reference (a desktop shortcut, a scanned folder's files): the
    /// device bound does not judge them, a path the device names
    /// itself is checked where it is named. Set for a request's own
    /// paths, a device would reach every folder its roots refuse.
    pub host_made: bool,
}

impl Origin {
    /// A request that names its own paths.
    pub const REQUEST: Origin = Origin {
        library_rw: true,
        host_made: false,
    };
}

/// One write planned on one read of the config: the stored entry, the
/// entry the write stores and what the plan found on the way.
struct Plan {
    before: Option<RawGame>,
    old: Option<Game>,
    raw: RawGame,
    game: Game,
    pinned: String,
    unpinned: String,
    library_rw: Vec<Sid>,
}

/// What the config write did.
struct Written {
    before_art: Vec<Art>,
    games: Vec<RawGame>,
    sandboxes: Vec<Sid>,
}

impl Write<'_> {
    /// The plan runs twice: on the config as read, so every refusal and
    /// every question comes before the stored pictures (a write); then
    /// under the config lock on the fresh config, whose entry the write
    /// replaces. Planned once outside, a save would write an entry merged
    /// from a stale read over a switch commit or another save made
    /// meanwhile, and judge parallel against shared on the stale mode,
    /// silently.
    pub(super) fn run(&self, ctx: &Ctx, caller: &Caller) -> Result<GameSaved> {
        let roots = Roots::resolve(&ctx.paths);
        let first = self.plan(ctx, caller, &config::load(ctx)?, &roots)?;
        let mut pictures = first.raw.art;
        if self.origin.host_made && self.patch.art.is_some() {
            pictures = art::take_unnamed(ctx, &first.raw.id, &pictures)?;
        }
        let stored = art::store(ctx, &first.raw.id, &pictures)?;
        let (plan, w) = config::update(ctx, |cfg| {
            let mut plan = self.plan(ctx, caller, cfg, &roots)?;
            if self.patch.art.is_some() {
                plan.raw.art = stored;
            }
            let w = self.apply(cfg, &plan);
            Ok((plan, w))
        })?;
        let Plan { old, raw, game, .. } = &plan;
        let new_shortcut_id = old.as_ref().is_some_and(|o| o.appid() != game.appid());
        if let Some(o) = old {
            // The carry logs its lines itself.
            carry::after_rename(ctx, o.appid(), game.appid(), game);
        }
        sweep_art(ctx, &raw.id, &w.before_art, &w.games);
        let mut dropped_own = Vec::new();
        let mut own_errors = Vec::new();
        if let Some(o) = old {
            let gone: Vec<_> = o
                .own_files
                .iter()
                .filter(|f| !game.own_files.contains(f))
                .collect();
            for sid in &w.sandboxes {
                for host in &gone {
                    match own::drop_one(ctx, sid, &game.id, host) {
                        Ok(true) => {
                            let text = host.to_string_lossy().into_owned();
                            if !dropped_own.contains(&text) {
                                dropped_own.push(text);
                            }
                        }
                        Ok(false) => {}
                        Err(e) => own_errors.push(format!("{sid}: {}", e.detail)),
                    }
                }
            }
        }
        Ok(GameSaved {
            game: super::get(ctx, caller.clone(), &raw.id)?,
            library_rw: plan.library_rw,
            pinned: plan.pinned,
            unpinned: plan.unpinned,
            new_shortcut_id,
            dropped_own,
            own_errors,
        })
    }

    /// The write planned on `cfg`: the merge into its entry, the pin, every
    /// refusal and the questions `self.confirm` leaves open.
    fn plan(&self, ctx: &Ctx, caller: &Caller, cfg: &Config, roots: &Roots) -> Result<Plan> {
        let before = match self.base {
            Some(id) => Some(global(cfg, id)?.clone()),
            None => None,
        };
        let old = before.as_ref().map(|b| Game::parse(b, roots)).transpose()?;
        let mut raw = self.entry(ctx, cfg, before.as_ref())?;
        let tool = pin::on_save(ctx, before.as_ref(), &raw)?;
        let pinned = tool.clone().unwrap_or_default();
        if let Some(tool) = tool {
            raw.compat_tool = tool;
        }
        let game = Game::parse(&raw, roots)?;
        let unpinned = if unpinned(before.as_ref(), &raw) {
            pin::UNPINNED_UMU.to_owned()
        } else {
            String::new()
        };
        let plan = Plan {
            library_rw: self.library_rw(cfg, &game),
            before,
            old,
            raw,
            game,
            pinned,
            unpinned,
        };
        self.refusals(ctx, caller, cfg, &plan)?;
        self.ask(&plan)?;
        Ok(plan)
    }

    /// The entry an add of `self` stores on `cfg`, pinned, judged by no
    /// rule but the id's: what a batch's copy checks before the write.
    pub(super) fn draft(&self, ctx: &Ctx, cfg: &Config) -> Result<RawGame> {
        let mut raw = self.entry(ctx, cfg, None)?;
        if let Some(tool) = pin::on_save(ctx, None, &raw)? {
            raw.compat_tool = tool;
        }
        Ok(raw)
    }

    /// The entry the write stores: the request merged into the stored
    /// entry (a new one for an add), its id, its source, the MO2 start.
    fn entry(&self, ctx: &Ctx, cfg: &Config, before: Option<&RawGame>) -> Result<RawGame> {
        let mut raw = model::merged(cfg, before, self.patch)?;
        if before.is_none() {
            raw.id = self.new_id(ctx, cfg, &raw.name)?;
        }
        if trim_space(&raw.source).is_empty() {
            "manual".clone_into(&mut raw.source);
        }
        if let Some(start) = &self.patch.mo2_start {
            raw.args = mo2::with_start(&raw.args, start);
        }
        Ok(raw)
    }

    /// The id of an add: the explicit one, refused when taken or when it
    /// has kept data the request does not adopt; else one derived from
    /// `name` past every listed id and every id with kept data.
    fn new_id(&self, ctx: &Ctx, cfg: &Config, name: &str) -> Result<GameId> {
        let Some(text) = self.id else {
            return super::free_id(ctx, cfg, name);
        };
        let id = GameId::parse(text).map_err(|_| {
            let reserved = GameId::RESERVED.join(", ");
            config::field(
                "id",
                format!("must be [a-z0-9][a-z0-9-]{{0,62}} and none of {reserved}"),
            )
        })?;
        if cfg.games.iter().any(|g| g.id == id) {
            return Err(config::field("id", format!("'{id}' is taken")));
        }
        if kept::ids(ctx)?.contains(&id) && !self.adopt {
            return Err(Error::new(
                Code::IdHasData,
                format!(
                    "data of a removed game '{id}' is kept: send adopt_data true to take it \
                     over, or pick another id"
                ),
            ));
        }
        Ok(id)
    }

    /// The refusals of the request, before anything is written.
    fn refusals(&self, ctx: &Ctx, caller: &Caller, cfg: &Config, p: &Plan) -> Result<()> {
        let (before, raw) = (p.before.as_ref(), &p.raw);
        let mut bad = Problems::default();
        if let Some(list) = self.appears {
            appears_problems(cfg, list, &mut bad);
        }
        if self.patch.compat_tool.is_some() && runtime_tool(raw) {
            bad.add(
                "compat_tool",
                "a Steam Linux Runtime is no Proton: pick a Proton build",
            );
        }
        let moving = [PrefixMode::Parallel, PrefixMode::Shared];
        if let Some(b) = before
            && moving.contains(&b.prefix_mode)
            && moving.contains(&raw.prefix_mode)
            && b.prefix_mode != raw.prefix_mode
        {
            bad.add(
                "prefix_mode",
                "parallel and shared switch through games.prefix, which moves the prefix",
            );
        }
        // Leaving desktop returns to the stored base; the other mode
        // moves prefixes, which only the switch does with its journal.
        if let Some(b) = before
            && b.prefix_mode == PrefixMode::Desktop
            && moving.contains(&raw.prefix_mode)
            && raw.prefix_mode != b.prefix_base.mode()
        {
            let base = match b.prefix_base {
                PrefixBase::Parallel => "parallel",
                PrefixBase::Shared => "shared",
            };
            bad.add(
                "prefix",
                format!(
                    "leaving the desktop prefix returns to {base}; switch afterwards with \
                     games.prefix (set_prefix), which moves the prefix"
                ),
            );
        }
        if self.patch.saves.is_some() || self.patch.save_sync == Some(true) {
            self.unreached_saves(ctx, cfg, p, &mut bad);
        }
        if matches!(caller, Caller::Device(_)) {
            device::bound(ctx, caller, cfg, p, self.origin, &mut bad)?;
        }
        device::library_rw(caller, p)?;
        bad.into_result()?;
        if let Some(o) = &p.old
            && o.prefix() != p.game.prefix()
            && let Some(why) = prefix::left_out(ctx, o)
        {
            return Err(Error::new(
                Code::MoveUnfinished,
                format!("{}: {why}; its prefix stays until the change ends", o.name),
            ));
        }
        Ok(())
    }

    /// A synced pair whose session side no sandbox that would show the game
    /// has (`saves[i].sandbox`): the engine would find nothing there, and
    /// the sync would end before a byte moved. Only this placement rule
    /// refuses a write; the others leave the game out of a start, where
    /// the status shows them. A stored entry with such a pair stays as it
    /// is until a write sets its pairs or its sync.
    fn unreached_saves(&self, ctx: &Ctx, cfg: &Config, p: &Plan, bad: &mut Problems) {
        if !p.game.save_sync || p.game.saves.is_empty() {
            return;
        }
        let shows: Vec<&SandboxConfig> = cfg
            .sandboxes
            .iter()
            .filter(|s| self.would_show(s, &p.game.id))
            .collect();
        let roots = Roots::resolve(&ctx.paths);
        let scan = KeptLibraries::for_call();
        let mut seen = std::collections::BTreeMap::new();
        let sandboxes: Vec<Option<&SandboxConfig>> = if shows.is_empty() {
            vec![None]
        } else {
            shows.into_iter().map(Some).collect()
        };
        for sandbox in &sandboxes {
            let make = || save_ops::reach_of(ctx, cfg, sandbox.map(|s| &s.name), &p.game, &scan);
            let reach = Reach::new(&make);
            for (i, why) in pairs::unreached(&ctx.paths, &roots, &reach, &p.game) {
                seen.entry(i).or_insert((0, why)).0 += 1;
            }
        }
        for (i, (count, why)) in seen {
            if count == sandboxes.len() {
                bad.add(format!("saves[{i}].sandbox"), why);
            }
        }
    }

    /// `confirm_needed` with the codes `self.confirm` leaves open.
    fn ask(&self, p: &Plan) -> Result<()> {
        let mut open = Vec::new();
        if p.old.as_ref().is_some_and(|o| o.appid() != p.game.appid()) {
            open.push(Confirm::NewShortcutId);
        }
        if !p.library_rw.is_empty() {
            open.push(Confirm::LibraryRw);
        }
        open.retain(|c| !self.confirm.contains(c));
        if open.is_empty() {
            return Ok(());
        }
        Err(question(&open, "", &p.library_rw))
    }

    /// Whether `sc` would show game `id` after the write: `appears_in`
    /// decides where it names the sandboxes, else the stored hidden list.
    fn would_show(&self, sc: &SandboxConfig, id: &GameId) -> bool {
        match self.appears {
            Some(list) => list.contains(&sc.name),
            None => sc.shows(id),
        }
    }

    /// The overlay sandboxes that would show `game` and run it on Steam's
    /// own Proton in the desktop's prefix.
    fn library_rw(&self, cfg: &Config, game: &Game) -> Vec<Sid> {
        if !self.origin.library_rw {
            return Vec::new();
        }
        cfg.sandboxes
            .iter()
            .filter(|sc| self.would_show(sc, &game.id))
            .filter(|sc| model::needs_library_rw(sc, game))
            .map(|sc| sc.name.clone())
            .collect()
    }

    /// The write of plan `p`, made on the config it was planned on: the
    /// entry, where it shows, the confirmed `library_rw`.
    fn apply(&self, cfg: &mut Config, p: &Plan) -> Written {
        let raw = &p.raw;
        match cfg.games.iter_mut().find(|g| Some(&g.id) == self.base) {
            Some(stored) => *stored = raw.clone(),
            None => cfg.games.push(raw.clone()),
        }
        for sc in &mut cfg.sandboxes {
            if let Some(list) = self.appears {
                show(sc, &raw.id, list.contains(&sc.name));
            }
            if p.library_rw.contains(&sc.name) {
                sc.library_rw = true;
            }
        }
        Written {
            before_art: p.before.iter().map(|b| b.art.clone()).collect(),
            games: cfg.games.clone(),
            sandboxes: cfg.sandboxes.iter().map(|s| s.name.clone()).collect(),
        }
    }
}

/// `appears_in` names known sandboxes, at least one while there are any.
fn appears_problems(cfg: &Config, list: &[Sid], bad: &mut Problems) {
    let unknown: Vec<&str> = list
        .iter()
        .filter(|n| !cfg.sandboxes.iter().any(|s| &s.name == *n))
        .map(Sid::as_str)
        .collect();
    if !unknown.is_empty() {
        bad.add("appears_in", format!("no sandbox {}", unknown.join(", ")));
    } else if list.is_empty() && !cfg.sandboxes.is_empty() {
        bad.add(
            "appears_in",
            "name at least one sandbox; remove the game instead",
        );
    }
}

/// Shows or hides `game` in `sc`; hiding clears the sandbox's autostart of
/// it: a hidden game that autostarts would start where the list hides it.
pub(super) fn show(sc: &mut SandboxConfig, game: &GameId, shown: bool) {
    if shown {
        sc.hidden_games.retain(|g| g != game);
        return;
    }
    if !sc.hidden_games.contains(game) {
        sc.hidden_games.push(game.clone());
    }
    if sc.autostart_game.as_ref() == Some(game) {
        sc.autostart_game = None;
    }
}

/// `confirm_needed` asking `codes`: the detail says what each confirms,
/// `autostart_from_name` names the game `other` that stops autostarting,
/// `sandboxes` the ones that switch to `library_rw`.
pub(super) fn question(codes: &[Confirm], other: &str, sandboxes: &[Sid]) -> Error {
    let names: Vec<&str> = sandboxes.iter().map(Sid::as_str).collect();
    let text = |c: &Confirm| match c {
        Confirm::NewShortcutId => "Steam sees a new game: play time and the Steam Input layout \
                                   start over, the Proton prefix moves along"
            .to_owned(),
        Confirm::AutostartMoves => format!("'{other}' no longer starts with the session"),
        Confirm::LibraryRw => format!(
            "the game shares the desktop's official Proton prefix: {} switch to library_rw",
            names.join(", ")
        ),
        Confirm::Other(_) => String::new(),
    };
    let detail: Vec<String> = codes
        .iter()
        .map(|c| format!("{}: {}", c.as_str(), text(c)))
        .collect();
    let mut e = Error::new(Code::ConfirmNeeded, detail.join("; ")).with(
        "confirm",
        Value::from(codes.iter().map(|c| c.as_str()).collect::<Vec<_>>()),
    );
    if codes.contains(&Confirm::LibraryRw) {
        e = e.with("sandboxes", Value::from(names));
    }
    if codes.contains(&Confirm::AutostartMoves) {
        e = e.with("autostart_from_name", other);
    }
    e
}

/// A shared umu game the save left without a pin: it runs on umu-run's
/// own Proton. Only a write that makes the entry shared reports it.
fn unpinned(before: Option<&RawGame>, raw: &RawGame) -> bool {
    let filled = before.is_none_or(|b| b.prefix_mode != PrefixMode::Shared);
    filled
        && raw.kind == GameKind::Umu
        && raw.prefix_mode == PrefixMode::Shared
        && trim_space(&raw.compat_tool).is_empty()
        && pin::wants_pin(
            raw.proton_drift_ok,
            raw.kind,
            raw.env.contains_key("PROTONPATH"),
        )
}

/// A Steam Linux Runtime as the tool (`steamlinuxruntime(_[a-z0-9]+)?`,
/// any case): it runs no Windows program.
pub(super) fn runtime_tool(raw: &RawGame) -> bool {
    let tool = trim_space(&raw.compat_tool).to_ascii_lowercase();
    match tool.strip_prefix("steamlinuxruntime") {
        Some("") => true,
        Some(rest) => rest.strip_prefix('_').is_some_and(|r| {
            !r.is_empty()
                && r.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        }),
        None => false,
    }
}

/// The request of an add as a patch on a new entry.
pub(super) fn patch_of(req: &GameNew) -> GamePatch {
    GamePatch {
        name: Some(req.name.clone()),
        kind: req.kind,
        target: Some(req.target.clone()),
        args: req.args.clone(),
        workdir: req.workdir.clone(),
        env: req.env.clone(),
        compat_tool: req.compat_tool.clone(),
        prefix_mode: req.prefix_mode,
        prefix_path: req.prefix_path.clone(),
        mounts: req.mounts.clone(),
        art: req.art.clone(),
        host_lock: req.host_lock.clone(),
        saves: req.saves.clone(),
        own_files: req.own_files.clone(),
        desktop_appid: req.desktop_appid,
        source: req.source,
        source_ref: req.source_ref.clone(),
        proton_drift_ok: req.proton_drift_ok,
        save_sync: req.save_sync,
        appears_in: req.appears_in.clone(),
        mo2_start: None,
        confirm: req.confirm.clone(),
    }
}

/// Category C in the text fields the entry rules leave to the request
/// (`RawGame::problems` covers `name` and `target`): such a character is
/// invisible in the list and in a log, and a stored config keeps loading.
pub(super) fn text_problems(p: &GamePatch) -> Problems {
    let mut bad = Problems::default();
    let mut text = |key: String, value: &str| {
        if has_category_c(value) {
            bad.add(key, CATEGORY_C);
        }
    };
    for (key, value) in [
        ("args", &p.args),
        ("workdir", &p.workdir),
        ("compat_tool", &p.compat_tool),
        ("prefix_path", &p.prefix_path),
        ("host_lock", &p.host_lock),
        ("source_ref", &p.source_ref),
        ("mo2_start", &p.mo2_start),
    ] {
        if let Some(v) = value {
            text(key.to_owned(), v);
        }
    }
    for (k, v) in p.env.iter().flatten() {
        text(format!("env.{k}"), v);
    }
    for (i, v) in p.mounts.iter().flatten().enumerate() {
        text(format!("mounts[{i}]"), v);
    }
    for (slot, v) in p.art.iter().flatten() {
        text(format!("art.{slot}"), v);
    }
    for (i, pair) in p.saves.iter().flatten().enumerate() {
        text(format!("saves[{i}].host"), &pair.host);
        text(format!("saves[{i}].sandbox"), &pair.sandbox);
    }
    for (i, v) in p.own_files.iter().flatten().enumerate() {
        text(format!("own_files[{i}]"), v);
    }
    bad
}

/// After a write: the stored pictures `before` named that no entry of
/// `games` names, and every staged upload of `game`. Logged, never
/// failing: the write is done.
pub(super) fn sweep_art(ctx: &Ctx, game: &GameId, before: &[Art], games: &[RawGame]) {
    if let Err(e) = art::sweep(ctx, before, games) {
        log::info!("{game}: stored artwork not swept, {}", e.detail);
    }
    if let Err(e) = art::discard(ctx, game) {
        log::info!("{game}: staged artwork not deleted, {}", e.detail);
    }
}
