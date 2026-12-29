//! A switch's journal `switch.json`, the finished journals in `journals/`
//! and the sets other readers take from them.
//!
//! Reading checks the shape, the game, the stamp and the parts of every
//! path (journal rule, Checks); the rows are compared at use
//! ([`super::rows`]). A `switch.json` that is not finished leaves its game
//! out of every start and refuses every other change of it until the same
//! switch, run again, finishes it; a finished journal that does not read
//! proves nothing and leaves nobody out.
//!
//! The readers that only protect ([`taken`], [`kept`]) read every file
//! entry by entry as JSON values, a refused journal included: an entry
//! that fails its row never frees a folder. A file that gives no entry
//! (no JSON, another shape, over its size limit, refused by the opening
//! rule) protects nothing and is logged.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;

use podstage_proto::GameId;
use podstage_proto::session_files::limits::{
    BACKUPS_FILE_BYTES, JOURNAL_FILE_BYTES, SWITCH_FILE_BYTES,
};
use podstage_proto::session_files::paths::{BACKUPS, SWITCH};
use podstage_proto::session_files::{JournalOp, JournalStep, SwitchFile, is_stamp};
use serde_json::{Map, Value};

use super::folders::clean_path;
use super::gamedir::{GameDir, Got, read_in};
use crate::error::Result;
use crate::fsx::Folder;
use crate::games::model::{Game, PrefixMode};
use crate::run::Ctx;

mod stopped;

pub use stopped::{detach_open, left_out, unfinished_naming};

/// Why a game whose change stopped half way is left out.
pub(crate) const CHANGE_STOPPED: &str = "the prefix change stopped; run it again";

/// How `switch.json` reads.
#[derive(Debug)]
pub(crate) enum Loaded {
    None,
    Usable(Box<SwitchFile>),
    /// The file exists and cannot be used: why, naming the first field.
    Unusable(String),
}

/// `switch.json` of the game folder `dir`.
pub(crate) fn load(dir: &GameDir, game: &GameId) -> Loaded {
    match dir.read(SWITCH, SWITCH_FILE_BYTES) {
        Got::Missing => Loaded::None,
        Got::Refused(why) => Loaded::Unusable(why),
        Got::Bytes(bytes) => match parse(&bytes, game) {
            Ok(j) => Loaded::Usable(Box::new(j)),
            Err(why) => Loaded::Unusable(why),
        },
    }
}

/// A journal's bytes, checked as the journal rule's Checks say: the
/// shape the reference checked, the game, the stamp, and no path with an
/// empty, `.` or `..` part. Why it cannot be used otherwise.
pub(crate) fn parse(bytes: &[u8], game: &GameId) -> std::result::Result<SwitchFile, String> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| "is not valid JSON".to_owned())?;
    let Value::Object(map) = &value else {
        return Err("is not a JSON object".into());
    };
    shape(map)?;
    let g = map.get("game").and_then(Value::as_str).unwrap_or_default();
    if g != game.as_str() {
        return Err(format!("names the game {g:?}, not {game}"));
    }
    let stamp = map.get("stamp").and_then(Value::as_str).unwrap_or_default();
    if !is_stamp(stamp) {
        return Err("has no valid 'stamp'".into());
    }
    paths(map)?;
    // Read again from the bytes: through a JSON value the maps lose the
    // order they were written in.
    serde_json::from_slice(bytes).map_err(|e| format!("does not read ({e})"))
}

const OPS: [&str; 4] = ["to_shared", "detach", "to_parallel", "carry"];
const STEPS: [&str; 7] = ["move", "vault", "pin", "backups", "own", "commit", "done"];
const TEXT_KEYS: [&str; 5] = ["op", "game", "step", "stamp", "kind"];
const MOVE_TEXT: [&str; 7] = [
    "sandbox",
    "source",
    "method",
    "replaced",
    "vault_replaced",
    "new_root",
    "pin",
];
const MOVE_MAPS: [&str; 3] = ["others", "vaults", "roots"];

fn texts(v: Option<&Value>) -> bool {
    v.and_then(Value::as_object)
        .is_some_and(|m| m.values().all(Value::is_string))
}

