//! Game source `desktop-steam`: the desktop Steam's non-Steam shortcuts
//! that start a Windows program (F-SRC-04), read only. Nothing below the
//! desktop Steam's root is opened for writing: the desktop Steam rewrites
//! `shortcuts.vdf`, `config.vdf` and the grid from memory on exit, a write
//! there would be lost or would clobber the user's own change.
//!
//! - Account: the one `loginusers.vdf` marks most recent, else the only
//!   one listed ([`login::strict_active`]); any other pick may read
//!   another user's shortcuts.
//! - `userdata/<account>/config/shortcuts.vdf`, at most
//!   [`MAX_SHORTCUTS_BYTES`]: a record with an integer `appid`, no
//!   `flatpakappid` and an `Exe` that is an absolute `.exe` path is a
//!   Windows game; every other record is left out.
//! - The tool: the desktop's `CompatToolMapping` of the appid, else of `0`.
//!   A tool that is neither Steam's own nor a folder of
//!   `compatibilitytools.d` blocks the row.
//! - Launch options: `KEY=VALUE` words before `%command%` are env, a word
//!   after the first other one is a wrapper and is not taken over, the text
//!   after `%command%` (all of it without one) is the arguments.
//!   `STEAM_COMPAT_DATA_PATH` names the desktop prefix (default
//!   `steamapps/compatdata/<appid>`), which counts only with `pfx/` in it;
//!   `STEAM_COMPAT_MOUNTS` folders join the writable mounts.
//!
//! The row's entry runs in place: `prefix_path` the desktop prefix, the
//! game folder (and a start folder and the compat mounts) mounted `:rw`,
//! `host_lock` the start file's path in every spelling the desktop uses,
//! `desktop_appid` the shortcut's appid, the grid pictures and a picture
//! icon as art, MO2's start and the profile INIs it keeps local as
//! `own_files`. Paths are resolved, then written `~/...` inside the host
//! home, `prefix_path` alone stays absolute. A row whose game folder the
//! session cannot mount (a system path, the home or a folder above it, a
//! `:` in a path) is blocked; a
//! start file not on disk (a drive not mounted now) is not. The reference
//! is the appid as text. [`listed`] gives each row with its start file and
//! start folder: the scan lists the row of a shortcut that starts from a
//! folder it walks.
//!
//! No home, no Steam root, no login or no `shortcuts.vdf` is an empty
//! source; a Steam root, a login file, a `shortcuts.vdf` or a tool mapping
//! that cannot be read, or several accounts with none marked, is
//! `SourceUnreadable`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::config::{self, GameKind, is_system_path};
use crate::error::Result;
use crate::fsx::{self, Place};
use crate::games::art::ART_EXTS;
use crate::games::mo2::{self, shlex};
use crate::games::model::{self, Roots};
use crate::games::own::Fence;
use crate::run::Ctx;
use crate::sandbox::compat;
use crate::steam::binvdf::{self, Field, Value};
use crate::steam::{libraries, login};

use podstage_proto::api::{GameSource, Note};

use super::{Cand, MAX_RECORDS, Reader, clean_env, home_relative, note, plain, proton, unreadable};

const NAME: &str = GameSource::DesktopSteam.as_str();

/// Largest `shortcuts.vdf` read; Steam's runs to kilobytes.
pub const MAX_SHORTCUTS_BYTES: u64 = 8 << 20;

const COMMAND: &str = "%command%";
/// The grid slots and the file stems Steam names them by (`{}` the appid).
const GRID: [(&str, &str); 4] = [
    ("grid", "p"),
    ("wide", ""),
    ("hero", "_hero"),
    ("logo", "_logo"),
];

const NO_TOOL: &str = crate::tr_key!("no Proton version is set for it on the host");
const TOOL_MISSING: &str = crate::tr_key!("Proton version {tool} is not installed on the host");
const FOLDER_SYSTEM: &str =
    crate::tr_key!("game folder {path} is a system path, the session cannot mount it");
