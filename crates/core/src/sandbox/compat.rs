//! The `CompatToolMapping` of a sandbox's `config.vdf`: which compat tool
//! (Proton) Steam runs each game on, `"0"` the global default.
//!
//! The mirror brings the desktop Steam's mapping into the sandbox in a
//! three-way merge against the last mirrored host block, kept in the HOME
//! as `compat-baseline.vdf`: an entry the sandbox changed since then (a
//! choice made in the streamed session, a deletion too) stays, every other
//! one follows the desktop. Without the baseline a session's choice and a
//! stale copy look alike and the desktop's would overwrite the choice on
//! every start, silently. Without a baseline every entry the sandbox holds
//! counts as its own choice.
//!
//! An entry naming a tool the sandbox cannot run (neither Steam's own,
//! `proton_*` and `steamlinuxruntime*`, nor a tool of the sandbox's
//! `compatibilitytools.d`, [`usable_tools`]) is dropped before and after
//! the merge: Steam does not fall back from such a mapping, it runs the
//! game's Windows binary directly, which fails.
//!
//! Every write goes through [`vdf::Doc::set`] and [`vdf::Doc::remove`], so
//! only the mapping's lines change. Nothing is written below the `Steam`
//! block when the file has none (an empty, comment-only or foreign file),
//! and a file that does not parse is left as it is: Steam rewrites it.
//! The callers write only while the sandbox's Steam is down: Steam
//! rewrites `config.vdf` on exit from what it read at start, and a mapping
//! written meanwhile is lost, silently.
//!
//! Every file of the HOME is a session place: read and written through
//! [`fsx::beneath`] from the HOME, no link followed, a fifo never opened.
//! A link planted there is an error, never followed: read through, the
//! mirror would parse and rewrite a file outside the HOME.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::Path;

use podstage_proto::Code;

use crate::error::{Error, Result};
use crate::fsx::{self, absent};
use crate::run::Ctx;
use crate::steam::libraries::find_steam_root;
use crate::steam::vdf::Doc;

mod tools;
pub use tools::{official, tool_usable, usable_tools};

/// The sandbox's Steam settings, below its HOME.
pub use crate::paths::steam_home::CONFIG;
/// The host block as last mirrored, below the HOME.
pub const BASELINE: &str = podstage_proto::session_files::paths::COMPAT_BASELINE;
/// The sandbox's custom tools, below the HOME.
pub use crate::paths::steam_home::TOOLS;
/// The global default a sandbox gets when its file has no mapping:
/// without one, Steam Play is off and Windows games refuse to start. Also
/// the pin of a new shared game when the host Steam names no default.
pub const DEFAULT_TOOL: &str = "proton_experimental";
/// What Steam writes for the global default and for a per-game choice.
const DEFAULT_PRIORITY: &str = "75";
/// The most a `config.vdf` or the baseline is read to.
const CONFIG_BYTES_MAX: u64 = 64 << 20;
const CHOICE_PRIORITY: &str = "250";

const STEAM: [&str; 4] = ["InstallConfigStore", "Software", "Valve", "Steam"];
const MAPPING: [&str; 5] = [
    "InstallConfigStore",
    "Software",
    "Valve",
    "Steam",
    "CompatToolMapping",
];

/// What a mirror did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changed {
    /// The sandbox's `config.vdf` was written.
    pub written: bool,
    /// Tools the dropped entries named, sorted, each once.
    pub dropped: Vec<String>,
    /// Entries in which the sandbox differs from the baseline: its own
    /// choices, kept against the desktop's.
    pub kept: usize,
}

/// One mapping entry: a decimal app id and its fields in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    id: String,
    fields: Vec<(String, String)>,
}

impl Entry {
    fn tool(&self) -> &str {
        self.fields
            .iter()
            .find(|(k, _)| k == "name")
            .map_or("", |(_, v)| v.as_str())
    }

    /// Whitespace does not count: an indentation is no change.
    fn same(&self, other: &Entry) -> bool {
        let squash = |s: &str| s.split_whitespace().collect::<String>();
        self.id == other.id
            && self.fields.len() == other.fields.len()
            && self
                .fields
                .iter()
                .zip(&other.fields)
                .all(|((k, v), (l, w))| squash(k) == squash(l) && squash(v) == squash(w))
    }
}