/// The reference's shape check (journal.py:56-108).
fn shape(m: &Map<String, Value>) -> std::result::Result<(), String> {
    let op = match m.get("op") {
        Some(Value::String(op)) => op.as_str(),
        _ => return Err("has no valid 'op'".into()),
    };
    if !OPS.contains(&op) {
        return Err(format!("names no change podstage knows ({op:?})"));
    }
    let moves = op == "to_shared" || op == "detach";
    for key in TEXT_KEYS.iter().chain(MOVE_TEXT.iter()) {
        let need = TEXT_KEYS.contains(key) || moves;
        if (need || m.contains_key(*key)) && !m.get(*key).is_some_and(Value::is_string) {
            return Err(format!("has no valid {key:?}"));
        }
    }
    for key in MOVE_MAPS {
        if (moves || m.contains_key(key)) && !texts(m.get(key)) {
            return Err(format!("has no valid {key:?}"));
        }
    }
    let step = m.get("step").and_then(Value::as_str).unwrap_or_default();
    if !STEPS.contains(&step) {
        return Err(format!("names no step podstage knows ({step:?})"));
    }
    if let Some(method) = m.get("method").and_then(Value::as_str)
        && !["rename", "copy", "empty"].contains(&method)
    {
        return Err(format!("names no method podstage knows ({method:?})"));
    }
    let keys = |k: &str| -> BTreeSet<String> {
        m.get(k)
            .and_then(Value::as_object)
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default()
    };
    if !keys("vaults").is_subset(&keys("roots")) {
        return Err("has a vault without its old prefix path".into());
    }
    if m.get("state_from").is_some_and(|v| !v.is_string()) {
        return Err("has no valid 'state_from'".into());
    }
    if op == "detach" {
        let own_ok = m.get("own").and_then(Value::as_array).is_some_and(|own| {
            own.iter().all(|x| {
                x.as_array()
                    .is_some_and(|p| p.len() == 2 && p.iter().all(Value::is_string))
            })
        });
        if !own_ok {
            return Err("has no valid 'own'".into());
        }
        let files_ok = m
            .get("own_files")
            .and_then(Value::as_array)
            .is_some_and(|f| f.iter().all(Value::is_string));
        if !files_ok {
            return Err("has no valid 'own_files'".into());
        }
    }
    for key in ["kept", "kept_why"] {
        if m.contains_key(key) && !texts(m.get(key)) {
            return Err(format!("has no valid {key:?}"));
        }
    }
    if (op == "to_parallel" || op == "carry" || m.contains_key("aside")) && !texts(m.get("aside")) {
        return Err("has no valid 'aside'".into());
    }
    if op == "carry" && step != "done" {
        return Err("holds a carry that did not finish".into());
    }
    if op == "to_parallel"
        && m.get("save_sync")
            .is_some_and(|v| !v.is_boolean() && !v.is_null())
    {
        return Err("has no valid 'save_sync'".into());
    }
    if op == "to_parallel" {
        let method = m.get("method").and_then(Value::as_str).unwrap_or("empty");
        if method != "empty" {
            return Err(format!(
                "names a move in a change that moves none ({method:?})"
            ));
        }
    }
    Ok(())
}

/// Every path value: refused with an empty, `.` or `..` part.
fn paths(m: &Map<String, Value>) -> std::result::Result<(), String> {
    let bad = |key: &str, text: &str| -> std::result::Result<(), String> {
        if text.is_empty() || clean_path(text) {
            Ok(())
        } else {
            Err(format!(
                "has no valid {key:?}: a path with an empty, '.' or '..' part"
            ))
        }
    };
    for key in ["source", "replaced", "vault_replaced", "new_root", "busy"] {
        if let Some(text) = m.get(key).and_then(Value::as_str) {
            bad(key, text)?;
        }
    }
    if let Some(pin) = m.get("pin").and_then(Value::as_str)
        && pin.starts_with('/')
    {
        bad("pin", pin)?;
    }
    for key in ["others", "kept", "vaults", "roots"] {
        for v in m
            .get(key)
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|o| o.values())
        {
            bad(key, v.as_str().unwrap_or_default())?;
        }
    }
    for (k, v) in m
        .get("aside")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        bad("aside", k)?;
        bad("aside", v.as_str().unwrap_or_default())?;
    }
    for pair in m.get("own").and_then(Value::as_array).into_iter().flatten() {
        for v in pair.as_array().into_iter().flatten() {
            bad("own", v.as_str().unwrap_or_default())?;
        }
    }
    if let Some(dest) = m
        .get("copier")
        .and_then(|c| c.get("dest"))
        .and_then(Value::as_str)
    {
        bad("copier", dest)?;
    }
    Ok(())
}