const FOLDER_HOME: &str = crate::tr_key!(
    "game folder {path} is the home or a folder above it, the session cannot mount it"
);
const COLON: &str = crate::tr_key!("{path} contains ':', which the session cannot mount");
const LINKED: &str =
    crate::tr_key!("{path} goes through a symlink, the session serves the resolved path only");
const START_SYSTEM: &str = crate::tr_key!("start folder {path} is a system path, not taken over");
const START_HOME: &str =
    crate::tr_key!("start folder {path} is the home or a folder above it, not taken over");
const START_MISSING: &str = crate::tr_key!("start folder {path} does not exist, not taken over");
const MOUNT_SYSTEM: &str =
    crate::tr_key!("folder {path} from the launch options is a system path, not taken over");
const MOUNT_HOME: &str = crate::tr_key!(
    "folder {path} from the launch options is the home or a folder above it, not taken over"
);
const WRAPPERS: &str = crate::tr_key!("not taken over: {words} (wrapper before %command%)");

/// One shortcut that starts a Windows program, its paths resolved.
struct Shortcut {
    appid: u32,
    name: String,
    exe: PathBuf,
    start: Option<PathBuf>,
    env: BTreeMap<String, String>,
    wrappers: Vec<String>,
    args: String,
    tool: String,
    tool_ok: bool,
    /// The desktop prefix, only with `pfx/` in it.
    prefix: Option<PathBuf>,
    mounts: Vec<PathBuf>,
    icon: String,
    /// The spellings a link other than the home shaped.
    linked: Vec<String>,
}

/// A shortcut's row with the paths the scan matches its folders against.
pub(super) struct Listed {
    /// The start file, resolved.
    pub exe: PathBuf,
    /// The start folder, resolved; None for none.
    pub start: Option<PathBuf>,
    pub cand: Cand,
}

/// The rows of the desktop Steam's shortcuts, sorted by name and appid.
pub(super) fn candidates(ctx: &Ctx) -> Result<Vec<Cand>> {
    Ok(listed(ctx)?.into_iter().map(|l| l.cand).collect())
}

/// The compat tool of each desktop shortcut that starts a Windows program,
/// by appid; "" for none. None without a desktop Steam or an account in
/// use: nothing then says a shortcut is gone. Errors as [`candidates`].
pub(crate) fn tools_by_appid(ctx: &Ctx) -> Result<Option<BTreeMap<u32, String>>> {
    let Some(home) = ctx.paths.home.as_deref() else {
        return Ok(None);
    };
    let root = libraries::find_steam_root(home)
        .map_err(|_| unreadable(NAME, "Steam folder", "cannot be looked at"))?;
    let Some(root) = root else {
        return Ok(None);
    };
    if account_folder(&Reader::new(NAME), &root)?.is_none() {
        return Ok(None);
    }
    Ok(Some(
        listed(ctx)?
            .into_iter()
            .map(|l| (l.cand.desktop_appid, l.cand.runs_with))
            .collect(),
    ))
}

