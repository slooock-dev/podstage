//! The sandbox Steam, Big Picture only (F-GAM-08, F-GAM-11, R-GAM-20):
//! [`sync`] writes the games as `shortcuts.vdf` entries tagged `podstage`,
//! their grid art and compat tool mappings, and keeps the own-prefix
//! stamps [`own_prefix_used`] compares against. It runs only while the
//! sandbox Steam is down: Steam rewrites `shortcuts.vdf` from memory on
//! exit and would drop the change silently.
//!
//! The account's `config` folder and the stamp file are reached beneath
//! the HOME with no link followed: a session writes there, and a link it
//! left would point a write or a removal elsewhere.

mod grid;
mod stamps;
mod written;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use podstage_proto::Code;

use super::carry::STEAM_DIR;
use crate::config::{self, SANDBOX_HOME};
use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind as Entry};
use crate::games::art;
use crate::games::model::{Game, Kind, stub_path};
use crate::run::Ctx;
use crate::sandbox::compat;
use crate::saves::text::py_repr;
use crate::sources::proton;
use crate::steam::binvdf::{self, BinDoc, Field, Value};
use crate::steam::{login, procs};
use grid::{GRID, Grid};
pub use stamps::own_prefix_used;
use stamps::stamp_own_prefixes;

/// The tag a shortcut of this program carries; an entry without it is
/// another tool's and stays as it is.
pub const TAG: &str = "podstage";

const SHORTCUTS: &str = "shortcuts.vdf";
/// Largest `shortcuts.vdf` read; a larger one is left as it is.
const MAX_SHORTCUTS_BYTES: u64 = 64 << 20;

/// Fields Steam writes into every shortcut, set where an entry lacks them.
fn defaults() -> [(&'static str, Value); 11] {
    let s = |v: &str| Value::Str(v.as_bytes().to_vec());
    [
        ("ShortcutPath", s("")),
        ("IsHidden", Value::Int32(0)),
        ("AllowDesktopConfig", Value::Int32(1)),
        ("AllowOverlay", Value::Int32(1)),
        ("openvr", Value::Int32(0)),
        ("Devkit", Value::Int32(0)),
        ("DevkitGameID", s("")),
        ("DevkitOverrideAppID", Value::Int32(0)),
        ("LastPlayTime", Value::Int32(0)),
        ("FlatpakAppID", s("")),
        ("sortas", s("")),
    ]
}

/// What [`sync`] did; `skipped` names why nothing was written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncResult {
    pub skipped: String,
    pub added: Vec<String>,
    pub updated: Vec<String>,
    pub removed: Vec<String>,
    pub problems: Vec<String>,
}

