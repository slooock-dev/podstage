//! Heroic Games Launcher as a source.
//!
//! Files read, under the first of `~/.config/heroic` and the Flatpak's
//! `~/.var/app/com.heroicgameslauncher.hgl/config/heroic` that holds
//! `gog_store/installed.json` or `sideload_apps/library.json`:
//!
//! - `gog_store/installed.json` `{"installed": [{appName, platform,
//!   install_path, is_dlc}]}`; titles from `store_cache/gog_library.json`
//!   (`{"games": [{app_name, title}]}`), else the install's
//!   `goggame-<appName>.info`. A Windows game starts the info file's primary
//!   play task (`path`, `workingDir`, `arguments`, relative to the install,
//!   matched case-insensitively); a Linux game starts `<install>/start.sh`.
//! - `sideload_apps/library.json` `{"games": [{app_name, title, install:
//!   {executable, platform}}]}`.
//! - `legendaryConfig/legendary/installed.json` (Epic) and
//!   `nile_config/nile/installed.json` (Amazon): rows only, blocked; these
//!   games start only through Heroic (online launch). Browser sideloads are
//!   blocked the same way.
//! - Settings: `GamesConfig/<appName>.json` `{appName: {...}}` over
//!   `config.json` `{"defaultSettings": {...}}`, key by key as Heroic merges
//!   them: `winePrefix`, `wineVersion {bin, name, type}`, `targetExe`,
//!   `launcherArgs`, `enviromentOptions [{key, value}]` (Heroic's spelling).
//!
//! A missing record file is a store without games. A record file or
//! `config.json` that cannot be read or parsed makes the whole source
//! unreadable; a broken `GamesConfig/<appName>.json` blocks that row; a
//! broken title list falls back to the info file. A GOG store (a Windows
//! game with a Proton `wineVersion`) gives `compat_tool`; another Wine
//! build makes a Wine-runner row (a copy only). Nothing here opens a file
//! for writing.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::heroic_task::{join, play_task, task_args};
use super::{
    CANNOT_READ, Cand, LINUX, MAX_RECORDS, MAX_SETTINGS_BYTES, MAX_STORE_BYTES, NOT_FOUND, Reader,
    UMU_PROTON, WINE_NOTE, clean_env, expand, fix_case, plain,
};
use crate::config::GameKind;
use crate::error::{Error, Result};
use crate::games::model::Roots;
use crate::run::Ctx;
use podstage_proto::Code;
use podstage_proto::api::GameSource;

const NAME: &str = GameSource::Heroic.as_str();
const ROOTS: [&str; 2] = [
    ".config/heroic",
    ".var/app/com.heroicgameslauncher.hgl/config/heroic",
];
const ONLY_HEROIC: &str = crate::tr_key!("starts only through Heroic");
const UNREADABLE: &str = crate::tr_key!("config not readable");
const TASK_OUTSIDE: &str = crate::tr_key!("its play task points outside the game folder");
const STORES: [&str; 4] = ["gog", "sideload", "legendary", "nile"];
/// Heroic's prefix when neither the game nor `config.json` names one.
const SHARED_PREFIX: &str = "Games/Heroic/Prefixes/shared";

fn record_file(store: &str) -> &'static str {
    match store {
        "gog" => "gog_store/installed.json",
        "sideload" => "sideload_apps/library.json",
        "legendary" => "legendaryConfig/legendary/installed.json",
        _ => "nile_config/nile/installed.json",
    }
}

fn role(store: &str) -> &'static str {
    match store {
        "gog" => "GOG library",
        "sideload" => "sideload library",
        "legendary" => "Epic library",
        _ => "Amazon library",
    }
}

/// The rows of every installed GOG and sideloaded game, Epic and Amazon
/// games as blocked rows; none without a Heroic folder.
pub(super) fn candidates(ctx: &Ctx) -> Result<Vec<Cand>> {
    let home = ctx
        .paths
        .home
        .as_deref()
        .ok_or_else(|| Error::new(Code::Invalid, "no home directory to find Heroic in"))?;
    let rd = Reader::new(NAME);
    let roots = Roots::resolve(&ctx.paths);
    let Some(root) = find_root(&rd, home)? else {
        return Ok(Vec::new());
    };
    let defaults = defaults(&rd, &root)?;
    let mut out = Vec::new();
    for store in STORES {
        let titles = titles(&rd, &root, store);
        for (app, rec) in records(&rd, &root, store)? {
            if let Some(c) = candidate(&rd, &root, store, &app, &rec, &titles, &defaults, &roots) {
                out.push(c);
            }
        }
    }
    out.sort_by_cached_key(|c| (c.name.to_lowercase(), c.key.clone()));
    Ok(out)
}