/// The global tool of the sandbox at `home` (entry `"0"`), "" for none or
/// a file that cannot be read.
pub fn default_tool(home: &Path) -> String {
    let Ok(Some((_, doc))) = read_config(home) else {
        return String::new();
    };
    let path = [&MAPPING[..], &["0", "name"][..]].concat();
    doc.get(&path).unwrap_or_default().to_owned()
}

/// The tool each app of the sandbox at `home` is mapped to; empty without a
/// `config.vdf` that parses or without a mapping block.
pub fn mapped_tools(home: &Path) -> Result<BTreeMap<u32, String>> {
    let Some((_, doc)) = read_config(home)? else {
        return Ok(BTreeMap::new());
    };
    Ok(entries(&doc, &MAPPING)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|e| Some((e.id.parse().ok()?, e.tool().to_owned())))
        .collect())
}

/// The Steam of the sandbox at `home` loads the files of `appid` the
/// desktop's at `root` loads. Of a game with a build for Linux (`linux`)
/// both run it with a tool for Windows programs, or both without one. Of
/// one without, the sandbox has a tool: without it Steam takes the files for
/// another system's and removes them. A tool whose files are not in the
/// sandbox is none; the desktop keeps the files of one it lost. False when
/// a mapping or the tools cannot be read.
pub(crate) fn same_files(home: &Path, root: &Path, appid: u32, linux: bool) -> bool {
    let tool = |doc: &Option<(Vec<u8>, Doc)>, id: &str| {
        let path = [&MAPPING[..], &[id, "name"][..]].concat();
        let tool = doc.as_ref().and_then(|(_, doc)| doc.get(&path));
        tool.unwrap_or_default().to_owned()
    };
    let windows =
        |tool: &str| !tool.is_empty() && !tool.to_lowercase().starts_with("steamlinuxruntime");
    let (Ok(own), Ok(theirs)) = (read_config(home), read_host_config(root)) else {
        return false;
    };
    let Ok(present) = tools::present_tools(home) else {
        return false;
    };
    let id = appid.to_string();
    let mut runs = tool(&own, &id);
    if !linux && runs.is_empty() {
        runs = tool(&own, "0");
    }
    if windows(&runs) && !tool_usable(&runs, &present) {
        return false;
    }
    windows(&runs) == (!linux || windows(&tool(&theirs, &id)))
}

/// Mirrors the desktop Steam's mapping into the sandbox at `home` (the
/// desktop Steam below `ctx.paths.home`). Nothing, no baseline either,
/// without a desktop Steam, its `config.vdf` or mapping, or a sandbox
/// `config.vdf` with Steam's block.
pub fn mirror(ctx: &Ctx, home: &Path) -> Result<Changed> {
    let root = match ctx.paths.home.as_deref() {
        Some(user) => find_steam_root(user)?,
        None => None,
    };
    mirror_from(home, root.as_deref())
}

/// [`mirror`] from the desktop Steam at `root`.
pub(crate) fn mirror_from(home: &Path, root: Option<&Path>) -> Result<Changed> {
    let Some(root) = root else {
        return Ok(Changed::default());
    };
    let Some((bytes, doc)) = read_config(home)? else {
        return Ok(Changed::default());
    };
    // No baseline either: one written beside a file without the block
    // would count every host entry as deleted by the sandbox once Steam
    // writes the block, and the desktop's mapping would never arrive.
    if doc.keys(&STEAM).is_none() {
        return Ok(Changed::default());
    }
    let Some((_, host_doc)) = read_host_config(root)? else {
        return Ok(Changed::default());
    };
    let Some(host) = entries(&host_doc, &MAPPING) else {
        return Ok(Changed::default());
    };
    let usable = usable_tools(home)?;
    let (host, mut dropped) = usable_only(host, &usable);
    let base = baseline(home);
    let existing = entries(&doc, &MAPPING);
    let (merged, kept) = merge(&host, existing.as_deref().unwrap_or_default(), &base);
    let (mut merged, later) = usable_only(merged, &usable);
    dropped.extend(later);
    // A desktop may run its games for Windows without naming a tool for
    // all; one it names and the sandbox took away stays away.
    if ![&merged, &base]
        .iter()
        .any(|all| all.iter().any(|e| e.id == "0"))
    {
        merged.push(default_entry());
    }
    let out = apply(&bytes, &doc, existing.as_deref(), &merged)?;
    let written = out != bytes;
    if written {
        write_config(home, &out)?;
    }
    // After the config: a baseline ahead of a config that failed to be
    // written would read the stale entries as the session's choices.
    if let Err(e) = write_baseline(home, &render(&host)) {
        log::warn!(
            "compat baseline not written, the next mirror compares with the one before: {e}"
        );
    }
    Ok(Changed {
        written,
        dropped: dropped.into_iter().collect(),
        kept,
    })
}