/// Writes `kept` into the sandbox Steam at `home`. The caller holds the
/// sandbox's session lock and no session of it runs; a Steam of this HOME
/// on the host (or one that cannot be told apart) refuses with
/// `Code::SandboxSteamOpen`. A game whose shortcut would hold a NUL byte
/// refuses with `Code::Invalid` before anything is written: Steam reads no
/// shortcut from such a file and rewrites it without the other tools'
/// entries.
///
/// Shortcuts without the tag stay as they are, in their order, first;
/// tagged ones are replaced by `kept`, which follow them, Steam's own
/// fields of an entry kept. Art and compat mappings of a dropped shortcut
/// go with it. Without a Steam login there is no user to write for, and a
/// `shortcuts.vdf` that does not parse stays as it is: nothing is written
/// (`skipped`). An unpinned proton game maps to [`proton::default_tool`],
/// the tool a start without Steam runs, when its shortcut has no mapping,
/// one naming a tool the sandbox cannot run, or the one the last sync
/// wrote (without a record: the default itself): any other was picked in the sandbox Steam and stays. Steam maps tool names only: a
/// proton game with an absolute `compat_tool` gets no mapping, one line in
/// `problems`; any other game drops its mapping. Art is read through
/// `art::copy` within the fence of the stored config (its sandbox HOMEs):
/// a config that cannot be loaded refuses the sync before anything is
/// written.
pub fn sync(ctx: &Ctx, home: &Path, kept: &[&Game]) -> Result<SyncResult> {
    if procs::sandbox_steam_open(ctx, home).possible() {
        return Err(Error::new(
            Code::SandboxSteamOpen,
            format!(
                "the Steam of the sandbox at {} is open or cannot be told apart; close it first",
                home.display()
            ),
        ));
    }
    for g in kept {
        refuse_nul(g)?;
    }
    let fence = art::copy::fence(ctx, &config::load(ctx)?);
    let mut res = SyncResult::default();
    let user = match active_userdata(home) {
        Ok(user) => user,
        Err(why) => {
            res.skipped = why;
            return Ok(res);
        }
    };
    let user_rel = format!("{STEAM_DIR}/userdata/{user}");
    let cfg_path = home.join(&user_rel).join("config");
    let path = cfg_path.join(SHORTCUTS);
    let parts: Vec<&OsStr> = Path::new(&user_rel)
        .iter()
        .chain([OsStr::new("config")])
        .collect();
    let cfg =
        Folder::open_beneath(home, &parts, true).map_err(|e| Error::io("open", &cfg_path, &e))?;
    let before = match cfg.read_regular(OsStr::new(SHORTCUTS), MAX_SHORTCUTS_BYTES) {
        Ok(bytes) => bytes,
        Err(e) => {
            res.skipped = format!("{} is unreadable ({e}); left as it is", path.display());
            return Ok(res);
        }
    };
    let doc = match before.as_deref().map(binvdf::parse) {
        None => BinDoc { root: Vec::new() },
        Some(Ok(doc)) => doc,
        Some(Err(e)) => {
            res.skipped = format!(
                "{} is unreadable ({}); left as it is",
                path.display(),
                e.detail
            );
            return Ok(res);
        }
    };
    stamp_own_prefixes(ctx, home, kept)?;

    let entries: Vec<Value> = match last(&doc.root, "shortcuts") {
        Some(Value::Map(fields)) => fields.iter().map(|f| f.value.clone()).collect(),
        _ => Vec::new(),
    };
    let mut foreign = Vec::new();
    let mut old: Vec<(Option<u32>, Vec<Field>)> = Vec::new();
    for value in entries {
        match &value {
            Value::Map(fields) if is_ours(fields) => {
                let entry = collapse(fields);
                let appid = match last(&entry, "appid") {
                    Some(Value::Int32(appid)) => Some(*appid),
                    _ => None,
                };
                insert(&mut old, appid, entry);
            }
            _ => foreign.push(value),
        }
    }

    let mut grid = Grid::open(&cfg, &cfg_path)?;
    let mut new: Vec<(Option<u32>, Vec<Field>)> = Vec::new();
    for g in kept {
        let appid = g.appid();
        let icon_name = grid.sync(Some(g), appid, &fence, &mut res.problems)?;
        let icon = if icon_name.is_empty() {
            String::new()
        } else {
            format!("{SANDBOX_HOME}/{user_rel}/config/{GRID}/{icon_name}")
        };
        let prior = old.iter().find(|(k, _)| *k == Some(appid)).map(|(_, e)| e);
        let entry = shortcut(g, prior, &icon);
        match prior {
            None => res.added.push(g.name.clone()),
            Some(prior) if !same(prior, &entry) => res.updated.push(g.name.clone()),
            Some(_) => {}
        }
        insert(&mut new, Some(appid), entry);
    }
    for (appid, entry) in &old {
        if new.iter().any(|(k, _)| k == appid) {
            continue;
        }
        if let Some(appid) = appid {
            grid.sync(None, *appid, &fence, &mut res.problems)?;
        }
        res.removed.push(match last(entry, "appname") {
            Some(Value::Str(name)) => String::from_utf8_lossy(name).into_owned(),
            _ => appid.map_or_else(|| "None".to_owned(), |a| a.to_string()),
        });
    }

    let list: Vec<Field> = foreign
        .into_iter()
        .chain(new.iter().map(|(_, e)| Value::Map(e.clone())))
        .enumerate()
        .map(|(i, value)| Field {
            key: i.to_string().into_bytes(),
            value,
        })
        .collect();
    let out = BinDoc {
        root: vec![Field {
            key: b"shortcuts".to_vec(),
            value: Value::Map(list),
        }],
    }
    .to_bytes()?;
    if before.as_deref() != Some(&out) {
        cfg.write_atomic(OsStr::new(SHORTCUTS), 0o644, |f| f.write_all(&out))
            .map_err(|e| Error::io("write", &path, &e))?;
    }

    map_tools(ctx, home, kept, &old, &new, &mut res)?;
    Ok(res)
}