/// The first root holding GOG or sideload records: a root Heroic left with
/// settings only must not hide the other install.
fn find_root(rd: &Reader, home: &Path) -> Result<Option<PathBuf>> {
    for rel in ROOTS {
        let root = home.join(rel);
        for store in ["gog", "sideload"] {
            if rd.is_file(&root.join(record_file(store)), role(store))? {
                return Ok(Some(root));
            }
        }
    }
    Ok(None)
}

pub(super) fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(super) fn dicts(v: Option<&Value>) -> Vec<&Value> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter(|x| x.is_object()).collect())
        .unwrap_or_default()
}

/// `app` names a file in `GamesConfig` and stays inside it.
fn safe(app: &str) -> bool {
    !app.is_empty() && !app.contains(['/', '\0']) && app != "." && app != ".."
}

/// `(appName, record)` of the store's installed games, DLCs left out.
fn records(rd: &Reader, root: &Path, store: &str) -> Result<Vec<(String, Value)>> {
    let r = role(store);
    let Some(data) = rd.json(&root.join(record_file(store)), MAX_STORE_BYTES, r)? else {
        return Ok(Vec::new());
    };
    let shape = |ok: bool| {
        if ok {
            Ok(())
        } else {
            Err(rd.fail(r, "not the expected JSON shape"))
        }
    };
    let mut out: Vec<(String, Value)> = Vec::new();
    match store {
        "gog" => {
            shape(data.is_object())?;
            for rec in dicts(data.get("installed")) {
                if !truthy(rec.get("is_dlc")) {
                    out.push((str_of(rec, "appName").to_owned(), rec.clone()));
                }
            }
        }
        "sideload" => {
            shape(data.is_object())?;
            for rec in dicts(data.get("games")) {
                if rec.get("is_installed") != Some(&Value::Bool(false)) {
                    out.push((str_of(rec, "app_name").to_owned(), rec.clone()));
                }
            }
        }
        "legendary" => {
            let Some(map) = data.as_object() else {
                return Err(rd.fail(r, "not the expected JSON shape"));
            };
            for (k, rec) in map {
                if rec.is_object() && !truthy(rec.get("is_dlc")) {
                    out.push((k.clone(), rec.clone()));
                }
            }
        }
        _ => {
            shape(data.is_array())?;
            for rec in dicts(Some(&data)) {
                out.push((str_of(rec, "id").to_owned(), rec.clone()));
            }
        }
    }
    out.retain(|(app, _)| safe(app));
    if out.len() > MAX_RECORDS {
        return Err(rd.fail(r, format!("more than {MAX_RECORDS} records")));
    }
    Ok(out)
}

/// Python truthiness of a JSON value, as the records use `is_dlc`.
pub(super) fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// App name to title; a title file that cannot be read gives none (the
/// rows fall back to the info file or the app name).
fn titles(rd: &Reader, root: &Path, store: &str) -> BTreeMap<String, String> {
    let (file, id_key) = match store {
        "gog" => ("store_cache/gog_library.json", "app_name"),
        "nile" => ("nile_config/nile/library.json", "id"),
        _ => return BTreeMap::new(),
    };
    let Ok(Some(data)) = rd.json(&root.join(file), MAX_STORE_BYTES, "title list") else {
        return BTreeMap::new();
    };
    let list = if store == "gog" {
        dicts(data.get("games"))
    } else {
        dicts(Some(&data))
    };
    list.into_iter()
        .take(MAX_RECORDS * 2)
        .map(|g| {
            let title = if store == "gog" {
                str_of(g, "title")
            } else {
                g.get("product").map_or("", |p| str_of(p, "title"))
            };
            (str_of(g, id_key).to_owned(), title.to_owned())
        })
        .collect()
}

/// `config.json`'s `defaultSettings`; a broken file is unreadable (every
/// row's prefix and Proton would be guessed).
fn defaults(rd: &Reader, root: &Path) -> Result<Map<String, Value>> {
    let Some(base) = rd.json(&root.join("config.json"), MAX_SETTINGS_BYTES, "settings")? else {
        return Ok(Map::new());
    };
    if !base.is_object() {
        return Err(rd.fail("settings", "not the expected JSON shape"));
    }
    Ok(base
        .get("defaultSettings")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default())
}

/// The game's settings over `defaults`; `None` for a broken
/// `GamesConfig/<app>.json`.
fn settings(rd: &Reader, root: &Path, app: &str, defaults: &Map<String, Value>) -> Option<Value> {
    let file = root.join("GamesConfig").join(format!("{app}.json"));
    let own = match rd.json(&file, MAX_SETTINGS_BYTES, "game settings") {
        Ok(own) => own,
        Err(_) => return None,
    };
    let mut merged = defaults.clone();
    if let Some(own) = own {
        if !own.is_object() {
            return None;
        }
        if let Some(inner) = own.get(app).and_then(Value::as_object) {
            merged.extend(inner.clone());
        }
    }
    Some(Value::Object(merged))
}

