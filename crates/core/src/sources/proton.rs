//! The Proton a start without Steam runs a game with (the runner's
//! choice), found from folders only: nothing here starts a program.
//!
//! A tool the entry names but the host does not have sets `problem`: the
//! runner refuses the start, because umu-run's fallback would run the
//! prefix on another Proton, silently.
//!
//! A sandbox HOME, an overlay upper, a host library's `steamapps` and the
//! host's tools folder are session places: their files are read through
//! [`fsx::beneath`] (from the folder the host computes, no link followed
//! below it, a regular file only). Read through a planted link, the first
//! line of a file outside would land in the build record a session reads.
//! Only the desktop Steam's own `config/` is read by path.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use podstage_proto::Code;

use crate::config::SANDBOX_HOME;
use crate::error::{Error, Result};
use crate::fsx::{self, Kind as Entry};
use crate::games::model::{Game, Kind};
use crate::run::Ctx;
use crate::steam::acf::Manifest;
use crate::steam::libraries::{self, InstalledApp, Libraries};
use crate::steam::vdf::Doc;

/// Steam's names of its own Proton tools and the `steamapps/common` folder
/// each installs to. Only a fallback: the installed manifests name the
/// folder, since Steam renames one when a branch leaves beta.
const OFFICIAL_FOLDERS: [(&str, &str); 5] = [
    ("proton_experimental", "Proton - Experimental"),
    ("proton_hotfix", "Proton Hotfix"),
    ("proton_11", "Proton 11.0"),
    ("proton_10", "Proton 10.0"),
    ("proton_9", "Proton 9.0 (Beta)"),
];
/// The pin of a new shared game when the host Steam names none.
pub(crate) const DEFAULT_TOOL: &str = "proton_experimental";
const COMPAT: [&str; 5] = [
    "InstallConfigStore",
    "Software",
    "Valve",
    "Steam",
    "CompatToolMapping",
];
const MAX_CONFIG_BYTES: u64 = 16 << 20;
const MAX_MANIFEST_BYTES: u64 = 1 << 20;

/// The Proton a start of a game runs: its session `path` (empty for none:
/// umu-run's own, or a native game), the `name` shown for it, and why it
/// cannot run (`problem`, empty when it can).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub path: String,
    pub name: String,
    pub problem: String,
}

fn resolved(path: &str, name: &str, problem: &str) -> Resolved {
    Resolved {
        path: path.to_owned(),
        name: name.to_owned(),
        problem: problem.to_owned(),
    }
}

/// The reason of a game whose chosen Proton is not on the host.
fn missing_text(name: &str) -> String {
    MISSING.replace("{tool}", name)
}

const MISSING: &str = "Proton {tool} is not installed on the host";
const UNKNOWN: &str = "Proton {tool} could not be looked up: a Steam library cannot be read";

/// Steam inside the session.
fn steam() -> String {
    format!("{SANDBOX_HOME}/.local/share/Steam")
}

/// No answer: a file or folder that decides cannot be read. It is not
/// "not installed". The text names the role and the reason, not the path.
fn no_answer(role: &str, why: impl std::fmt::Display) -> Error {
    Error::new(Code::NoAnswer, format!("{role}: {why}"))
}

/// One of Steam's own tools (`proton_*`, the Linux runtimes), which a
/// sandbox can run in another build than the host.
pub(crate) fn is_official(tool: &str) -> bool {
    let word = |t: &str| {
        !t.is_empty()
            && t.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    };
    if let Some(rest) = tool.strip_prefix("proton_") {
        return word(rest);
    }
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

/// The tool name of an official folder, empty for none.
fn tool_name(installdir: &str) -> String {
    match installdir {
        "Proton - Experimental" => return "proton_experimental".into(),
        "Proton Hotfix" => return "proton_hotfix".into(),
        _ => {}
    }
    // "Proton 9.0 (Beta)" is proton_9, "Proton 6.3" proton_63: Steam drops a
    // ".0" and the dot.
    let head = installdir.split(" (").next().unwrap_or("");
    let Some(version) = head.strip_prefix("Proton ") else {
        return String::new();
    };
    match version.split_once('.') {
        Some((major, minor))
            if !major.is_empty()
                && !minor.is_empty()
                && major.bytes().all(|b| b.is_ascii_digit())
                && minor.bytes().all(|b| b.is_ascii_digit()) =>
        {
            if minor == "0" {
                format!("proton_{major}")
            } else {
                format!("proton_{major}{minor}")
            }
        }
        _ => String::new(),
    }
}

fn official_folder(tool: &str) -> &'static str {
    OFFICIAL_FOLDERS
        .iter()
        .find(|(t, _)| *t == tool)
        .map_or("", |(_, folder)| folder)
}