/// [`candidates`] with each start file and start folder.
pub(super) fn listed(ctx: &Ctx) -> Result<Vec<Listed>> {
    let Some(home) = ctx.paths.home.as_deref() else {
        return Ok(Vec::new());
    };
    let root = libraries::find_steam_root(home)
        .map_err(|_| unreadable(NAME, "Steam folder", "cannot be looked at"))?;
    let Some(root) = root else {
        return Ok(Vec::new());
    };
    let rd = Reader::new(NAME);
    let Some(userdata) = account_folder(&rd, &root)? else {
        return Ok(Vec::new());
    };
    let shortcuts = userdata.join("config/shortcuts.vdf");
    let Some(bytes) = rd.bytes(&shortcuts, MAX_SHORTCUTS_BYTES, "shortcuts")? else {
        return Ok(Vec::new());
    };
    let doc = binvdf::parse(&bytes).map_err(|_| rd.fail("shortcuts", "does not parse"))?;
    let records = doc
        .root
        .iter()
        .find(|f| f.key.eq_ignore_ascii_case(b"shortcuts"))
        .and_then(|f| match &f.value {
            Value::Map(fields) => Some(fields),
            _ => None,
        })
        .ok_or_else(|| rd.fail("shortcuts", "no shortcuts section"))?;
    if records.len() > MAX_RECORDS {
        return Err(rd.fail("shortcuts", format!("more than {MAX_RECORDS} records")));
    }
    let (names, tools) =
        proton::desktop_tools(&root).map_err(|e| unreadable(NAME, "tools", e.detail))?;
    let roots = Roots::resolve(&ctx.paths);
    let homes = (home.to_path_buf(), fsx::canonicalize_lax(home));
    let cfg = config::load(ctx)?;
    let fence = Fence::new(&ctx.paths, &cfg, &ctx.paths.games_dir());
    let allows = |p: &Path, place: Place| fence.judge(p, place).is_none();
    let grid = userdata.join("config/grid");
    let mut out = Vec::new();
    for rec in records {
        let Value::Map(fields) = &rec.value else {
            continue;
        };
        if let Some(s) = shortcut(fields, &root, &homes, &names, &tools) {
            let (exe, start) = (s.exe.clone(), s.start.clone());
            let cand = cand(&roots, &allows, &grid, s);
            out.push(Listed { exe, start, cand });
        }
    }
    out.sort_by_cached_key(|l| (l.cand.name.to_lowercase(), l.cand.desktop_appid));
    Ok(out)
}

/// `userdata/<account>` of the account in use; None without a login or
/// without its folder.
fn account_folder(rd: &Reader, root: &Path) -> Result<Option<PathBuf>> {
    let accounts =
        login::accounts_in_root(root).map_err(|_| rd.fail("logins", "cannot be read"))?;
    let Some(active) = login::strict_active(&accounts) else {
        if accounts.len() > 1 {
            return Err(rd.fail("logins", "several accounts, none marked most recent"));
        }
        return Ok(None);
    };
    let dir = root.join("userdata").join(active.account_id().to_string());
    Ok(rd.is_dir(&dir, "user data")?.then_some(dir))
}

/// The text of a field, "" for none or for bytes that are no UTF-8 (a
/// start file in such bytes is no path this program can write).
fn text(fields: &[(String, &Value)], key: &str) -> String {
    match fields.iter().find(|(k, _)| k == key).map(|(_, v)| *v) {
        Some(Value::Str(bytes)) => String::from_utf8(bytes.clone()).unwrap_or_default(),
        _ => String::new(),
    }
}

/// `value` without surrounding space and quotes, as Steam writes `Exe`.
fn unquote(value: &str) -> &str {
    value.trim().trim_matches('"')
}

