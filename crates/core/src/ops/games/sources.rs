//! The rows of a source for a batch add (F-GAC-15) and the update of a
//! game from its source record (F-GAC-13, R-GAM-23). A source is only read
//! ([`crate::sources`]); what a row lacks there (duplicates, the overlay
//! sandboxes an in-place take-over switches, the save hint) needs the game
//! list and the sandboxes and is filled here.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use podstage_proto::api::{
    FieldChange, GameKind, GameNew, GamePatch, GameSource, NoteCode, PrefixMode, SaveCandidate,
    Side, SourceApply, SourceNote, SourceRef, SourceRow, SourceRows, SourceScan, SourceUpdate,
};
use podstage_proto::{Code, GameId, Sid};

use crate::config::{self, Config, RawGame, env_prefix_key, trim_space};
use crate::error::{Error, Result};
use crate::fsx::{self, Folder};
use crate::games::model::{self, Game, Roots};
use crate::games::places::KeptLibraries;
use crate::ops::fs as host_fs;
use crate::prefix;
use crate::run::{Caller, Ctx};
use crate::saves::candidates::{self, Place};
use crate::sources::{self, Found, Source};

use super::{confirm_codes, global, write};

mod choices;
pub(super) mod linked;

const CHANGED_AT_SOURCE: &str = crate::tr_key!(
    "the source now names {now} for {name}, the game runs in {was}; not changed here: Detach \
     copies the prefix and its saves to the shared place, or switch the prefix kind"
);
const NO_DESKTOP_PREFIX: &str = crate::tr_key!("no desktop prefix");

/// The registered source `name`; `NotFound` for another name.
pub(super) fn source(name: &str) -> Result<&'static Source> {
    sources::registry()
        .iter()
        .find(|s| s.name == name)
        .ok_or_else(|| Error::new(Code::NotFound, format!("no game source '{name}'")))
}

/// The source `name` and the folders `req.dirs` names, resolved: what
/// [`source_rows`] refuses before it reads a source.
fn scan_dirs(
    ctx: &Ctx,
    caller: &Caller,
    name: &str,
    req: &SourceScan,
) -> Result<(&'static Source, Option<Vec<PathBuf>>)> {
    let src = source(name)?;
    let dirs = match &req.dirs {
        Some(_) if !src.reads_dirs => {
            return Err(config::field("dirs", "this source reads no folders"));
        }
        Some(list) => Some(
            list.iter()
                .map(|d| host_fs::check_path(ctx, caller, d, "dirs"))
                .collect::<Result<Vec<PathBuf>>>()?,
        ),
        None => None,
    };
    Ok((src, dirs))
}

/// What [`source_rows`] refuses before its job: `NotFound` for an unknown
/// source, `Invalid` for `dirs` on a source that reads none, `Forbidden`
/// for a folder the caller may not name.
pub fn check_source_rows(ctx: &Ctx, caller: Caller, name: &str, req: &SourceScan) -> Result<()> {
    scan_dirs(ctx, &caller, name, req).map(|_| ())
}

/// The rows of source `source` for a batch add, in the source's order.
/// A source that reads folders walks `req.dirs` (each through
/// [`host_fs::check_path`]: a device only inside its browse roots, no
/// caller in a sandbox HOME) or, without them, the configured game
/// folders; another takes none (`Invalid`, field `dirs`). Beside what
/// [`sources::rows_in`] gives, each row names what it `duplicate`s (a
/// listed game or an earlier row with the same resolved start file and
/// arguments, the same source record or the same desktop shortcut; "" for
/// none, and then only it starts picked), the overlay sandboxes an
/// in-place take-over on Steam's own Proton would switch to `library_rw`
/// (`sandboxes_note`, and the row then defaults to a copy), and on a copy
/// of a desktop prefix the newest save folder in it (`save_hint`); a
/// Wine-runner row also lists every one ([`save_candidates`]). A scan row
/// whose start needs a link that is dead in a session shares its folder
/// along or says so ([`linked::share`]), and offers its other start files
/// ([`choices`]).
/// `NotFound` for an unknown source, `SourceUnreadable` for one that
/// cannot be read. Walks folders and reads databases: run it as a job.
pub fn source_rows(ctx: &Ctx, caller: Caller, name: &str, req: SourceScan) -> Result<SourceRows> {
    let (src, dirs) = scan_dirs(ctx, &caller, name, &req)?;
    let cfg = config::load(ctx)?;
    let roots = Roots::resolve(&ctx.paths);
    let mut seen = Seen::of(&cfg, &roots);
    let libs = KeptLibraries::for_call();
    let mut rows = Vec::new();
    for mut found in sources::found_in(ctx, name, dirs.as_deref())? {
        for start in &mut found.starts {
            linked::share(ctx, &caller, &cfg, &roots, &libs, start);
        }
        linked::share(ctx, &caller, &cfg, &roots, &libs, &mut found);
        let mut row = completed(&cfg, &roots, &seen, &found);
        row.start_choices = choices::of(&cfg, &roots, &seen, &found);
        seen.add(Ident::of_entry(&row.entry, &roots), &row.name);
        rows.push(row);
    }
    Ok(SourceRows {
        source: src.source,
        rows,
    })
}