/// An own file (the desktop Steam's `config/`) as bytes; `None` when it
/// does not exist, an error naming `role` otherwise.
fn read(path: &Path, limit: u64, role: &str) -> Result<Option<Vec<u8>>> {
    super::read_bounded(path, limit).map_err(|why| no_answer(role, why))
}

/// File `rel` below `base`, a session place, as bytes through
/// [`fsx::beneath`]; `None` when it does not exist, an error naming `role`
/// otherwise (a link on the way or at the file, no regular file).
fn read_beneath(base: &Path, rel: &str, limit: u64, role: &str) -> Result<Option<Vec<u8>>> {
    fsx::beneath::read(base, Path::new(rel), limit).map_err(|e| no_answer(role, e))
}

/// The sandbox Steam's settings below a HOME.
const SANDBOX_CONFIG: &str = ".local/share/Steam/config/config.vdf";

/// `{app id: tool name}` of the `CompatToolMapping` in the Steam config
/// `bytes` (None: no file, an empty mapping).
fn mapping(bytes: Option<Vec<u8>>, role: &str) -> Result<BTreeMap<String, String>> {
    let Some(bytes) = bytes else {
        return Ok(BTreeMap::new());
    };
    let doc = Doc::parse(&bytes).map_err(|_| no_answer(role, "does not parse"))?;
    let mut out = BTreeMap::new();
    for app in doc.keys(&COMPAT).unwrap_or_default() {
        let mut path = COMPAT.to_vec();
        path.extend([app, "name"]);
        if let Some(name) = doc.get(&path).filter(|n| !n.is_empty()) {
            out.insert(app.to_owned(), name.to_owned());
        }
    }
    Ok(out)
}

/// The Steam root and what is installed in its libraries.
struct Host {
    libs: Libraries,
}

impl Host {
    fn read(ctx: &Ctx) -> Result<Host> {
        Ok(Host {
            libs: libraries::host(ctx)
                .map_err(|_| no_answer("the desktop Steam's libraries", "cannot be read"))?,
        })
    }

    fn root(&self) -> Option<&Path> {
        self.libs.steam_root.as_deref()
    }

    /// The installed official `tool` with the folder it lies in: by
    /// manifest first, else the table's folder in any library.
    fn official(&self, tool: &str) -> Option<(&InstalledApp, PathBuf)> {
        let apps = || {
            self.libs
                .folders
                .iter()
                .flat_map(|l| {
                    l.apps
                        .iter()
                        .map(move |a| (a, l.common().join(&a.installdir)))
                })
                .filter(|(a, _)| a.is_tool)
        };
        apps()
            .find(|(a, _)| tool_name(&a.installdir) == tool)
            .or_else(|| {
                let folder = official_folder(tool);
                apps().find(|(a, _)| !folder.is_empty() && a.installdir == folder)
            })
    }

    /// The custom compat tools of the host: folders (or links to one) in
    /// `compatibilitytools.d`, sorted. No Steam, or no such folder, is no
    /// tool; a folder that cannot be listed is `NoAnswer`, not "no tool".
    fn custom_tools(&self) -> Result<Vec<String>> {
        match self.root() {
            Some(root) => custom_tools_in(root),
            None => Ok(Vec::new()),
        }
    }

    fn installed(&self, tool: &str) -> Result<bool> {
        Ok(if is_official(tool) {
            self.official(tool).is_some()
        } else {
            self.custom_tools()?.iter().any(|t| t == tool)
        })
    }
}