/// Inserts the global default (`"0"` = [`DEFAULT_TOOL`], priority 75) when
/// the sandbox's file has no mapping block and has a `Steam` block. True
/// when it wrote.
pub fn ensure_default(home: &Path) -> Result<bool> {
    let Some((bytes, doc)) = read_config(home)? else {
        return Ok(false);
    };
    let Some(out) = with_default(&bytes, &doc)? else {
        return Ok(false);
    };
    write_config(home, &out)?;
    Ok(true)
}

/// Sets the mapping of each app of `wanted` to its tool (priority 250, as
/// Steam writes a per-game choice) and removes the entries of `drop`, in
/// the sandbox at `home`; a wanted mapping first adds the global default
/// when the file has no mapping block. True when the file changed.
/// Nothing without a sandbox `config.vdf`, without a `Steam` block, or for
/// a file that does not parse. The caller writes only while the sandbox's
/// Steam is down.
pub fn set_mappings(
    home: &Path,
    wanted: &BTreeMap<u32, String>,
    drop: &BTreeSet<u32>,
) -> Result<bool> {
    if wanted.is_empty() && drop.is_empty() {
        return Ok(false);
    }
    let Some((bytes, doc)) = read_config(home)? else {
        return Ok(false);
    };
    let mut out = bytes.clone();
    if !wanted.is_empty()
        && let Some(with) = with_default(&bytes, &doc)?
    {
        out = with;
    }
    if parse(&out)?.keys(&MAPPING).is_none() {
        return Ok(false);
    }
    for (app, tool) in wanted {
        let entry = Entry {
            id: app.to_string(),
            fields: vec![
                ("name".into(), tool.clone()),
                ("config".into(), String::new()),
                ("priority".into(), CHOICE_PRIORITY.into()),
            ],
        };
        out = set_entry(&out, &entry)?;
    }
    for app in drop {
        out = parse(&out)?.remove(&path_of(&app.to_string()));
    }
    if out == bytes {
        return Ok(false);
    }
    write_config(home, &out)?;
    Ok(true)
}

/// The sandbox's entries after the merge, and how many the sandbox kept
/// against the baseline. The desktop's entries in its order, an entry the
/// sandbox changed since `base` replaced by the sandbox's (or removed,
/// when the sandbox deleted it), the sandbox's own new entries after them
/// in its order.
fn merge(host: &[Entry], sandbox: &[Entry], base: &[Entry]) -> (Vec<Entry>, usize) {
    let find = |list: &[Entry], id: &str| list.iter().find(|e| e.id == id).cloned();
    let mut ids: Vec<&str> = host.iter().map(|e| e.id.as_str()).collect();
    for e in sandbox {
        if !ids.contains(&e.id.as_str()) {
            ids.push(&e.id);
        }
    }
    let mut merged = host.to_vec();
    let mut extra = Vec::new();
    let mut kept = 0;
    for id in ids {
        let own = find(sandbox, id);
        let unchanged = match (&own, find(base, id)) {
            (None, None) => true,
            (Some(a), Some(b)) => a.same(&b),
            _ => false,
        };
        if unchanged {
            continue;
        }
        kept += 1;
        match (merged.iter().position(|e| e.id == id), own) {
            (Some(i), Some(own)) => merged[i] = own,
            (Some(i), None) => {
                merged.remove(i);
            }
            (None, Some(own)) => extra.push(own),
            (None, None) => {}
        }
    }
    merged.extend(extra);
    (merged, kept)
}

/// `list` without the entries naming a tool the sandbox cannot run, and
/// the tools they named.
fn usable_only(list: Vec<Entry>, usable: &BTreeSet<String>) -> (Vec<Entry>, BTreeSet<String>) {
    let mut dropped = BTreeSet::new();
    let kept = list
        .into_iter()
        .filter(|e| {
            let tool = e.tool();
            let keep = tool.is_empty() || tool_usable(tool, usable);
            if !keep {
                dropped.insert(tool.to_owned());
            }
            keep
        })
        .collect();
    (kept, dropped)
}