/// The compat tool mappings of `kept`, the mappings of every other
/// shortcut of this program dropped, and a line per tool the sandbox
/// lacks.
fn map_tools(
    ctx: &Ctx,
    home: &Path,
    kept: &[&Game],
    old: &[(Option<u32>, Vec<Field>)],
    new: &[(Option<u32>, Vec<Field>)],
    res: &mut SyncResult,
) -> Result<()> {
    let mapped = compat::mapped_tools(home)?;
    let usable = compat::usable_tools(home)?;
    let written = written::read(home);
    // Unpinned games whose own mapping stays: neither written nor dropped.
    let mut chosen: BTreeSet<u32> = BTreeSet::new();
    let mut default: Option<String> = None;
    let mut wanted: BTreeMap<u32, String> = BTreeMap::new();
    for g in kept.iter().filter(|g| g.kind == Kind::Proton) {
        let tool = g.compat_tool.as_str();
        if tool.starts_with('/') {
            res.problems.push(format!(
                "{}: Steam maps no absolute Proton path ({tool}); Big Picture runs it on \
                 Steam's default tool",
                g.name
            ));
            continue;
        }
        let tool = if tool.is_empty() {
            let default = match &default {
                Some(d) => d.clone(),
                None => default.insert(proton::default_tool(ctx, home)?).clone(),
            };
            // Without a record, a mapping equal to the one this sync would
            // write counts as the sync's own: every entry an earlier
            // version wrote would otherwise stay on its tool for good.
            let last = match &written {
                Some(w) => w.get(&g.appid()),
                None => Some(&default),
            };
            let picked = mapped.get(&g.appid()).is_some_and(|t| {
                !t.is_empty() && compat::tool_usable(t, &usable) && last != Some(t)
            });
            if picked {
                chosen.insert(g.appid());
                continue;
            }
            default
        } else {
            tool.to_owned()
        };
        wanted.insert(g.appid(), tool);
    }
    let drop: BTreeSet<u32> = old
        .iter()
        .chain(new)
        .filter_map(|(k, _)| *k)
        .filter(|k| !wanted.contains_key(k) && !chosen.contains(k))
        .collect();
    compat::set_mappings(home, &wanted, &drop)?;
    // After the mapping: a record of a write that failed would read the
    // older mapping as picked. A picked one leaves the record, so it stays
    // picked whatever the default becomes.
    written::write(home, written.as_ref(), &wanted)?;
    for g in kept {
        if let Some(tool) = wanted.get(&g.appid())
            && !tool.is_empty()
            && !compat::tool_usable(tool, &usable)
        {
            res.problems.push(format!(
                "{}: compat tool {} is not in the sandbox, Steam falls back to running the exe",
                g.id,
                py_repr(tool)
            ));
        }
    }
    Ok(())
}