/// `found`'s row with its duplicate, its `library_rw` sandboxes, the
/// default that follows from them and its save hint.
fn completed(cfg: &Config, roots: &Roots, seen: &Seen, found: &Found) -> SourceRow {
    let need = library_rw_of(cfg, roots, found);
    let mut row = found.row.clone();
    if !need.is_empty() && row.prefix == Some(PrefixMode::Desktop) {
        row.entry = entry_for(&row, None, PrefixMode::Shared);
        row.prefix = Some(PrefixMode::Shared);
    }
    row.sandboxes_note = need;
    row.save_candidates = save_candidates(roots, found);
    if row.prefix == Some(PrefixMode::Shared) {
        row.save_hint = if found.wine_runner {
            row.save_candidates.first().map(|c| c.rel.clone())
        } else {
            found
                .desktop_prefix
                .as_deref()
                .and_then(save_hint)
                .map(|(rel, _)| rel)
        };
    }
    row.duplicate = seen
        .holds(&Ident::of_entry(&row.entry, roots))
        .unwrap_or_default();
    row.default_pick = row.default_pick && row.duplicate.is_empty();
    row
}

/// `row`'s entry stored in `mode`: the desktop's prefix `desktop` only in
/// place (a copy or an own prefix names none); a Proton row on a
/// shared prefix carries the Proton it runs with as its pin.
pub(super) fn entry_for(row: &SourceRow, desktop: Option<&str>, mode: PrefixMode) -> GameNew {
    let mut e = row.entry.clone();
    if row.kind == GameKind::Native {
        return e;
    }
    e.prefix_mode = Some(mode);
    e.prefix_path = desktop
        .filter(|_| mode == PrefixMode::Desktop)
        .map(str::to_owned);
    if mode == PrefixMode::Shared
        && row.kind == GameKind::Proton
        && e.compat_tool.is_none()
        && !row.runs_with.is_empty()
    {
        e.compat_tool = Some(row.runs_with.clone());
    }
    e
}

/// The overlay sandboxes that switch to `library_rw` when `found` is added
/// in place: a take-over on Steam's own Proton
/// ([`model::needs_library_rw`]). Empty for a row without the desktop
/// choice. A new game shows in every sandbox.
pub(super) fn library_rw_of(cfg: &Config, roots: &Roots, found: &Found) -> Vec<Sid> {
    if !found.row.prefix_choices.contains(&PrefixMode::Desktop) {
        return Vec::new();
    }
    let entry = entry_for(
        &found.row,
        found.desktop_prefix.as_deref(),
        PrefixMode::Desktop,
    );
    let Ok(raw) = model::merged(cfg, None, &write::patch_of(&entry)) else {
        return Vec::new();
    };
    let Ok(game) = Game::parse(&raw, roots) else {
        return Vec::new();
    };
    cfg.sandboxes
        .iter()
        .filter(|sc| model::needs_library_rw(sc, &game))
        .map(|sc| sc.name.clone())
        .collect()
}

/// The save folders in the desktop prefix of a Wine-runner row, newest
/// first, each with its host folder and its session path; empty for every
/// other row. Read only, no link below the prefix followed.
pub(super) fn save_candidates(roots: &Roots, found: &Found) -> Vec<SaveCandidate> {
    let Some(prefix) = found
        .desktop_prefix
        .as_deref()
        .filter(|_| found.wine_runner)
    else {
        return Vec::new();
    };
    let path = wine_root(prefix);
    let Ok(root) = Folder::open_beneath(&path, &[], false) else {
        return Vec::new();
    };
    let shown = sources::home_relative(roots, &path);
    let place = Place {
        root,
        path,
        side: Side::Host,
        shown,
    };
    candidates::list(roots, &place)
}