/// The shortcut of record `fields`; None when it starts no Windows program.
fn shortcut(
    fields: &[Field],
    root: &Path,
    home: &(PathBuf, PathBuf),
    names: &BTreeMap<String, String>,
    tools: &BTreeSet<String>,
) -> Option<Shortcut> {
    let fields: Vec<(String, &Value)> = fields
        .iter()
        .map(|f| (String::from_utf8_lossy(&f.key).to_lowercase(), &f.value))
        .collect();
    let appid = match fields.iter().find(|(k, _)| k == "appid").map(|(_, v)| *v) {
        Some(Value::Int32(id)) => *id,
        _ => return None,
    };
    let exe_raw = text(&fields, "exe");
    let exe_raw = unquote(&exe_raw);
    if !text(&fields, "flatpakappid").is_empty()
        || !exe_raw.to_lowercase().ends_with(".exe")
        || !exe_raw.starts_with('/')
    {
        return None;
    }
    let mut linked = Vec::new();
    let exe = resolve(exe_raw, home, &mut linked);
    let start_raw = text(&fields, "startdir");
    let start_raw = unquote(&start_raw);
    let start = start_raw
        .starts_with('/')
        .then(|| resolve(start_raw, home, &mut linked));
    let (mut env, wrappers, args) = split_options(&text(&fields, "launchoptions"));
    let data = match env.remove("STEAM_COMPAT_DATA_PATH") {
        Some(raw) if raw.starts_with('/') => Some(resolve(&raw, home, &mut linked)),
        Some(raw) if !raw.is_empty() => None,
        _ => Some(fsx::canonicalize_lax(
            &root.join("steamapps/compatdata").join(appid.to_string()),
        )),
    };
    // One that cannot be looked at stays: the row is then blocked.
    let prefix = data.filter(|d| super::dir_at(&d.join("pfx")) != Ok(false));
    let mut mounts: Vec<PathBuf> = Vec::new();
    for raw in env
        .remove("STEAM_COMPAT_MOUNTS")
        .unwrap_or_default()
        .split(':')
    {
        if !raw.starts_with('/') {
            continue;
        }
        let p = resolve(raw, home, &mut linked);
        if p.is_dir() && !mounts.contains(&p) {
            mounts.push(p);
        }
    }
    let tool = names
        .get(&appid.to_string())
        .or_else(|| names.get("0"))
        .cloned()
        .unwrap_or_default();
    let name = match text(&fields, "appname") {
        n if !config::trim_space(&n).is_empty() => n,
        _ => Path::new(exe_raw)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    Some(Shortcut {
        appid,
        name,
        exe,
        start,
        env: clean_env(env),
        wrappers,
        args,
        tool_ok: !tool.is_empty() && compat::tool_usable(&tool, tools),
        tool,
        prefix,
        mounts,
        icon: text(&fields, "icon"),
        linked,
    })
}

/// `raw` with links resolved as far as it exists; `raw` joins `linked`
/// when a link other than the one to the home `home` (as given, then
/// resolved) shaped it. The session serves the resolved spelling only:
/// another spelling in a file the game reads names nothing there.
fn resolve(raw: &str, home: &(PathBuf, PathBuf), linked: &mut Vec<String>) -> PathBuf {
    let resolved = fsx::canonicalize_lax(Path::new(raw));
    let mut written = fsx::fold(Path::new(raw));
    // The session serves the home link too: the home spelled either way is
    // no other spelling.
    if let Ok(rest) = written.strip_prefix(&home.0) {
        written = home.1.join(rest);
    }
    if written != resolved && !linked.iter().any(|l| l == raw) {
        linked.push(raw.to_owned());
    }
    resolved
}

/// `(env, wrappers, args)` of Steam launch options: see the module text.
fn split_options(text: &str) -> (BTreeMap<String, String>, Vec<String>, String) {
    let Some(at) = text.find(COMMAND) else {
        return (BTreeMap::new(), Vec::new(), text.trim().to_owned());
    };
    let (head, tail) = (&text[..at], &text[at + COMMAND.len()..]);
    let words: Vec<String> = match shlex::split(head) {
        Some(words) => words.into_iter().map(|w| w.text).collect(),
        None => head.split_whitespace().map(str::to_owned).collect(),
    };
    let mut env = BTreeMap::new();
    let mut wrappers = Vec::new();
    for word in words {
        match word.split_once('=') {
            Some((key, value)) if wrappers.is_empty() && env_key(key) => {
                env.insert(key.to_owned(), value.to_owned());
            }
            _ => wrappers.push(word),
        }
    }
    (env, wrappers, tail.trim().to_owned())
}

/// `[A-Za-z_][A-Za-z0-9_]*`.
fn env_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `path` as a note shows it: `~` for the home, else [`home_relative`].
fn shown(roots: &Roots, path: &Path) -> String {
    if roots.host_home.as_deref() == Some(path) {
        "~".to_owned()
    } else {
        home_relative(roots, path)
    }
}

/// Why `path` may not be mounted writable: `system` for a system path,
/// `home` for the home or a folder above it (the game would get the whole
/// home); None when it may.
fn share_problem<'a>(
    roots: &Roots,
    path: &Path,
    system: &'a str,
    home: &'a str,
) -> Option<&'a str> {
    if is_system_path(path) {
        Some(system)
    } else if roots
        .host_home
        .as_deref()
        .is_some_and(|h| h.starts_with(path))
    {
        Some(home)
    } else {
        None
    }
}