/// `LaunchOptions` of a proton shortcut: the stub, then Steam's chain and
/// the game's arguments. No environment before the stub: env and prefix
/// come from the manifest. "" for other kinds.
pub fn launch_options(g: &Game) -> String {
    if g.kind != Kind::Proton {
        return String::new();
    }
    let mut parts = vec![
        format!("'{}'", stub_path(&g.id).display()),
        "--".to_owned(),
        "%command%".to_owned(),
    ];
    if !g.args.is_empty() {
        parts.push(g.args.clone());
    }
    parts.join(" ")
}

/// The game's working directory: `workdir`, else the target's folder,
/// else the session HOME for a target without a folder.
pub(crate) fn workdir(g: &Game) -> String {
    if let Some(w) = &g.workdir {
        return w.clone();
    }
    if !g.target.contains('/') {
        return SANDBOX_HOME.to_owned();
    }
    let parts: Vec<Component> = Path::new(&g.target).components().collect();
    let parent: PathBuf = parts[..parts.len().saturating_sub(1)].iter().collect();
    match parent.to_str() {
        Some("") => ".".to_owned(),
        _ => parent.to_string_lossy().into_owned(),
    }
}

/// The shortcut record of `g`, Steam's own fields of `prior` kept.
fn shortcut(g: &Game, prior: Option<&Vec<Field>>, icon: &str) -> Vec<Field> {
    let s = |v: &str| Value::Str(v.as_bytes().to_vec());
    let mut entry = prior.cloned().unwrap_or_default();
    set(&mut entry, "appid", Value::Int32(g.appid()));
    set(&mut entry, "appname", s(&g.name));
    set(&mut entry, "Exe", s(&g.exe()));
    set(&mut entry, "StartDir", s(&format!("\"{}\"", workdir(g))));
    set(&mut entry, "icon", s(icon));
    set(&mut entry, "LaunchOptions", s(&launch_options(g)));
    for (key, value) in defaults() {
        if last(&entry, key).is_none() {
            entry.push(Field {
                key: key.as_bytes().to_vec(),
                value,
            });
        }
    }
    let tags = vec![Field {
        key: b"0".to_vec(),
        value: s(TAG),
    }];
    set(&mut entry, "tags", Value::Map(tags));
    entry
}

/// Refuses a game whose shortcut text would hold a NUL byte.
fn refuse_nul(g: &Game) -> Result<()> {
    let fields = [
        ("name", g.name.as_str()),
        ("target", g.target.as_str()),
        ("args", g.args.as_str()),
        ("workdir", g.workdir.as_deref().unwrap_or_default()),
    ];
    match fields.iter().find(|(_, v)| v.contains('\0')) {
        Some((field, _)) => Err(Error::new(
            Code::Invalid,
            format!(
                "{}: {field} holds a NUL byte, which Steam's shortcut file cannot carry",
                g.id
            ),
        )),
        None => Ok(()),
    }
}

/// The value of the last field `key` of `fields`, as a dict read from the
/// file keeps it.
fn last<'a>(fields: &'a [Field], key: &str) -> Option<&'a Value> {
    fields
        .iter()
        .rev()
        .find(|f| f.key == key.as_bytes())
        .map(|f| &f.value)
}

/// Sets `key` in place, or appends it.
fn set(entry: &mut Vec<Field>, key: &str, value: Value) {
    match entry.iter_mut().find(|f| f.key == key.as_bytes()) {
        Some(f) => f.value = value,
        None => entry.push(Field {
            key: key.as_bytes().to_vec(),
            value,
        }),
    }
}

/// `fields` with one field per key, at the key's first place with its last
/// value, maps alike: an entry of this program as the reference read it.
fn collapse(fields: &[Field]) -> Vec<Field> {
    let mut out: Vec<Field> = Vec::new();
    for f in fields {
        let value = match &f.value {
            Value::Map(inner) => Value::Map(collapse(inner)),
            v => v.clone(),
        };
        match out.iter_mut().find(|o| o.key == f.key) {
            Some(o) => o.value = value,
            None => out.push(Field {
                key: f.key.clone(),
                value,
            }),
        }
    }
    out
}