/// The Wine prefix of desktop prefix `folder`: the folder with `drive_c`,
/// else its `pfx/`.
fn wine_root(folder: &str) -> PathBuf {
    let folder = Path::new(folder);
    if folder.join("drive_c").is_dir() {
        folder.to_path_buf()
    } else {
        folder.join("pfx")
    }
}

/// The newest save folder in desktop prefix `folder`: the path below the
/// Wine user, and the folder on the host. None for none.
pub(super) fn save_hint(folder: &str) -> Option<(String, PathBuf)> {
    let wine = wine_root(folder);
    let root = Folder::open_beneath(&wine, &[], false).ok()?;
    let first = candidates::walk(&root).into_iter().next()?;
    let host = wine
        .join("drive_c/users")
        .join(&first.user)
        .join(OsStr::new(&first.rel));
    Some((first.rel, host))
}

/// What makes two entries one game (R-GAM-24).
pub(super) struct Ident {
    /// The resolved start file and the stripped arguments: MO2 lists share
    /// their start file and differ in them.
    key: Option<(PathBuf, String)>,
    record: Option<(String, String)>,
    appid: u32,
}

impl Ident {
    fn new(
        target: &str,
        args: &str,
        source: &str,
        source_ref: &str,
        appid: u32,
        roots: &Roots,
    ) -> Ident {
        let target = trim_space(target);
        let key = (!target.is_empty()).then(|| {
            let expanded = sources::expand(roots, target);
            (
                fsx::canonicalize_lax(Path::new(&expanded)),
                trim_space(args).to_owned(),
            )
        });
        let record = (!trim_space(source_ref).is_empty())
            .then(|| (source.to_owned(), trim_space(source_ref).to_owned()));
        Ident { key, record, appid }
    }

    pub(super) fn of_raw(g: &RawGame, roots: &Roots) -> Ident {
        Ident::new(
            &g.target,
            &g.args,
            &g.source,
            &g.source_ref,
            g.desktop_appid,
            roots,
        )
    }

    pub(super) fn of_entry(e: &GameNew, roots: &Roots) -> Ident {
        Ident::new(
            &e.target,
            e.args.as_deref().unwrap_or_default(),
            e.source.map_or("manual", GameSource::as_str),
            e.source_ref.as_deref().unwrap_or_default(),
            e.desktop_appid.unwrap_or(0),
            roots,
        )
    }
}

/// What the list holds and what a listing or a batch took so far, each
/// with the name it is shown by.
#[derive(Default)]
pub(super) struct Seen {
    keys: Vec<((PathBuf, String), String)>,
    records: Vec<((String, String), String)>,
    appids: Vec<(u32, String)>,
}

impl Seen {
    pub(super) fn of(cfg: &Config, roots: &Roots) -> Seen {
        let mut seen = Seen::default();
        for g in &cfg.games {
            seen.add(Ident::of_raw(g, roots), &g.name);
        }
        seen
    }

    pub(super) fn add(&mut self, id: Ident, name: &str) {
        if let Some(key) = id.key {
            self.keys.push((key, name.to_owned()));
        }
        if let Some(record) = id.record {
            self.records.push((record, name.to_owned()));
        }
        if id.appid != 0 {
            self.appids.push((id.appid, name.to_owned()));
        }
    }

    /// The name of what `id` duplicates; None for nothing.
    pub(super) fn holds(&self, id: &Ident) -> Option<String> {
        let by_key = id
            .key
            .as_ref()
            .and_then(|k| self.keys.iter().find(|(s, _)| s == k));
        let by_record = id
            .record
            .as_ref()
            .and_then(|r| self.records.iter().find(|(s, _)| s == r));
        let by_appid = (id.appid != 0)
            .then(|| self.appids.iter().find(|(a, _)| *a == id.appid))
            .flatten();
        by_key
            .map(|(_, n)| n)
            .or(by_record.map(|(_, n)| n))
            .or(by_appid.map(|(_, n)| n))
            .cloned()
    }
}