/// Why the session cannot run `s` from its folders; None when it can. Such
/// an entry would pass the entry rules and stop the session start: the
/// home as a game folder becomes a read-only overlay over the overlay
/// storage inside it, a system path is never mounted, a `:` splits
/// podman's `-v src:dest`.
fn refusal(roots: &Roots, s: &Shortcut) -> Option<Note> {
    if !s.tool_ok {
        return Some(if s.tool.is_empty() {
            plain(NO_TOOL)
        } else {
            note(TOOL_MISSING, &[("tool", &s.tool)])
        });
    }
    let folder = s.exe.parent().unwrap_or(Path::new("/"));
    if let Some(why) = share_problem(roots, folder, FOLDER_SYSTEM, FOLDER_HOME) {
        return Some(note(why, &[("path", &shown(roots, folder))]));
    }
    let mut paths = vec![folder];
    paths.extend(s.mounts.iter().map(PathBuf::as_path));
    paths.extend(s.start.as_deref());
    paths.extend(s.prefix.as_deref());
    paths
        .into_iter()
        .find(|p| p.to_string_lossy().contains(':'))
        .map(|p| note(COLON, &[("path", &shown(roots, p))]))
}

/// The row of shortcut `s`.
fn cand(roots: &Roots, allows: mo2::Allows, grid: &Path, s: Shortcut) -> Cand {
    let mut notes: Vec<Note> = s
        .linked
        .iter()
        .map(|raw| note(LINKED, &[("path", raw)]))
        .collect();
    let mut c = Cand::new(&s.appid.to_string(), &s.name, GameKind::Proton);
    c.target = home_relative(roots, &s.exe);
    c.args = s.args.clone();
    c.compat_tool = s.tool.clone();
    c.runs_with = s.tool.clone();
    c.desktop_appid = s.appid;
    // A start file not on disk (a drive not mounted now) does not block:
    // the take-over and the copy of the prefix and its saves need none.
    if let Some(why) = refusal(roots, &s) {
        c.notes = notes;
        c.blocked = Some(why);
        return c;
    }
    if !s.wrappers.is_empty() {
        notes.push(note(WRAPPERS, &[("words", &s.wrappers.join(" "))]));
    }
    // MO2: its default start for the desktop's arguments, the profile the
    // kept `-p` names, the profile INIs it keeps local.
    match mo2::read(&s.exe, allows) {
        Ok(Some(info)) => {
            let start = mo2::desktop_start(&info, &s.args);
            notes.extend(start.notes.iter().map(mo2::Mo2Note::note));
            let info = mo2::for_profile(info, &start.profile, allows);
            c.args = start.args;
            for p in mo2::own_suggestions(&info) {
                if let Ok(host) = model::own_path(&p.to_string_lossy(), roots) {
                    let line = home_relative(roots, &host);
                    if !c.own_files.contains(&line) {
                        c.own_files.push(line);
                    }
                }
            }
        }
        Ok(None) => {}
        Err(e) => log::info!("desktop-steam: MO2 of {} not read: {}", s.appid, e.detail),
    }
    let mut mounts: Vec<PathBuf> = Vec::new();
    let mut share = |p: &Path, system: &str, home: &str, notes: &mut Vec<Note>| -> bool {
        if let Some(why) = share_problem(roots, p, system, home) {
            notes.push(note(why, &[("path", &shown(roots, p))]));
            return false;
        }
        if !mounts.iter().any(|m| p.starts_with(m)) {
            mounts.retain(|m| !m.starts_with(p));
            mounts.push(p.to_path_buf());
        }
        true
    };
    let folder = s.exe.parent().unwrap_or(Path::new("/")).to_path_buf();
    share(&folder, FOLDER_SYSTEM, FOLDER_HOME, &mut notes);
    if let Some(start) = s.start.as_deref().filter(|d| *d != folder) {
        // A start folder that is not shared or does not exist would leave
        // the game in a working folder the desktop never gave it.
        if !start.is_dir() {
            notes.push(note(START_MISSING, &[("path", &shown(roots, start))]));
        } else if share(start, START_SYSTEM, START_HOME, &mut notes) {
            c.workdir = home_relative(roots, start);
        }
    }
    for m in &s.mounts {
        share(m, MOUNT_SYSTEM, MOUNT_HOME, &mut notes);
    }
    c.mounts = mounts
        .iter()
        .map(|m| format!("{}:rw", home_relative(roots, m)))
        .collect();
    c.env = s.env.clone();
    c.desktop_prefix = s.prefix.as_ref().map(|p| p.to_string_lossy().into_owned());
    c.host_lock = lock_pattern(&s.exe);
    c.art = art(roots, grid, s.appid, &s.icon);
    c.notes = notes;
    c
}