/// The custom compat tools of the Steam root `root`: folders (or links to
/// one) in `compatibilitytools.d`, sorted. No such folder is no tool; a
/// folder that cannot be listed is `NoAnswer`, not "no tool".
fn custom_tools_in(root: &Path) -> Result<Vec<String>> {
    let role = "the desktop Steam's tools folder";
    // Listed from the folder, never through a link of it; an entry that
    // is a link (a tool the user keeps elsewhere) counts when it leads to
    // a folder.
    let dir = root.join("compatibilitytools.d");
    let entries = match fsx::Folder::open_beneath(&dir, &[], false) {
        Ok(folder) => folder
            .entries()
            .and_then(Iterator::collect::<std::io::Result<Vec<_>>>)
            .map_err(|e| no_answer(role, e))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(no_answer(role, e)),
    };
    let mut names = Vec::new();
    for (name, kind) in entries {
        match kind {
            Entry::Dir => {}
            Entry::Link => match fs::metadata(dir.join(&name)) {
                Ok(m) if m.is_dir() => {}
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(no_answer(role, e)),
            },
            _ => continue,
        }
        if let Ok(name) = name.into_string() {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

/// The desktop Steam at `root` as a take-over reads it: its tool mapping
/// (`{app id: tool}`) and its custom tools. `NoAnswer` when either cannot
/// be read: an empty answer would block every shortcut as having no tool.
pub(crate) fn desktop_tools(root: &Path) -> Result<(BTreeMap<String, String>, BTreeSet<String>)> {
    let role = "the desktop Steam's tool mapping";
    let names = mapping(
        read(&root.join("config/config.vdf"), MAX_CONFIG_BYTES, role)?,
        role,
    )?;
    Ok((names, custom_tools_in(root)?.into_iter().collect()))
}

/// The pin of a new shared game: the host Steam's default compat tool
/// when it is installed, else `proton_experimental`.
pub fn default_pin(ctx: &Ctx) -> Result<String> {
    let host = Host::read(ctx)?;
    pin(&host)
}

fn pin(host: &Host) -> Result<String> {
    if let Some(root) = host.root() {
        let role = "the desktop Steam's tool mapping";
        let names = mapping(
            read(&root.join("config/config.vdf"), MAX_CONFIG_BYTES, role)?,
            role,
        )?;
        if let Some(tool) = names.get("0")
            && host.installed(tool)?
        {
            return Ok(tool.clone());
        }
    }
    Ok(DEFAULT_TOOL.to_owned())
}

/// The tool Steam maps an unpinned proton shortcut to in the sandbox at
/// `home`: its global default, else [`default_pin`]. A start without Steam
/// runs the Proton a Big Picture start runs, unless the sandbox's Steam
/// picks another one for the game.
pub fn default_tool(ctx: &Ctx, sandbox_home: &Path) -> Result<String> {
    let host = Host::read(ctx)?;
    default_for(&host, sandbox_home)
}

fn default_for(host: &Host, sandbox_home: &Path) -> Result<String> {
    let role = "the sandbox Steam's tool mapping";
    let bytes = read_beneath(sandbox_home, SANDBOX_CONFIG, MAX_CONFIG_BYTES, role)?;
    match mapping(bytes, role)?.remove("0") {
        Some(tool) => Ok(tool),
        None => pin(host),
    }
}

/// The folder of official `tool` installed in the own library of the
/// sandbox at `home` (a real folder, not the provisioner's link to the
/// host): its name below `steamapps/common`.
fn sandbox_own_tool(home: &Path, tool: &str) -> Result<Option<String>> {
    let list_role = "the sandbox Steam's app list";
    let steamapps = match fsx::beneath::find_dir(home, Path::new(".local/share/Steam/steamapps")) {
        Ok(Some(folder)) => folder,
        Ok(None) => return Ok(None),
        Err(e) => return Err(no_answer(list_role, e)),
    };
    let mut manifests: Vec<String> = steamapps
        .names()
        .map_err(|e| no_answer(list_role, e))?
        .into_iter()
        .filter_map(|n| n.into_string().ok())
        .filter(|n| n.starts_with("appmanifest_") && n.ends_with(".acf"))
        .collect();
    manifests.sort();
    let common = steamapps.open_dir(OsStr::new("common")).ok();
    for file in manifests {
        let read = steamapps.read_regular(OsStr::new(&file), MAX_MANIFEST_BYTES);
        let Some(bytes) = read.map_err(|e| no_answer("the sandbox Steam's app manifest", e))?
        else {
            continue;
        };
        // A manifest that does not parse is not this tool's.
        let Ok(manifest) = Manifest::parse(&bytes) else {
            continue;
        };
        let dir = manifest.installdir;
        if dir.is_empty() || (tool_name(&dir) != tool && dir != official_folder(tool)) {
            continue;
        }
        let is_dir = common.as_ref().is_some_and(|c| {
            c.lstat(OsStr::new(&dir))
                .is_ok_and(|m| m.is_some_and(|m| m.kind == Entry::Dir))
        });
        if is_dir {
            return Ok(Some(dir));
        }
    }
    Ok(None)
}

/// The Proton of `game` in the sandbox whose HOME is `sandbox_home`, for a
/// start without Steam. First hit:
///
/// 1. umu `PROTONPATH` in `env` (an absolute path is the folder; another
///    value is a umu-run keyword, no folder: umu-run resolves it). Steam
///    never reads `PROTONPATH`: a proton entry ignores it.
/// 2. an absolute `compat_tool` (`problem` when the folder is not there).
/// 3. a custom tool in the host's `compatibilitytools.d`.
/// 4. an official tool: the sandbox's own copy, else the host's library
///    folder (mounted at its own path).
/// 5. for a proton entry without `compat_tool`: [`default_tool`].
/// 6. else none (umu-run's own).
///
/// A missing official tool of a proton entry is no problem: Steam installs
/// it itself. `Err(NoAnswer)` when a folder or file that decides cannot be
/// read (the host's tools folder or tool mapping, a sandbox manifest, a
/// named tool folder): no answer is not "not installed", and the error
/// names the role, not the path.
pub fn resolve(ctx: &Ctx, game: &Game, sandbox_home: &Path) -> Result<Resolved> {
    if game.kind == Kind::Native {
        return Ok(resolved("", "Linux", ""));
    }
    let own = if game.kind == Kind::Umu {
        game.env.get("PROTONPATH").map_or("", |v| v.trim())
    } else {
        ""
    };
    if !own.is_empty() {
        return Ok(if own.starts_with('/') {
            resolved(own, &base_name(own), "")
        } else {
            resolved("", own, "")
        });
    }
    let mut tool = game.compat_tool.trim().to_owned();
    if tool.starts_with('/') {
        let name = base_name(&tool);
        let problem = match fs::metadata(&tool) {
            Ok(m) if m.is_dir() => String::new(),
            Ok(_) => missing_text(&name),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => missing_text(&name),
            Err(e) => return Err(no_answer("the named tool folder", e)),
        };
        return Ok(resolved(&tool, &name, &problem));
    }
    let host = Host::read(ctx)?;
    let steam = steam();
    if tool.is_empty() && game.kind == Kind::Proton {
        tool = default_for(&host, sandbox_home)?;
    }
    if tool.is_empty() {
        return Ok(resolved("", "UMU-Proton", ""));
    }
    if !is_official(&tool) {
        let found = host.custom_tools()?.contains(&tool);
        let problem = if found {
            String::new()
        } else {
            missing_text(&tool)
        };
        return Ok(resolved(
            &format!("{steam}/compatibilitytools.d/{tool}"),
            &tool,
            &problem,
        ));
    }
    if let Some(dir) = sandbox_own_tool(sandbox_home, &tool)? {
        return Ok(resolved(
            &format!("{steam}/steamapps/common/{dir}"),
            &tool,
            "",
        ));
    }
    if let Some((_, common)) = host.official(&tool) {
        return Ok(resolved(&common.to_string_lossy(), &tool, ""));
    }
    let folder = official_folder(&tool);
    if game.kind == Kind::Proton {
        // Where Steam installs it; unknown folder: nothing to hand over.
        let path = if folder.is_empty() {
            String::new()
        } else {
            format!("{steam}/steamapps/common/{folder}")
        };
        return Ok(resolved(&path, &tool, ""));
    }
    let folder = if folder.is_empty() { &tool } else { folder };
    Ok(resolved(
        &format!("{steam}/steamapps/common/{folder}"),
        &tool,
        &absent_text(&host, &tool),
    ))
}

/// Why a umu game's official tool is not there: not installed, or not
/// known because a library cannot be read (it may be installed in it).
fn absent_text(host: &Host, tool: &str) -> String {
    if host.libs.unreadable.is_empty() {
        missing_text(tool)
    } else {
        UNKNOWN.replace("{tool}", tool)
    }
}

fn base_name(path: &str) -> String {
    Path::new(path.trim_end_matches('/'))
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The host has tool `tool` installed: a umu start finds it. A library
/// that cannot be read is `NoAnswer`.
pub(crate) fn host_has(ctx: &Ctx, tool: &str) -> Result<bool> {
    Host::read(ctx)?.installed(tool)
}

/// The sandbox Steam's tool for shortcut `appid` (its `CompatToolMapping`
/// in the HOME `home`), empty for none. Only a tool name is taken: a value
/// with a `/`, `.` or `..` is no tool of a library and reads as none.
pub(crate) fn mapped_tool(home: &Path, appid: u32) -> Result<String> {
    let role = "the sandbox Steam's tool mapping";
    let bytes = read_beneath(home, SANDBOX_CONFIG, MAX_CONFIG_BYTES, role)?;
    let tool = mapping(bytes, role)?
        .remove(&appid.to_string())
        .unwrap_or_default();
    Ok(if tool.contains('/') || tool == "." || tool == ".." {
        String::new()
    } else {
        tool
    })
}

/// The first line of the `version` file of tool folder `rel` below `base`
/// without quotes, backslashes and control bytes, trimmed of spaces; empty
/// when missing, not UTF-8, no regular file, or reached through a link
/// below `base` ([`fsx::beneath`]: `base` is the folder the host computes,
/// opened by its path). Every build is read through this function: a
/// second normalisation would read as a changed build at every start,
/// silently.
pub(crate) fn read_build(base: &Path, rel: &Path) -> String {
    let Ok(Some(bytes)) = fsx::beneath::read(base, &rel.join("version"), MAX_MANIFEST_BYTES) else {
        return String::new();
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return String::new();
    };
    let line = text.split('\n').next().unwrap_or_default();
    line.chars()
        .filter(|c| *c != '"' && *c != '\\' && (*c as u32) > 0x1f)
        .collect::<String>()
        .trim_matches(' ')
        .to_owned()
}

/// The `version` line of `tool` as the sandbox `sc` (HOME `home`) runs
/// it, empty when unknown. Official: the sandbox's own install, else its
/// overlay upper of the host library holding it (without `library_rw`),
/// else that host library. Custom: the host's `compatibilitytools.d`.
pub(crate) fn tool_build(
    ctx: &Ctx,
    sc: &crate::config::SandboxConfig,
    home: &Path,
    tool: &str,
) -> Result<String> {
    if tool.is_empty() {
        return Ok(String::new());
    }
    let host = Host::read(ctx)?;
    if !is_official(tool) {
        // The tool's entry is opened by its path: a tool the user keeps
        // elsewhere behind a link of the tools folder is read there.
        return Ok(host
            .root()
            .map(|r| read_build(&r.join("compatibilitytools.d").join(tool), Path::new("")))
            .unwrap_or_default());
    }
    if let Some(dir) = sandbox_own_tool(home, tool)? {
        return Ok(read_build(
            home,
            &Path::new(".local/share/Steam/steamapps/common").join(dir),
        ));
    }
    let Some((app, common)) = host.official(tool) else {
        return Ok(String::new());
    };
    if !sc.library_rw
        && let Some(steamapps) = common.parent().and_then(Path::parent)
    {
        let upper = crate::sandbox::overlay::dirs(ctx, home, steamapps).upper;
        let base = ctx.paths.overlays_dir();
        let build = match upper.strip_prefix(&base) {
            Ok(rel) => read_build(&base, &rel.join("common").join(&app.installdir)),
            Err(_) => String::new(),
        };
        if !build.is_empty() {
            return Ok(build);
        }
    }
    // The library's `steamapps` by its path, the game folder below it with
    // no link followed.
    let steamapps = common.parent().and_then(Path::parent);
    Ok(match steamapps {
        Some(steamapps) => read_build(steamapps, &Path::new("common").join(&app.installdir)),
        None => String::new(),
    })
}

#[cfg(test)]
mod tests;