/// The document with its mapping block turned into `target` by sets and
/// removals. Entries `target` lacks go, and so do the existing ones past
/// the longest run that is in `target`'s order already; then every value
/// of `target`'s entries is set in order, new ones after the last entry.
/// Without a block and without entries nothing changes. The caller made
/// sure of the `Steam` block.
fn apply(bytes: &[u8], doc: &Doc, existing: Option<&[Entry]>, target: &[Entry]) -> Result<Vec<u8>> {
    let mut out = bytes.to_vec();
    if existing.is_none() && target.is_empty() {
        return Ok(out);
    }
    let have: Vec<String> = doc
        .keys(&MAPPING)
        .unwrap_or_default()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let wanted: Vec<&str> = target.iter().map(|e| e.id.as_str()).collect();
    let in_order: Vec<&String> = have
        .iter()
        .filter(|k| wanted.contains(&k.as_str()))
        .collect();
    let run = in_order
        .iter()
        .zip(&wanted)
        .take_while(|(a, b)| a.as_str() == **b)
        .count();
    for key in &have {
        if !wanted.contains(&key.as_str()) || in_order[run..].contains(&key) {
            out = parse(&out)?.remove(&path_of(key));
        }
    }
    for entry in target {
        out = set_entry(&out, entry)?;
    }
    Ok(out)
}

/// `bytes` with the entry's values set in order and its other keys
/// removed.
fn set_entry(bytes: &[u8], entry: &Entry) -> Result<Vec<u8>> {
    let base = path_of(&entry.id);
    let mut out = bytes.to_vec();
    for (key, value) in &entry.fields {
        let path = [&base[..], &[key.as_str()][..]].concat();
        out = parse(&out)?.set(&path, value)?;
    }
    let doc = parse(&out)?;
    let stale: Vec<String> = doc
        .keys(&base)
        .unwrap_or_default()
        .into_iter()
        .filter(|k| !entry.fields.iter().any(|(f, _)| f.eq_ignore_ascii_case(k)))
        .map(str::to_owned)
        .collect();
    for key in stale {
        let path = [&base[..], &[key.as_str()][..]].concat();
        out = parse(&out)?.remove(&path);
    }
    Ok(out)
}

/// The document with the global default added; None when it has a
/// mapping block or no `Steam` block.
fn with_default(bytes: &[u8], doc: &Doc) -> Result<Option<Vec<u8>>> {
    if doc.keys(&MAPPING).is_some() || doc.keys(&STEAM).is_none() {
        return Ok(None);
    }
    set_entry(bytes, &default_entry()).map(Some)
}

fn default_entry() -> Entry {
    Entry {
        id: "0".into(),
        fields: vec![
            ("name".into(), DEFAULT_TOOL.into()),
            ("config".into(), String::new()),
            ("priority".into(), DEFAULT_PRIORITY.into()),
        ],
    }
}

fn path_of(id: &str) -> Vec<&str> {
    let mut path = MAPPING.to_vec();
    path.push(id);
    path
}

/// The entries of the block at `path`: keys of decimal digits whose value
/// is a block, with its values; the first of two equal ids counts, as in
/// Steam's lookup. None without the block.
fn entries(doc: &Doc, path: &[&str]) -> Option<Vec<Entry>> {
    let mut out: Vec<Entry> = Vec::new();
    for id in doc.keys(path)? {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if out.iter().any(|e| e.id == id) {
            continue;
        }
        let at = [path, &[id][..]].concat();
        let Some(keys) = doc.keys(&at) else {
            continue;
        };
        let fields = keys
            .into_iter()
            .filter_map(|k| {
                let value = doc.get(&[&at[..], &[k][..]].concat())?;
                Some((k.to_owned(), value.to_owned()))
            })
            .collect();
        out.push(Entry {
            id: id.to_owned(),
            fields,
        });
    }
    Some(out)
}

/// The entries of the baseline; none for a missing file or one that cannot
/// be read: every difference then counts as the sandbox's choice, which
/// never overwrites one.
fn baseline(home: &Path) -> Vec<Entry> {
    let path = home.join(BASELINE);
    let doc = match fsx::beneath::read(home, Path::new(BASELINE), CONFIG_BYTES_MAX) {
        Ok(Some(bytes)) => Doc::parse(&bytes),
        Ok(None) => return Vec::new(),
        Err(e) => Err(Error::io("read", &path, &e)),
    };
    match doc {
        Ok(doc) => entries(&doc, &["CompatToolMapping"]).unwrap_or_default(),
        Err(e) => {
            log::warn!("compat baseline left out: {e}");
            Vec::new()
        }
    }
}