/// The config already holds the change of `j` (a run killed after its
/// config write): to_parallel runs per sandbox, the others on the shared
/// prefix.
pub(crate) fn committed(j: &SwitchFile, game: &Game) -> bool {
    let mode = game.prefix().mode();
    match j.op {
        JournalOp::ToParallel => mode == PrefixMode::Parallel,
        _ => mode == PrefixMode::Shared,
    }
}

/// Finished: at done, or at commit with the change in the config.
pub(crate) fn finished(j: &SwitchFile, game: &Game) -> bool {
    j.step == JournalStep::Done || (j.step == JournalStep::Commit && committed(j, game))
}

/// Writes `switch.json`.
pub(crate) fn write(dir: &GameDir, j: &SwitchFile) -> Result<()> {
    dir.write(SWITCH, &super::json(j)?)
}

/// Starts a new change: a finished `switch.json` first moves into the
/// history under a free numbered name (overwritten, the folders it kept
/// would lose their proof), then the new one is written. The caller
/// refused an unfinished or unusable one before.
pub(crate) fn begin(dir: &GameDir, game: &Game, j: &SwitchFile) -> Result<()> {
    if let Loaded::Usable(old) = load(dir, &game.id) {
        let journals = dir.journals(true)?.ok_or_else(|| missing(dir))?;
        let name = free_name(&journals, &old)?;
        dir.folder()
            .rename(OsStr::new(SWITCH), &journals, OsStr::new(&name))
            .map_err(|e| crate::error::Error::io("rename", &dir.path().join(SWITCH), &e))?;
        journals
            .sync()
            .map_err(|e| crate::error::Error::io("sync", &dir.path(), &e))?;
    }
    write(dir, j)
}

/// Writes finished journal `j` straight into the history (a carry's).
pub(crate) fn archive(dir: &GameDir, j: &SwitchFile) -> Result<String> {
    let journals = dir.journals(true)?.ok_or_else(|| missing(dir))?;
    let name = free_name(&journals, j)?;
    super::gamedir::write_in(&journals, &name, &super::json(j)?)
        .map_err(|e| crate::error::Error::io("write", &dir.path().join(&name), &e))?;
    Ok(name)
}

fn missing(dir: &GameDir) -> crate::error::Error {
    crate::error::Error::new(
        podstage_proto::Code::Internal,
        format!("{} has no journals folder", dir.path().display()),
    )
}

/// `NNNN-<stamp>-<op>.json`, the first free number from the count of
/// journals: sorted by name is the order they ran in.
fn free_name(journals: &Folder, j: &SwitchFile) -> Result<String> {
    let names = journals
        .names()
        .map_err(|e| crate::error::Error::new(podstage_proto::Code::Internal, e.to_string()))?;
    let mut n = names
        .iter()
        .filter(|x| x.to_string_lossy().ends_with(".json"))
        .count();
    loop {
        let name = format!("{n:04}-{}-{}.json", j.stamp, j.op.as_str());
        if !names.iter().any(|x| x == OsStr::new(&name)) {
            return Ok(name);
        }
        n += 1;
    }
}

/// The finished journals of the game folder, oldest first, each as read:
/// one that does not read is skipped with a log line (it proves nothing).
pub(crate) fn history(dir: &GameDir, game: &GameId) -> Vec<SwitchFile> {
    let mut out = Vec::new();
    for (name, value) in history_values(dir) {
        let bytes = match value {
            Some(bytes) => bytes,
            None => continue,
        };
        match parse(&bytes, game) {
            Ok(j) => out.push(j),
            Err(why) => log::warn!(
                "{}/journals/{name} {why}; it proves nothing",
                dir.path().display()
            ),
        }
    }
    out
}

