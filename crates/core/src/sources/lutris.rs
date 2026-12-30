//! Lutris as a source.
//!
//! Files read, native roots `~/.local/share/lutris` (data) and
//! `~/.config/lutris` (config; the data root when it does not exist, as
//! Lutris falls back), else the Flatpak's
//! `~/.var/app/net.lutris.Lutris/{data,config}/lutris`:
//!
//! - `<config>/lutris.conf` `[lutris]`: `pga_path` and `runner_dir` replace
//!   `<data>/pga.db` and `<data>/runners`.
//! - `pga.db`, table `games` (`id, name, slug, runner, directory, installed,
//!   configpath`): rows with `installed = 1`.
//! - `<config>/games/<configpath>.yml`: `game.exe` (relative to `directory`;
//!   a Wine game's matched case-insensitively), `game.args`,
//!   `game.working_dir`, `game.prefix`, `wine.version`, `system.env`;
//!   `wine.version` falls back to `<config>/runners/wine.yml`, then to
//!   Lutris's default `ge-proton`.
//! - A Proton build is a folder named `wine.version` (or
//!   `<version>-x86_64`) holding a `proton` file in `<runners>/wine`,
//!   `<runners>/proton` or `~/.local/share/Steam/compatibilitytools.d`;
//!   `ge-proton` is the newest `GE-Proton<major>-<minor>` folder there, by
//!   version. Any other version, and `ge-proton` or a GE-Proton tag without
//!   a folder, is a Wine-runner row: umu's default Proton would run it,
//!   which is not what the desktop runs.
//! - Art: `<data>/coverart/<slug>.jpg` (grid), `<data>/banners/<slug>.jpg`
//!   (wide).
//!
//! No `pga.db` is no install. The database is opened read-only and
//! immutable: SQLite takes no lock and writes no journal, `-shm` or `-wal`
//! file beside it. An immutable read cannot see writes that are still in a
//! `-wal` file or in a hot `-journal` (Lutris is writing); a database with
//! one is `SourceUnreadable` ("pending writes") instead of a list that
//! misses them, silently. A `lutris.conf` or database that cannot be read
//! makes the source unreadable. A row is blocked with `game config missing`
//! (no game file), `config not readable` (a game or runner file that cannot
//! be read) or `Proton could not be looked up` (a tools folder that cannot).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::lutris_db::{self, Row};
use super::yaml::{self, Yaml};
use super::{
    CANNOT_READ, Cand, LINUX, MAX_SETTINGS_BYTES, MAX_YAML_BYTES, NO_CONFIG, NOT_FOUND, Reader,
    UMU_PROTON, WINE_NOTE, clean_env, expand, fix_case, list_names, note, plain,
};
use crate::config::GameKind;
use crate::error::{Error, Result};
use crate::games::model::Roots;
use crate::run::Ctx;
use podstage_proto::Code;
use podstage_proto::api::GameSource;

const NAME: &str = GameSource::Lutris.as_str();
const RUNNER_UNSUPPORTED: &str = crate::tr_key!("runner {runner} not supported");
const MISSING_CONFIG: &str = crate::tr_key!("game config missing");
const PROTON_UNKNOWN: &str = crate::tr_key!("Proton could not be looked up");
/// (data, config) below the home.
const INSTALLS: [(&str, &str); 2] = [
    (".local/share/lutris", ".config/lutris"),
    (
        ".var/app/net.lutris.Lutris/data/lutris",
        ".var/app/net.lutris.Lutris/config/lutris",
    ),
];
/// Lutris's default `wine.version`: umu with its newest GE-Proton.
const UMU_MANAGED: &str = "ge-proton";
const ART: [(&str, &str); 2] = [("grid", "coverart"), ("wide", "banners")];
struct Install {
    data: PathBuf,
    conf: PathBuf,
    db: PathBuf,
    runners: PathBuf,
}