/// The record of `raw` in its source: the source and the reference;
/// None for a game without one (manual, the scan, a source not
/// registered). A desktop-steam entry without a record names its
/// shortcut by `desktop_appid`.
fn record_of(raw: &RawGame) -> Option<(&'static Source, SourceRef)> {
    let src = sources::registry().iter().find(|s| s.name == raw.source)?;
    if src.reads_dirs {
        return None;
    }
    let key = match trim_space(&raw.source_ref) {
        "" if src.source == GameSource::DesktopSteam && raw.desktop_appid != 0 => {
            raw.desktop_appid.to_string()
        }
        "" => return None,
        key => key.to_owned(),
    };
    Some((
        src,
        SourceRef {
            key: Some(key),
            folder: None,
            target: None,
        },
    ))
}

/// What [`update_from_source`] refuses before it reads the source:
/// `NotFound` for the game, `NoSource` for a game without a source record.
pub fn check_update_from_source(ctx: &Ctx, _caller: Caller, game: &GameId) -> Result<()> {
    let cfg = config::load(ctx)?;
    let raw = global(&cfg, game)?;
    record_of(raw).map(|_| ()).ok_or_else(|| no_source(raw))
}

fn no_source(raw: &RawGame) -> Error {
    Error::new(
        Code::NoSource,
        format!("{} has no source record to read again", raw.name),
    )
}

/// What the source of game `game` holds now (its record read again)
/// against the entry, over `target`, `args`, `workdir`, `compat_tool` and
/// `env` (R-GAM-23). Never a prefix field, the prefix kind or a prefix key
/// of `env` (the kind's prefix variable, `STEAM_COMPAT_*`): those stay as
/// the entry has them. For a game in the desktop's prefix another
/// desktop prefix at the source, or none, is `prefix_note`
/// (`prefix_changed_at_source`), never applied: applied, a prefix the
/// source stops naming would run the game on an empty one past Detach's
/// copy and vault merge, its saves left behind, silently. A source that
/// names no tool keeps the pin unless the game runs in place. `apply`
/// writes the changes through [`super::save`]'s rules (its `confirm` as
/// there), the source's fields host-made: the device bound does not
/// judge them; `applied` is false without changes. The source is
/// only read.
///
/// Refused: those of [`check_update_from_source`]; `SourceGone` when the
/// record is gone; `SourceUnreadable` when the source cannot be read or
/// reads the record as a row it cannot add (blocked), never read as gone
/// or as emptied fields; `MoveUnfinished` for `apply` while a prefix
/// change of the game stopped half way.
pub fn update_from_source(
    ctx: &Ctx,
    caller: Caller,
    game: &GameId,
    apply: Option<SourceApply>,
) -> Result<SourceUpdate> {
    let texts = apply.as_ref().and_then(|a| a.confirm.clone());
    confirm_codes(texts.as_deref().unwrap_or_default())?;
    let cfg = config::load(ctx)?;
    let raw = global(&cfg, game)?.clone();
    let (src, r) = record_of(&raw).ok_or_else(|| no_source(&raw))?;
    let found = match sources::find(ctx, src.name, &r) {
        Ok(Some(found)) => found,
        Ok(None) => {
            return Err(Error::new(
                Code::SourceGone,
                format!("not found in {} any more", src.name),
            ));
        }
        Err(e) if e.code == Code::NoAnswer => {
            return Err(Error::new(Code::SourceUnreadable, e.detail));
        }
        Err(e) => return Err(e),
    };
    if !found.row.blocked.is_empty() {
        // Its entry holds a name only: diffed, every field would read as
        // emptied at the source.
        return Err(Error::new(
            Code::SourceUnreadable,
            format!("{}: {}", raw.name, found.row.blocked),
        ));
    }
    let roots = Roots::resolve(&ctx.paths);
    let (changes, patch) = diff(&raw, &found.row.entry, &roots);
    let prefix_note = note(&raw, &found, &roots);
    let applied = apply.is_some() && !changes.is_empty();
    let mut new_shortcut_id = false;
    if applied {
        let parsed = Game::parse(&raw, &roots)?;
        if let Some(why) = prefix::left_out(ctx, &parsed) {
            return Err(Error::new(
                Code::MoveUnfinished,
                format!("{}: {why}; nothing applied", raw.name),
            ));
        }
        let patch = GamePatch {
            confirm: texts,
            ..patch
        };
        // The fields come from the source's record: host-made.
        let origin = write::Origin {
            library_rw: true,
            host_made: true,
        };
        new_shortcut_id = super::save_with(ctx, caller, game, patch, origin)?.new_shortcut_id;
    }
    Ok(SourceUpdate {
        source: src.source,
        changes,
        prefix_note,
        applied,
        new_shortcut_id,
    })
}