/// The files of `journals/` by name, sorted, each with its bytes (None:
/// refused by the opening rule or over its limit, logged).
fn history_values(dir: &GameDir) -> Vec<(String, Option<Vec<u8>>)> {
    let Ok(Some(journals)) = dir.journals(false) else {
        return Vec::new();
    };
    let mut names: Vec<String> = journals
        .names()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|n| n.into_string().ok())
        .filter(|n| n.ends_with(".json"))
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let got = match read_in(&journals, &name, JOURNAL_FILE_BYTES) {
                Got::Bytes(b) => Some(b),
                Got::Missing => None,
                Got::Refused(why) => {
                    log::warn!(
                        "{}/journals/{name} {why}; it protects nothing",
                        dir.path().display()
                    );
                    None
                }
            };
            (name, got)
        })
        .collect()
}

/// Every journal of the game folder as JSON values, refused ones
/// included, for the readers that only protect.
fn journal_values(dir: &GameDir) -> Vec<Map<String, Value>> {
    let mut files: Vec<Vec<u8>> = history_values(dir)
        .into_iter()
        .filter_map(|(_, b)| b)
        .collect();
    match dir.read(SWITCH, SWITCH_FILE_BYTES) {
        Got::Bytes(b) => files.push(b),
        Got::Refused(why) => log::warn!(
            "{}/{SWITCH} {why}; it protects nothing",
            dir.path().display()
        ),
        Got::Missing => {}
    }
    files
        .into_iter()
        .filter_map(|b| match serde_json::from_slice::<Value>(&b) {
            Ok(Value::Object(m)) => Some(m),
            _ => {
                log::warn!(
                    "a journal of {} gives no entry; it protects nothing",
                    dir.path().display()
                );
                None
            }
        })
        .collect()
}

/// Every `path` text of the game folder's `backups.json`.
pub(crate) fn backup_paths(dir: &GameDir) -> Vec<String> {
    match dir.read(BACKUPS, BACKUPS_FILE_BYTES) {
        Got::Bytes(b) => match serde_json::from_slice::<Value>(&b) {
            Ok(Value::Array(items)) => items
                .iter()
                .filter_map(|e| e.get("path").and_then(Value::as_str).map(str::to_owned))
                .collect(),
            _ => {
                log::warn!(
                    "{}/{BACKUPS} gives no entry; it protects nothing",
                    dir.path().display()
                );
                Vec::new()
            }
        },
        Got::Refused(why) => {
            log::warn!(
                "{}/{BACKUPS} {why}; it protects nothing",
                dir.path().display()
            );
            Vec::new()
        }
        Got::Missing => Vec::new(),
    }
}

/// The game folders in `DATA_DIR/games` by id.
fn game_dirs(ctx: &Ctx) -> Vec<(GameId, GameDir)> {
    let Ok(games) = Folder::open_beneath(&super::games_dir(ctx), &[], false) else {
        return Vec::new();
    };
    let mut ids: Vec<GameId> = games
        .names()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|n| n.into_string().ok())
        .filter_map(|n| GameId::parse(&n).ok())
        .collect();
    ids.sort();
    ids.into_iter()
        .filter_map(|id| match GameDir::open(ctx, &id, false) {
            Ok(Some(dir)) => Some((id, dir)),
            _ => None,
        })
        .collect()
}

/// The taken set: every path of every other game's `backups.json`, and
/// the `source` and every value of `others` of its journals, as text.
pub(crate) fn taken(ctx: &Ctx, except: &GameId) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (id, dir) in game_dirs(ctx) {
        if &id == except {
            continue;
        }
        out.extend(backup_paths(&dir));
        for m in journal_values(&dir) {
            if let Some(s) = m
                .get("source")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                out.insert(s.to_owned());
            }
            out.extend(map_texts(&m, "others"));
        }
    }
    out
}

/// The kept set: every value of `kept` of every game's journals, with
/// its reason (`kept_why` of the same key, the first umu reason when
/// none or another text).
pub(crate) fn kept(ctx: &Ctx) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (_, dir) in game_dirs(ctx) {
        for m in journal_values(&dir) {
            let why = m.get("kept_why").and_then(Value::as_object);
            for (k, v) in m
                .get("kept")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                if let Some(path) = v.as_str() {
                    let reason = why
                        .and_then(|w| w.get(k))
                        .and_then(Value::as_str)
                        .filter(|r| *r == super::backups::KEPT_UMU)
                        .unwrap_or(super::backups::SHARED_UMU);
                    out.insert(path.to_owned(), reason.to_owned());
                }
            }
        }
    }
    out
}

fn map_texts(m: &Map<String, Value>, key: &str) -> Vec<String> {
    m.get(key)
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|o| o.values())
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