fn env_of(settings: &Value) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    for v in dicts(settings.get("enviromentOptions")) {
        let key = str_of(v, "key").trim();
        if let (false, Some(value)) = (key.is_empty(), v.get("value").and_then(Value::as_str)) {
            env.insert(key.to_owned(), value.to_owned());
        }
    }
    clean_env(env)
}

/// `rel` below `root`, matched case-insensitively (GOG's paths come from
/// Windows).
/// `bad` is set when a folder on the way cannot be listed: the row is
/// then blocked, not matched against a partial listing.
fn ci(root: &str, rel: &str, bad: &mut bool) -> String {
    let path = format!("{root}/{}", rel.replace('\\', "/"));
    fix_case(&path).unwrap_or_else(|_| {
        *bad = true;
        path
    })
}

/// Whether the play task path `rel` leads out of the install folder
/// `root`, by `..` or through a link. The info file lies in the game folder,
/// which the game can rewrite.
fn leaves(root: &str, rel: &str) -> bool {
    let rel = rel.replace('\\', "/");
    if Path::new(&rel)
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return true;
    }
    let mut unread = false;
    let path = ci(root, &rel, &mut unread);
    match (fs::canonicalize(path), fs::canonicalize(root)) {
        (Ok(real), Ok(root)) => !real.starts_with(root),
        _ => false,
    }
}