/// The `host_lock` pattern of start file `exe`: its path in every spelling
/// the desktop uses, `/var/home/` with or without `/var` and Wine's
/// `Z:\home\...`. Every component but the last ends at a separator:
/// `.../Example/...` does not match `.../Example2/...`.
fn lock_pattern(exe: &Path) -> String {
    let text = exe.to_string_lossy();
    let mut parts: Vec<&str> = text.split('/').filter(|p| !p.is_empty()).collect();
    let mut out = String::new();
    if parts.starts_with(&["var", "home"]) {
        out.push_str(r"(?:[/\\]var)?[/\\]home");
        parts.drain(..2);
    }
    for part in parts {
        out.push_str(r"[/\\]");
        out.push_str(&regex::escape(part));
    }
    out
}

/// Steam's grid pictures of `appid` and the record's icon when it is a
/// picture. No folder walk: the listing stays cheap.
fn art(roots: &Roots, grid: &Path, appid: u32, icon: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (slot, stem) in GRID {
        let found = ART_EXTS
            .iter()
            .map(|ext| grid.join(format!("{appid}{stem}{ext}")))
            .find(|p| p.is_file());
        if let Some(p) = found {
            out.insert(slot.to_owned(), home_relative(roots, &p));
        }
    }
    let pic = Path::new(unquote(icon));
    let ext = pic
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()));
    if pic.is_absolute() && ext.is_some_and(|e| ART_EXTS.contains(&e.as_str())) && pic.is_file() {
        out.insert("icon".to_owned(), home_relative(roots, pic));
    }
    out
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::resolve;

    /// The home's own link is no other spelling; any other link is noted.
    #[test]
    fn test_only_a_link_other_than_the_home_is_noted() {
        podstage_testkit::covers!("F-SRC-04");
        let dir = tempfile::Builder::new().prefix("desk-").tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("var/home/user/Games/Example")).unwrap();
        symlink(root.join("var/home"), root.join("home")).unwrap();
        symlink(root.join("var/home/user/Games"), root.join("shortcut")).unwrap();
        let home = (root.join("home/user"), root.join("var/home/user"));
        let mut linked = Vec::new();
        let text = |p: &str| root.join(p).to_string_lossy().into_owned();
        for spelled in ["home/user/Games/Example", "var/home/user/Games/Example"] {
            assert_eq!(
                resolve(&text(spelled), &home, &mut linked),
                root.join("var/home/user/Games/Example")
            );
        }
        assert!(linked.is_empty(), "{linked:?}");
        resolve(&text("shortcut/Example"), &home, &mut linked);
        assert_eq!(linked, [text("shortcut/Example")]);
    }
}