/// The baseline file: the host block as Steam indents it at its place in
/// `config.vdf`, without a final line break.
fn render(entries: &[Entry]) -> Vec<u8> {
    let quote = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let mut out = String::from("\t\t\t\t\"CompatToolMapping\"\n\t\t\t\t{\n");
    for entry in entries {
        out.push_str(&format!("\t\t\t\t\t{}\n\t\t\t\t\t{{\n", quote(&entry.id)));
        for (key, value) in &entry.fields {
            out.push_str(&format!("\t\t\t\t\t\t{}\t\t{}\n", quote(key), quote(value)));
        }
        out.push_str("\t\t\t\t\t}\n");
    }
    out.push_str("\t\t\t\t}");
    out.into_bytes()
}

/// The sandbox's `config.vdf` below `home` and its document, read through
/// [`fsx::beneath`]; None when it does not exist, or does not parse
/// (logged: it is left as it is). Another read error, a link on the way
/// or at the file and a file that is no regular one included, is an error.
fn read_config(home: &Path) -> Result<Option<(Vec<u8>, Doc)>> {
    let path = home.join(CONFIG);
    match fsx::beneath::read(home, Path::new(CONFIG), CONFIG_BYTES_MAX) {
        Ok(bytes) => parsed(&path, bytes),
        Err(e) => Err(Error::io("read", &path, &e)),
    }
}

/// The desktop Steam's `config/config.vdf` below `root` and its document,
/// as [`read_config`] answers. An own file (see `fsx`): only the desktop
/// Steam writes it, no session mounts the folder.
fn read_host_config(root: &Path) -> Result<Option<(Vec<u8>, Doc)>> {
    let path = root.join("config/config.vdf");
    match fs::read(&path) {
        Ok(bytes) => parsed(&path, Some(bytes)),
        Err(e) if absent(&e) => Ok(None),
        Err(e) => Err(Error::io("read", &path, &e)),
    }
}

/// `bytes` of the file at `path` with their document; None for no bytes or
/// a document that does not parse (logged).
fn parsed(path: &Path, bytes: Option<Vec<u8>>) -> Result<Option<(Vec<u8>, Doc)>> {
    let Some(bytes) = bytes else {
        return Ok(None);
    };
    match Doc::parse(&bytes) {
        Ok(doc) => Ok(Some((bytes, doc))),
        Err(e) => {
            log::warn!("{} left as it is: {}", path.display(), e.detail);
            Ok(None)
        }
    }
}

fn parse(bytes: &[u8]) -> Result<Doc> {
    Doc::parse(bytes).map_err(|e| {
        Error::new(
            Code::Internal,
            format!("a mapping write does not parse back: {}", e.detail),
        )
    })
}

/// Writes the sandbox's `config.vdf` below `home` with the mode the file
/// had (0600 for a new one): it holds Steam's login tokens. The temp file
/// is 0600 from its creation on and gets the old mode before a byte is
/// written, so a file only its owner reads is never widened, not even for
/// a moment. Through [`fsx::beneath`]: a link on the way refuses the
/// write, a link at the file is replaced, never written through.
fn write_config(home: &Path, bytes: &[u8]) -> Result<()> {
    let path = home.join(CONFIG);
    let failed = |e: io::Error| Error::io("write", &path, &e);
    let (dir, name) = (Path::new(CONFIG).parent(), Path::new(CONFIG).file_name());
    let (Some(dir), Some(name)) = (dir, name) else {
        unreachable!("CONFIG names a file below a folder");
    };
    let folder = fsx::beneath::open_dir(home, dir, false).map_err(failed)?;
    let mode = match folder.open_regular(name).map_err(failed)? {
        fsx::Opened::Regular(_, meta) => {
            std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o7777
        }
        fsx::Opened::Missing | fsx::Opened::NotRegular => 0o600,
    };
    folder
        .write_atomic(name, mode, |f| io::Write::write_all(f, bytes))
        .map_err(failed)
}

/// Writes the baseline below `home` unless it holds `bytes` already, both
/// through [`fsx::beneath`]. A baseline that cannot be read is rewritten.
fn write_baseline(home: &Path, bytes: &[u8]) -> io::Result<()> {
    let rel = Path::new(BASELINE);
    if fsx::beneath::read(home, rel, CONFIG_BYTES_MAX).is_ok_and(|b| b.as_deref() == Some(bytes)) {
        return Ok(());
    }
    fsx::beneath::write(home, rel, 0o644, bytes)
}