fn parent(path: &str) -> String {
    Path::new(path)
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A Linux (`native`) or Windows (`umu`, prefix in place) row.
#[allow(clippy::too_many_arguments)]
fn startable(
    key: &str,
    name: &str,
    linux: bool,
    target: &str,
    args: &str,
    workdir: &str,
    settings: &Value,
    roots: &Roots,
    home: &str,
) -> Cand {
    let found = target.starts_with('/') && Path::new(target).is_file();
    let mut c = Cand::new(
        key,
        name,
        if linux {
            GameKind::Native
        } else {
            GameKind::Umu
        },
    );
    c.target = target.to_owned();
    c.args = args.to_owned();
    c.workdir = workdir.to_owned();
    c.env = env_of(settings);
    if linux {
        c.runs_with = LINUX.to_owned();
        c.blocked = (!found).then(|| plain(NOT_FOUND));
        return c;
    }
    let prefix = match expand(roots, str_of(settings, "winePrefix").trim()) {
        p if p.is_empty() => format!("{home}/{SHARED_PREFIX}"),
        p => p,
    };
    let wine = settings.get("wineVersion");
    let bin = wine.map_or("", |w| str_of(w, "bin")).trim();
    let tool = if wine.map_or("", |w| str_of(w, "type")) == "proton" && !bin.is_empty() {
        // `bin` is <tool>/proton; the tool folder is the Proton.
        parent(&expand(roots, bin))
    } else {
        String::new()
    };
    c.compat_tool = tool.clone();
    c.wine_runner = tool.is_empty();
    c.runs_with = if tool.is_empty() {
        UMU_PROTON.to_owned()
    } else {
        Path::new(&tool)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    if tool.is_empty() {
        c.notes.push(plain(WINE_NOTE));
    }
    let found = found && prefix.starts_with('/') && Path::new(&prefix).is_dir();
    c.desktop_prefix = Some(prefix);
    c.blocked = (!found).then(|| plain(NOT_FOUND));
    c
}

#[allow(clippy::too_many_arguments)]
fn gog(
    rd: &Reader,
    key: &str,
    app: &str,
    rec: &Value,
    title: &str,
    settings: &Value,
    roots: &Roots,
    home: &str,
) -> Option<Cand> {
    let platform = str_of(rec, "platform").to_lowercase();
    if platform != "windows" && platform != "linux" {
        return None;
    }
    let mut bad = false;
    let install = expand(roots, str_of(rec, "install_path"));
    let override_exe = expand(roots, str_of(settings, "targetExe").trim());
    let launcher_args = str_of(settings, "launcherArgs");
    let info = if !install.is_empty() && platform == "windows" {
        let file = ci(&install, &format!("goggame-{app}.info"), &mut bad);
        rd.json(Path::new(&file), MAX_SETTINGS_BYTES, "game info")
            .unwrap_or_else(|_| {
                // The start is read from it: blocked, not "not found".
                bad |= override_exe.is_empty();
                None
            })
    } else {
        None
    };
    let info_name = info.as_ref().map_or("", |i| str_of(i, "name"));
    let install_name = Path::new(&install)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = [title, info_name, install_name.as_str(), app]
        .into_iter()
        .find(|n| !n.is_empty())
        .unwrap_or(app);
    if platform == "linux" {
        let target = if !override_exe.is_empty() {
            override_exe.clone()
        } else if install.is_empty() {
            String::new()
        } else {
            format!("{install}/start.sh")
        };
        let workdir = if override_exe.is_empty() {
            install
        } else {
            parent(&override_exe)
        };
        return Some(startable(
            key,
            name,
            true,
            &target,
            launcher_args,
            &workdir,
            settings,
            roots,
            home,
        ));
    }
    let task = info.as_ref().and_then(play_task);
    let args = join(&[&task_args(task), launcher_args]);
    let mut outside = false;
    let (target, workdir) = if !override_exe.is_empty() {
        let w = parent(&override_exe);
        (override_exe, w)
    } else if let (Some(task), false) = (task, install.is_empty()) {
        outside = ["path", "workingDir"]
            .iter()
            .any(|key| leaves(&install, str_of(task, key)));
        (
            ci(&install, str_of(task, "path"), &mut bad),
            ci(&install, str_of(task, "workingDir"), &mut bad),
        )
    } else {
        (String::new(), install)
    };
    let mut c = startable(
        key, name, false, &target, &args, &workdir, settings, roots, home,
    );
    if outside {
        c.blocked = Some(plain(TASK_OUTSIDE));
    }
    if bad {
        c.blocked = Some(plain(CANNOT_READ));
    }
    Some(c)
}

fn sideload(
    key: &str,
    app: &str,
    rec: &Value,
    settings: &Value,
    roots: &Roots,
    home: &str,
) -> Option<Cand> {
    let install = rec.get("install").cloned().unwrap_or(Value::Null);
    let platform = str_of(&install, "platform").to_lowercase();
    let name = [str_of(rec, "title"), app]
        .into_iter()
        .find(|n| !n.is_empty())
        .unwrap_or(app);
    if platform == "browser" {
        return Some(Cand::new(key, name, GameKind::Native).blocked(ONLY_HEROIC));
    }
    if platform != "windows" && platform != "linux" {
        return None;
    }
    let target = match expand(roots, str_of(settings, "targetExe").trim()) {
        t if t.is_empty() => expand(roots, str_of(&install, "executable").trim()),
        t => t,
    };
    let workdir = if target.is_empty() {
        String::new()
    } else {
        parent(&target)
    };
    Some(startable(
        key,
        name,
        platform == "linux",
        &target,
        str_of(settings, "launcherArgs"),
        &workdir,
        settings,
        roots,
        home,
    ))
}

/// An Epic or Amazon row: listed, never added.
fn foreign(key: &str, store: &str, app: &str, rec: &Value, title: &str, roots: &Roots) -> Cand {
    let (name, kind, target) = if store == "legendary" {
        let install = expand(roots, str_of(rec, "install_path"));
        let exe = str_of(rec, "executable");
        let target = if !install.is_empty() && !exe.is_empty() {
            format!("{install}/{exe}")
        } else {
            install
        };
        let name = [str_of(rec, "title"), app]
            .into_iter()
            .find(|n| !n.is_empty())
            .unwrap_or(app)
            .to_owned();
        let kind = if str_of(rec, "platform").to_lowercase() == "linux" {
            GameKind::Native
        } else {
            GameKind::Umu
        };
        (name, kind, target)
    } else {
        let target = expand(roots, str_of(rec, "path"));
        let folder = Path::new(&target)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = [title, folder.as_str(), app]
            .into_iter()
            .find(|n| !n.is_empty())
            .unwrap_or(app)
            .to_owned();
        (name, GameKind::Umu, target)
    };
    let mut c = Cand::new(key, &name, kind).blocked(ONLY_HEROIC);
    c.target = target;
    c
}

#[allow(clippy::too_many_arguments)]
fn candidate(
    rd: &Reader,
    root: &Path,
    store: &str,
    app: &str,
    rec: &Value,
    titles: &BTreeMap<String, String>,
    defaults: &Map<String, Value>,
    roots: &Roots,
) -> Option<Cand> {
    let key = format!("{NAME}:{store}:{app}");
    let title = titles.get(app).map_or("", String::as_str);
    if store == "legendary" || store == "nile" {
        return Some(foreign(&key, store, app, rec, title, roots));
    }
    let home = roots
        .host_home
        .as_deref()
        .map(|h| h.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Some(settings) = settings(rd, root, app, defaults) else {
        let name = [title, str_of(rec, "title"), app]
            .into_iter()
            .find(|n| !n.is_empty())
            .unwrap_or(app);
        return Some(Cand::new(&key, name, GameKind::Umu).blocked(UNREADABLE));
    };
    if store == "gog" {
        gog(rd, &key, app, rec, title, &settings, roots, &home)
    } else {
        sideload(&key, app, rec, &settings, roots, &home)
    }
}