/// The rows of every installed Lutris game; runners other than `linux`
/// and `wine`, and unreadable game files, as blocked rows; none without a
/// `pga.db`.
pub(super) fn candidates(ctx: &Ctx) -> Result<Vec<Cand>> {
    let home = ctx
        .paths
        .home
        .as_deref()
        .ok_or_else(|| Error::new(Code::Invalid, "no home directory to find Lutris in"))?;
    let rd = Reader::new(NAME);
    let roots = Roots::resolve(&ctx.paths);
    let Some(inst) = install(&rd, &roots, home)? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for row in lutris_db::rows(&rd, &inst.db)? {
        out.push(candidate(&rd, &row, &inst, &roots, home));
    }
    out.sort_by_cached_key(|c| (c.name.to_lowercase(), c.key.clone()));
    Ok(out)
}

/// `lutris.conf`'s `[lutris]` section as `key -> value`; empty without
/// the file. The INI forms of Python's configparser that matter here: `=`
/// or `:` as the delimiter, `#` and `;` comment lines, indented
/// continuation lines; a line that is none of them is an error.
fn settings(rd: &Reader, conf: &Path) -> Result<BTreeMap<String, String>> {
    let Some(text) = rd.text(&conf.join("lutris.conf"), MAX_SETTINGS_BYTES, "settings")? else {
        return Ok(BTreeMap::new());
    };
    let mut section = String::new();
    let mut last: Option<String> = None;
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if line.starts_with([' ', '\t']) && last.is_some() {
            continue;
        }
        if let Some(name) = trimmed.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            section = name.to_owned();
            last = None;
            continue;
        }
        if section.is_empty() {
            return Err(rd.fail("settings", "a line before the first section"));
        }
        let Some(at) = trimmed.find(['=', ':']) else {
            return Err(rd.fail("settings", "a line without a delimiter"));
        };
        let (k, v) = (
            trimmed[..at].trim().to_lowercase(),
            trimmed[at + 1..].trim(),
        );
        if section == "lutris" {
            out.insert(k.clone(), v.to_owned());
        }
        last = Some(k);
    }
    Ok(out)
}

/// The first install whose `pga.db` exists, native before Flatpak.
fn install(rd: &Reader, roots: &Roots, home: &Path) -> Result<Option<Install>> {
    for (data_rel, conf_rel) in INSTALLS {
        let data = home.join(data_rel);
        let mut conf = home.join(conf_rel);
        let conf_here = rd.is_dir(&conf, "settings folder")?;
        if !conf_here {
            conf = data.clone();
        }
        if !conf_here && !rd.is_dir(&data, "data folder")? {
            continue;
        }
        let cfg = settings(rd, &conf)?;
        let pick = |key: &str, default: PathBuf| match cfg.get(key).map(|v| v.trim()) {
            Some(v) if !v.is_empty() => PathBuf::from(expand(roots, v)),
            _ => default,
        };
        let found = Install {
            db: pick("pga_path", data.join("pga.db")),
            runners: pick("runner_dir", data.join("runners")),
            data,
            conf,
        };
        if rd.is_file(&found.db, "database")? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// The YAML file at `path`: `Ok(None)` when it does not exist, `Err` when
/// it exists and cannot be read or is in a form the reader refuses.
fn read_yaml(rd: &Reader, path: &Path) -> std::result::Result<Option<Yaml>, ()> {
    match rd.text(path, MAX_YAML_BYTES, "game file") {
        Ok(Some(text)) => yaml::read(&text).map(Some).map_err(|_| ()),
        Ok(None) => Ok(None),
        Err(_) => Err(()),
    }
}

fn val<'a>(map: &'a BTreeMap<String, Yaml>, key: &str) -> &'a str {
    match map.get(key) {
        Some(Yaml::Text(t)) => t.trim(),
        _ => "",
    }
}

/// The game's `wine.version`, else the runner's, else `ge-proton`. `None`
/// when `runners/wine.yml` exists and cannot be read: the game would
/// otherwise run on GE-Proton in a prefix the desktop runs with Wine.
fn version(rd: &Reader, cfg: &Yaml, conf: &Path) -> Option<String> {
    let own = val(cfg.section("wine"), "version");
    if !own.is_empty() {
        return Some(own.to_owned());
    }
    let runner = read_yaml(rd, &conf.join("runners/wine.yml")).ok()?;
    let v = runner
        .as_ref()
        .map_or("", |y| val(y.section("wine"), "version"));
    Some(if v.is_empty() { UMU_MANAGED } else { v }.to_owned())
}