/// Puts `entry` under `key`, at the place of an earlier one with that key.
fn insert(list: &mut Vec<(Option<u32>, Vec<Field>)>, key: Option<u32>, entry: Vec<Field>) {
    match list.iter_mut().find(|(k, _)| *k == key) {
        Some(slot) => slot.1 = entry,
        None => list.push((key, entry)),
    }
}

/// An entry of this program: a `tags` map with the tag among its values.
fn is_ours(fields: &[Field]) -> bool {
    match last(fields, "tags") {
        Some(Value::Map(tags)) => collapse(tags)
            .iter()
            .any(|t| t.value == Value::Str(TAG.as_bytes().to_vec())),
        _ => false,
    }
}

/// Two collapsed entries hold the same keys and values, in any order; a
/// float compares by value.
fn same(a: &[Field], b: &[Field]) -> bool {
    a.len() == b.len()
        && a.iter().all(|fa| {
            b.iter()
                .find(|fb| fb.key == fa.key)
                .is_some_and(|fb| same_value(&fa.value, &fb.value))
        })
}

fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Map(x), Value::Map(y)) => same(x, y),
        (Value::Float32(x), Value::Float32(y)) => f32::from_bits(*x) == f32::from_bits(*y),
        _ => a == b,
    }
}

/// The account folder name below `userdata` of the sandbox Steam: the
/// most recent login, else the first listed account with a folder, else
/// the only numbered folder (not `0`). Err, the reason nothing is
/// written: no login yet; a login whose folder Steam has not made yet
/// (it makes it at a start after the login, so the line names the folder,
/// not a login); `loginusers.vdf` that does not read (another pick may be
/// another user's folder); a folder that cannot be listed.
fn active_userdata(home: &Path) -> std::result::Result<String, String> {
    let accounts = login::accounts(home).map_err(|e| format!("{}; nothing written", e.detail))?;
    let none = || {
        if accounts.is_empty() {
            "no Steam login in the sandbox yet".to_owned()
        } else {
            "the sandbox Steam has no user folder yet (userdata); it makes one at its next start"
                .to_owned()
        }
    };
    // Listed beneath the HOME: a link counts as no account folder, the
    // folder is opened without following one later anyway.
    // Only "not there" is no login: a folder that cannot be listed would
    // otherwise report a missing login.
    let path = home.join(STEAM_DIR).join("userdata");
    let unread =
        |e: std::io::Error| format!("cannot read {}: {e}; nothing written", path.display());
    let Some(userdata) =
        fsx::beneath::find_dir(home, &Path::new(STEAM_DIR).join("userdata")).map_err(unread)?
    else {
        return Err(none());
    };
    let is_dir = |name: &str| -> std::result::Result<bool, String> {
        let meta = userdata.lstat(OsStr::new(name)).map_err(unread)?;
        Ok(meta.is_some_and(|m| m.kind == Entry::Dir))
    };
    let recent: Vec<&login::Account> = accounts.iter().filter(|a| a.most_recent).collect();
    let order: Vec<&login::Account> = if recent.is_empty() {
        accounts.iter().collect()
    } else {
        recent
    };
    for account in order {
        let name = account.account_id().to_string();
        if is_dir(&name)? {
            return Ok(name);
        }
    }
    let entries: Vec<_> = userdata
        .entries()
        .map_err(unread)?
        .collect::<std::io::Result<_>>()
        .map_err(unread)?;
    let dirs: Vec<String> = entries
        .into_iter()
        .filter(|(_, kind)| *kind == Entry::Dir)
        .filter_map(|(name, _)| name.into_string().ok())
        .filter(|n| !n.is_empty() && n != "0" && n.bytes().all(|b| b.is_ascii_digit()))
        .collect();
    match dirs.as_slice() {
        [only] => Ok(only.clone()),
        _ => Err(none()),
    }
}