/// `key` of `env` picks a prefix for a game of `kind`.
fn prefix_key(kind: config::GameKind, key: &str) -> bool {
    Some(key) == env_prefix_key(kind) || key.starts_with("STEAM_COMPAT_")
}

/// The changes of `new` against `raw` and the patch that applies them.
fn diff(raw: &RawGame, new: &GameNew, roots: &Roots) -> (Vec<FieldChange>, GamePatch) {
    let in_place = raw.prefix_mode == config::PrefixMode::Desktop;
    let mut changes = Vec::new();
    let mut patch = GamePatch::default();
    let same_path = |a: &str, b: &str| {
        a == b || (!a.is_empty() && sources::expand(roots, a) == sources::expand(roots, b))
    };
    let mut change = |field: &str, old: &str, now: &str| {
        changes.push(FieldChange {
            field: field.to_owned(),
            old: old.to_owned(),
            new: now.to_owned(),
        });
    };
    if !same_path(&raw.target, &new.target) {
        change("target", &raw.target, &new.target);
        patch.target = Some(new.target.clone());
    }
    let args = new.args.clone().unwrap_or_default();
    if raw.args != args {
        change("args", &raw.args, &args);
        patch.args = Some(args);
    }
    let workdir = new.workdir.clone().unwrap_or_default();
    if !same_path(&raw.workdir, &workdir) {
        change("workdir", &raw.workdir, &workdir);
        patch.workdir = Some(workdir);
    }
    let tool = new.compat_tool.clone().unwrap_or_default();
    // The source sets none: the game keeps its pin, unless it runs in place
    // where the desktop's choice is the game's.
    if raw.compat_tool != tool && (in_place || !tool.is_empty()) {
        change("compat_tool", &raw.compat_tool, &tool);
        patch.compat_tool = Some(tool);
    }
    let mut env: BTreeMap<String, String> = new
        .env
        .clone()
        .unwrap_or_default()
        .into_iter()
        .filter(|(k, _)| !prefix_key(raw.kind, k))
        .collect();
    env.extend(
        raw.env
            .iter()
            .filter(|(k, _)| prefix_key(raw.kind, k))
            .map(|(k, v)| (k.clone(), v.clone())),
    );
    if raw.env != env {
        change("env", &env_text(&raw.env), &env_text(&env));
        patch.env = Some(env);
    }
    (changes, patch)
}

/// `env` as sorted `K=V` lines.
fn env_text(env: &BTreeMap<String, String>) -> String {
    env.iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The note of a game in the desktop's prefix whose source now names
/// another desktop prefix, or none, or another prefix key in env; None
/// for a game that left the desktop's prefix (it ignores the source's).
fn note(raw: &RawGame, found: &Found, roots: &Roots) -> Option<SourceNote> {
    if raw.prefix_mode != config::PrefixMode::Desktop {
        return None;
    }
    let was = sources::expand(roots, trim_space(&raw.prefix_path));
    let same_prefix = found
        .desktop_prefix
        .as_deref()
        .is_some_and(|now| fsx::fold(Path::new(now)) == fsx::fold(Path::new(&was)));
    let named = found.row.entry.env.clone().unwrap_or_default();
    let keys_moved = named
        .iter()
        .filter(|(k, _)| prefix_key(raw.kind, k))
        .any(|(k, v)| raw.env.get(k) != Some(v));
    if same_prefix && !keys_moved {
        return None;
    }
    let mut note = sources::note(
        CHANGED_AT_SOURCE,
        &[
            ("name", &raw.name),
            ("was", &sources::home_relative(roots, Path::new(&was))),
        ],
    );
    match found.desktop_prefix.as_deref() {
        Some(p) => {
            let now = sources::home_relative(roots, Path::new(p));
            note.params.insert("now".to_owned(), now);
        }
        None => note = sources::within(note, "now", sources::plain(NO_DESKTOP_PREFIX)),
    }
    Some(SourceNote {
        code: NoteCode::PrefixChangedAtSource,
        detail: sources::english(&note),
        note,
    })
}