/// `(major, minor)` of a `GE-Proton<major>-<minor>[-<tag>]` folder name.
fn ge_version(name: &str) -> Option<(u64, u64)> {
    let rest = name.strip_prefix("GE-Proton")?;
    let (major, rest) = rest.split_once('-')?;
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let (minor, tail) = rest.split_at(end);
    if major.is_empty() || !major.bytes().all(|b| b.is_ascii_digit()) || minor.is_empty() {
        return None;
    }
    let tag_ok = tail.is_empty()
        || tail.strip_prefix('-').is_some_and(|t| {
            !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        });
    if !tag_ok {
        return None;
    }
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// The Proton folder `version` names; `ge-proton`: the newest GE-Proton
/// folder by version (GE-Proton10-1 after GE-Proton9-20); `Ok(None)` for a
/// Wine build or nothing found. `Err` when a tools folder cannot be
/// listed (or is too large), or a `proton` file cannot be looked at (a
/// folder without access): the answer would depend on the part not seen.
fn proton(version: &str, bases: &[PathBuf]) -> std::result::Result<Option<PathBuf>, ()> {
    if version.contains('/') || version == "." || version == ".." {
        return Ok(None);
    }
    if version == UMU_MANAGED {
        let mut best: Option<((u64, u64), PathBuf)> = None;
        for base in bases {
            for name in list_names(base).map_err(|_| ())? {
                let Some(key) = ge_version(&name) else {
                    continue;
                };
                if has_proton(&base.join(&name))? && best.as_ref().is_none_or(|(b, _)| key > *b) {
                    best = Some((key, base.join(&name)));
                }
            }
        }
        return Ok(best.map(|(_, p)| p));
    }
    for base in bases {
        for name in [version.to_owned(), format!("{version}-x86_64")] {
            if has_proton(&base.join(&name))? {
                return Ok(Some(base.join(&name)));
            }
        }
    }
    Ok(None)
}

/// Whether `dir` holds a `proton` file. Missing is `false`; a file that
/// cannot be looked at is `Err`, not "not there".
fn has_proton(dir: &Path) -> std::result::Result<bool, ()> {
    match std::fs::metadata(dir.join("proton")) {
        Ok(m) => Ok(m.is_file()),
        Err(e) if crate::fsx::absent(&e) => Ok(false),
        Err(_) => Err(()),
    }
}

/// A prefix folder that cannot be looked at counts: the row then names it
/// and is blocked as unreadable.
fn is_prefix(p: &Path) -> bool {
    match super::dir_at(&p.join("drive_c")) {
        Ok(drive) => drive && p.join("user.reg").exists(),
        Err(()) => true,
    }
}

/// The prefix above `exe`, as Lutris finds one when the game names none
/// (`lutris/util/wine/prefix.py`).
fn find_prefix(exe: &str) -> String {
    if !exe.starts_with('/') {
        return String::new();
    }
    for dir in Path::new(exe).ancestors().skip(1) {
        for p in [dir.to_path_buf(), dir.join("prefix"), dir.join("pfx")] {
            if is_prefix(&p) {
                return p.to_string_lossy().into_owned();
            }
        }
    }
    String::new()
}

fn art(data: &Path, slug: &str) -> BTreeMap<String, String> {
    if slug.is_empty() || slug.contains('/') {
        return BTreeMap::new();
    }
    ART.iter()
        .filter_map(|(slot, folder)| {
            let file = data.join(folder).join(format!("{slug}.jpg"));
            file.is_file()
                .then(|| ((*slot).to_owned(), file.to_string_lossy().into_owned()))
        })
        .collect()
}

fn candidate(rd: &Reader, row: &Row, inst: &Install, roots: &Roots, home: &Path) -> Cand {
    let key = format!("{NAME}:{}", row.id);
    let name = [row.name.as_str(), row.slug.as_str(), key.as_str()]
        .into_iter()
        .find(|n| !n.is_empty())
        .unwrap_or("")
        .to_owned();
    let art = art(&inst.data, &row.slug);
    let kind = if row.runner == "linux" {
        GameKind::Native
    } else {
        GameKind::Umu
    };
    if row.runner != "linux" && row.runner != "wine" {
        let reason = if row.runner.is_empty() {
            "none"
        } else {
            row.runner.as_str()
        };
        let mut c = Cand::new(&key, &name, GameKind::Native);
        c.blocked = Some(note(RUNNER_UNSUPPORTED, &[("runner", reason)]));
        c.art = art;
        return c;
    }
    let cfg = match row.configpath.as_str() {
        "" => Err(MISSING_CONFIG),
        p if p.contains('/') => Err(NO_CONFIG),
        name => {
            let file = inst.conf.join("games").join(format!("{name}.yml"));
            match read_yaml(rd, &file) {
                Ok(Some(cfg)) => Ok(cfg),
                Ok(None) => Err(MISSING_CONFIG),
                Err(()) => Err(NO_CONFIG),
            }
        }
    };
    let cfg = match cfg {
        Ok(cfg) => cfg,
        Err(why) => {
            let mut c = Cand::new(&key, &name, kind).blocked(why);
            c.art = art;
            return c;
        }
    };
    let game = cfg.section("game");
    let directory = expand(roots, &row.directory);
    let mut bad = false;
    let mut target = expand(roots, val(game, "exe"));
    if !target.is_empty() && !target.starts_with('/') && !directory.is_empty() {
        target = format!("{directory}/{target}");
    }
    if row.runner == "wine" {
        // Lutris matches a Wine game's exe case-insensitively (fix_path_case).
        match fix_case(&target) {
            Ok(fixed) => target = fixed,
            Err(()) => bad = true,
        }
    }
    let workdir = match expand(roots, val(game, "working_dir")) {
        w if !w.is_empty() => w,
        _ if target.starts_with('/') => Path::new(&target)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        _ => String::new(),
    };
    let env: BTreeMap<String, String> = cfg
        .section("system")
        .get("env")
        .and_then(|e| match e {
            Yaml::Map(m) => Some(m),
            Yaml::Text(_) => None,
        })
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| match v {
                    Yaml::Text(t) if !k.is_empty() => Some((k.clone(), t.clone())),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let found = target.starts_with('/') && Path::new(&target).is_file();
    let mut c = Cand::new(&key, &name, kind);
    c.target = target.clone();
    c.args = val(game, "args").to_owned();
    c.workdir = workdir;
    c.env = clean_env(env);
    c.art = art;
    if bad {
        c.blocked = Some(plain(CANNOT_READ));
        return c;
    }
    if kind == GameKind::Native {
        c.runs_with = LINUX.to_owned();
        c.blocked = (!found).then(|| plain(NOT_FOUND));
        return c;
    }
    let prefix = match expand(roots, val(game, "prefix")) {
        p if !p.is_empty() => p,
        _ => find_prefix(&target),
    };
    let bases = [
        inst.runners.join("wine"),
        inst.runners.join("proton"),
        home.join(crate::paths::steam_home::TOOLS),
    ];
    // A runner file or tools folder that cannot be read leaves the Proton
    // unknown: the row is blocked, not offered with another tool.
    let Some(wanted) = version(rd, &cfg, &inst.conf) else {
        c.blocked = Some(plain(NO_CONFIG));
        return c;
    };
    let Ok(tool) = proton(&wanted, &bases) else {
        c.blocked = Some(plain(PROTON_UNKNOWN));
        return c;
    };
    c.wine_runner = tool.is_none();
    c.compat_tool = tool
        .as_ref()
        .map(|t| t.to_string_lossy().into_owned())
        .unwrap_or_default();
    c.runs_with = tool.as_ref().and_then(|t| t.file_name()).map_or_else(
        || UMU_PROTON.to_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    if c.wine_runner {
        c.notes.push(plain(WINE_NOTE));
    }
    let found = found && prefix.starts_with('/') && Path::new(&prefix).is_dir();
    c.desktop_prefix = (!prefix.is_empty()).then_some(prefix);
    c.blocked = (!found).then(|| plain(NOT_FOUND));
    c
}
