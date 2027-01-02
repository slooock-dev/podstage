//! A non-Steam game as the program uses it: the `[[game]]` entry parsed
//! once into typed values with every placeholder resolved, its Steam
//! shortcut identity and its id from a name (`ident`), its prefix folders
//! (`prefix`), which games a sandbox shows and leaves out (`leave`), and
//! the editor's entry, a stored one with a patch's fields (`patch`).
//!
//! The rules of an entry live in `config` (they also run at every load);
//! [`Game::parse`] applies them and then resolves. Paths of an entry:
//!
//! - `target`: any non-blank value; only an absolute one has a folder to
//!   mount. Kept byte for byte (stripped): the appid of a proton game
//!   hashes it.
//! - `workdir`, `prefix_path`, `mounts`, `own_files`, a path in
//!   `compat_tool`: absolute, `~`, `~/...`, or starting with
//!   `${HOST_HOME}` or `${SANDBOX_HOME}`.
//! - `art`, save pair `host`, `env` values, `args`: placeholders resolved,
//!   no form required here.
//! - `${PREFIX}`: only in a save pair's `sandbox` side, kept as written for
//!   the save plan, which resolves it against [`Prefix::root`].
//!
//! `~` and `${HOST_HOME}` resolve to the host home with its symlinks
//! resolved ([`Roots::host_home`]), `${SANDBOX_HOME}` to `/home/player`,
//! by text (`~` only at the start, the others anywhere). Another spelling
//! of the home would key another appid for a proton target and miss the
//! mounts of a library Steam lists by its resolved path, silently.

mod host_paths;
mod ident;
mod leave;
mod patch;
mod prefix;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use podstage_proto::api::GameSource;
use podstage_proto::{Code, GameId, Sid};
use regex::Regex;
use serde_json::{Map, Value};

use crate::config::{
    Art, Config, HOST_HOME_VAR, RawGame, SANDBOX_HOME, SANDBOX_HOME_VAR, SavePair, duplicate_ids,
    has_category_c, is_system_path, trim_space,
};
pub use crate::config::{GameKind as Kind, PrefixMode};
use crate::error::{Error, Result};
use crate::fsx;
use crate::paths::Paths;

pub use host_paths::{HostPath, PathUse};
pub use ident::{game_id64, shortcut_appid, shortcut_exe, slug, stub_path};
pub use leave::{Facts, GameFacts, Reason, Status, autostart, left_out, needs_library_rw, status};
pub use patch::merged;
pub(crate) use prefix::{COMPATDATA, UMU_DIR};
pub use prefix::{parallel_dir, prefix_dir};

/// The source an entry names as `source`; None for one that names none.
pub fn source_of(name: &str) -> Option<GameSource> {
    GameSource::ALL.iter().copied().find(|s| s.as_str() == name)
}

/// The folders a game entry resolves against; one value per process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roots {
    /// The home as the environment names it ([`Paths::home`]). An own file
    /// below it is keyed in the [`Roots::host_home`] spelling: a second
    /// spelling would key a second own copy.
    pub home: Option<PathBuf>,
    /// The home with its symlinks resolved: what `~` and `${HOST_HOME}`
    /// expand to. None: a value that needs it is refused.
    pub host_home: Option<PathBuf>,
    /// `data_dir/games`: shared prefixes at `<id>/prefix`.
    pub games_dir: PathBuf,
    /// `data_dir/locks`: prefix locks, mounted beside an outside prefix.
    pub locks_dir: PathBuf,
}

impl Roots {
    /// From the process's paths. Reads the home's symlinks once; a home
    /// that cannot be resolved (missing) is taken as written.
    pub fn resolve(paths: &Paths) -> Roots {
        Roots {
            home: paths.home.clone(),
            host_home: paths
                .home
                .as_ref()
                .map(|h| fs::canonicalize(h).unwrap_or_else(|_| h.clone())),
            games_dir: paths.games_dir(),
            locks_dir: paths.locks_dir(),
        }
    }

    /// `value` with its placeholders resolved by text: `~` or `~/...` at
    /// the start and `${HOST_HOME}` anywhere to the host home,
    /// `${SANDBOX_HOME}` anywhere to `/home/player`. `Code::Invalid` when
    /// it needs a host home that is not known or not UTF-8; the error
    /// carries no value.
    pub fn expand(&self, value: &str) -> Result<String> {
        let tilde = value == "~" || value.starts_with("~/");
        if !tilde && !value.contains(HOST_HOME_VAR) {
            return Ok(value.replace(SANDBOX_HOME_VAR, SANDBOX_HOME));
        }
        let home = self.host_home.as_deref().ok_or_else(|| {
            Error::new(
                Code::Invalid,
                "no home directory to expand ~ and ${HOST_HOME} in: set HOME to an absolute path",
            )
        })?;
        let home = home
            .to_str()
            .ok_or_else(|| Error::new(Code::Invalid, "the home directory is not UTF-8"))?;
        let value = match value.strip_prefix('~') {
            Some(rest) if tilde => format!("{home}{rest}"),
            _ => value.to_owned(),
        };
        Ok(value
            .replace(HOST_HOME_VAR, home)
            .replace(SANDBOX_HOME_VAR, SANDBOX_HOME))
    }
}

/// One own mount of an entry (`PATH[:rw]`), resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub path: PathBuf,
    pub writable: bool,
}

impl Mount {
    /// The mount resolves into a system path (`config::is_system_path`,
    /// `..` folded): bound, it would hide the session's own system or its
    /// HOME. The entry rules refuse such a path as written; a `~` form
    /// that only resolves there is caught here: `mounts::rows` never binds
    /// it, `mounts::hidden` names it, and `left_out` leaves the game out.
    pub fn hides_system(&self) -> bool {
        is_system_path(&self.path)
    }
}

/// The prefix a game runs in, resolved. Built only by [`Game::parse`]
/// and [`Game::sketch`] and read through its methods; no field can be set
/// afterwards. A game in another mode is the parse of its entry with that
/// mode (a changed `RawGame`): a mode or an owned flag set on a parsed game
/// would name the user's folder as this program's, and later areas move,
/// seed and delete what this program owns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefix {
    mode: PrefixMode,
    compat_dir: Option<String>,
    root: Option<String>,
    host: Option<HostPrefix>,
    lock_dir: Option<PathBuf>,
    from_env: bool,
}

impl Prefix {
    /// A prefix of mode `mode` that names no folder: [`Game::sketch`]'s
    /// for an entry whose prefix does not resolve.
    fn without_folders(mode: PrefixMode) -> Prefix {
        Prefix {
            mode,
            compat_dir: None,
            root: None,
            host: None,
            lock_dir: None,
            from_env: false,
        }
    }

    /// Stored in the entry, never derived (design 6.13).
    pub fn mode(&self) -> PrefixMode {
        self.mode
    }

    /// The compat data folder as the session sees it: Steam gets it as
    /// `STEAM_COMPAT_DATA_PATH`, umu-run as `WINEPREFIX`. Shared:
    /// `games/<id>/prefix`; desktop: `prefix_path`; parallel: the env
    /// prefix, else `compatdata/<appid>` (proton) or
    /// `~/Games/umu/podstage-<id>` (umu) below `/home/player`. None for
    /// native. A wrong value runs the game in an empty prefix and its saves
    /// seem lost.
    pub fn compat_dir(&self) -> Option<&str> {
        self.compat_dir.as_deref()
    }

    /// The Wine prefix root, `${PREFIX}` of the save pairs: `pfx/` below
    /// the compat folder for proton and a shared umu prefix, the folder
    /// itself for any other umu prefix. None for native.
    pub fn root(&self) -> Option<&str> {
        self.root.as_deref()
    }

    /// The host folder outside every sandbox HOME the game runs on, the
    /// user's included: a shared prefix (`games/<id>/prefix`, owned) or a
    /// desktop prefix (the user's folder, not owned). None for a parallel
    /// prefix, an env prefix and native. Mount rows, the prefix lock, the
    /// desktop scan and the leave-out rules read it: one of them missing
    /// it runs a second Wine server on the prefix, which corrupts it
    /// silently. What this program may move, seed or delete is
    /// [`prefix_dir`], never this.
    pub fn host_folder(&self) -> Option<&HostPrefix> {
        self.host.as_ref()
    }

    /// The prefix lock folder, mounted writable beside a host folder.
    pub fn lock_dir(&self) -> Option<&Path> {
        self.lock_dir.as_deref()
    }

    /// The folder comes from the env prefix key (R-GAM-12): the manifest
    /// passes it as the compat folder, not in `env`.
    pub fn from_env(&self) -> bool {
        self.from_env
    }
}

/// A prefix folder on the host outside every sandbox HOME. Whether this
/// program owns it is decided where the folder is chosen and stored with
/// it, never derived from the mode afterwards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPrefix {
    path: PathBuf,
    owned: bool,
}

impl HostPrefix {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// This program made the folder and keeps it (a shared prefix). False
    /// for the user's folder (a desktop prefix): Steam's `compatdata/<appid>`
    /// or any folder the user typed.
    pub fn owned(&self) -> bool {
        self.owned
    }
}

/// One game of the global list, parsed and resolved ([`Game::parse`]).
#[derive(Debug, Clone)]
pub struct Game {
    pub id: GameId,
    /// As written: the appid hashes it.
    pub name: String,
    pub kind: Kind,
    /// As [`resolve_target`] gives it, otherwise byte for byte.
    pub target: String,
    pub args: String,
    /// None: the target's folder.
    pub workdir: Option<String>,
    /// Values resolved; the prefix key stays (see [`Prefix::from_env`]).
    pub env: BTreeMap<String, String>,
    /// A tool name, a tool folder (absolute), or empty for the default.
    pub compat_tool: String,
    /// Private, so a game exists only through [`Game::parse`] or
    /// [`Game::sketch`] and keeps the prefix it resolved; read through
    /// [`Game::prefix`].
    prefix: Prefix,
    pub mounts: Vec<Mount>,
    pub art: Art,
    /// Compiled once per parse, within the compile limits of `config`
    /// (program 1 MiB, DFA cache 1 MiB, nesting 32).
    pub host_lock: Option<Regex>,
    /// `host` resolved; `sandbox` resolved except `${PREFIX}`.
    pub saves: Vec<SavePair>,
    /// Absolute, `..` folded, in the resolved home's spelling; blank
    /// lines dropped.
    pub own_files: Vec<PathBuf>,
    pub desktop_appid: u32,
    pub source: String,
    pub source_ref: String,
    pub proton_drift_ok: bool,
    pub save_sync: bool,
}

impl Game {
    /// The one validation of an entry (`RawGame::check`, the rules a load
    /// runs too), then every placeholder resolved against `roots`.
    /// `Code::Invalid` with `fields` keyed below the entry (`mounts[0]`),
    /// or for a home that is needed and not known.
    pub fn parse(raw: &RawGame, roots: &Roots) -> Result<Game> {
        let host_lock = raw.checked()?;
        Game::resolve(raw, roots, host_lock, false)
    }

    /// `raw` resolved as [`Game::parse`] resolves it, without the entry
    /// rules (`RawGame::check`): a blank name or target, a relative path, a
    /// prefix mode the kind does not take and the rules of `host_lock`,
    /// `saves`, `env` and `compat_tool` are not looked at, `host_lock` is
    /// not compiled, and a prefix that does not resolve (a mode the kind
    /// does not take) has no folders. Only for a question about the folders
    /// of an entry the editor holds and has not saved (*Add file*,
    /// `ops::game_files::own_add`, after `RawGame::list_problems`): such a
    /// game may name a system path or no prefix, so a session, a save and a
    /// listing parse. Errors as [`Game::parse`] for a home that is needed
    /// and not known.
    pub fn sketch(raw: &RawGame, roots: &Roots) -> Result<Game> {
        Game::resolve(raw, roots, None, true)
    }

    /// The placeholders of `raw` resolved; `lenient` keeps a prefix that
    /// does not resolve as one without folders ([`Game::sketch`]).
    fn resolve(
        raw: &RawGame,
        roots: &Roots,
        host_lock: Option<Regex>,
        lenient: bool,
    ) -> Result<Game> {
        let x = |value: &str| roots.expand(trim_space(value));
        let target = resolve_target(&raw.target, roots)?;
        let workdir = match trim_space(&raw.workdir) {
            "" => None,
            w => Some(x(w)?),
        };
        let env = raw
            .env
            .iter()
            .map(|(k, v)| Ok((k.clone(), roots.expand(v)?)))
            .collect::<Result<_>>()?;
        let mounts = raw
            .mounts
            .iter()
            .map(|entry| {
                let (path, writable) = match entry.strip_suffix(":rw") {
                    Some(path) => (path, true),
                    None => (entry.as_str(), false),
                };
                Ok(Mount {
                    path: pure(&roots.expand(path)?),
                    writable,
                })
            })
            .collect::<Result<_>>()?;
        let art = Art {
            grid: x(&raw.art.grid)?,
            wide: x(&raw.art.wide)?,
            hero: x(&raw.art.hero)?,
            logo: x(&raw.art.logo)?,
            icon: x(&raw.art.icon)?,
        };
        let saves = raw
            .saves
            .iter()
            .map(|pair| {
                Ok(SavePair {
                    host: x(&pair.host)?,
                    sandbox: x(&pair.sandbox)?,
                })
            })
            .collect::<Result<_>>()?;
        let own_files = raw
            .own_files
            .iter()
            .map(|f| trim_space(f))
            .filter(|f| !f.is_empty())
            .map(|f| Ok(own_file(&x(f)?, roots)))
            .collect::<Result<_>>()?;
        let appid = shortcut_appid(&shortcut_exe(raw.kind, &target, &raw.id), &raw.name);
        let prefix = match prefix::prefix(raw, roots, appid) {
            Err(_) if lenient => Prefix::without_folders(raw.prefix_mode),
            other => other?,
        };
        Ok(Game {
            prefix,
            id: raw.id.clone(),
            name: raw.name.clone(),
            kind: raw.kind,
            target,
            args: x(&raw.args)?,
            workdir,
            env,
            compat_tool: x(&raw.compat_tool)?,
            mounts,
            art,
            host_lock,
            saves,
            own_files,
            desktop_appid: raw.desktop_appid,
            source: raw.source.clone(),
            source_ref: raw.source_ref.clone(),
            proton_drift_ok: raw.proton_drift_ok,
            save_sync: raw.save_sync,
        })
    }

    /// The prefix the game runs in, as the parse resolved it.
    pub fn prefix(&self) -> &Prefix {
        &self.prefix
    }

    /// The shortcut's `Exe` field ([`shortcut_exe`]).
    pub fn exe(&self) -> String {
        shortcut_exe(self.kind, &self.target, &self.id)
    }

    /// Steam's shortcut appid ([`shortcut_appid`]).
    pub fn appid(&self) -> u32 {
        shortcut_appid(&self.exe(), &self.name)
    }

    /// The id `steam://rungameid/` takes ([`game_id64`]).
    pub fn id64(&self) -> u64 {
        game_id64(self.appid())
    }

    /// A proton game in the desktop Steam's prefix. The one test for it:
    /// the desktop Steam refusal, the own-prefix check and `library_rw`
    /// must agree on which games share the desktop install.
    pub fn takes_over(&self) -> bool {
        self.kind == Kind::Proton && self.prefix.mode() == PrefixMode::Desktop
    }

    /// The target as a host file whose existence says something: absolute
    /// and outside the session's own system. None otherwise.
    pub fn host_target(&self) -> Option<&Path> {
        let path = Path::new(&self.target);
        (path.is_absolute() && !is_system_path(path)).then_some(path)
    }

    /// Nothing is at [`Game::host_target`], links followed. A path that
    /// cannot be looked at (a folder without access, a mount that does not
    /// answer) is not gone. The one test for the start's leave-out, the
    /// entry status and the library: two tests would offer a game to start,
    /// or its entry to remove, that the other side judges differently.
    pub fn gone(&self) -> bool {
        self.host_target()
            .is_some_and(|p| fs::metadata(p).is_err_and(|e| fsx::absent(&e)))
    }
}

/// A written `target` as the game keeps it and the appid hashes it:
/// stripped first (`config::trim_space`), then resolved. In the other
/// order a host home that ends in a stripped character would lose it and
/// key another appid.
pub fn resolve_target(written: &str, roots: &Roots) -> Result<String> {
    roots.expand(trim_space(written))
}

/// Every game of `cfg` in its order, parsed: the entry rules and unique
/// ids, one compile per `host_lock`. Every problem at once, `Code::Invalid`
/// with `fields` keyed `game[i].<key>`. The rest of the config is the
/// loader's to check.
pub fn all(cfg: &Config, roots: &Roots) -> Result<Vec<Game>> {
    let mut games = Vec::with_capacity(cfg.games.len());
    let mut fields: Map<String, Value> = duplicate_ids(&cfg.games)
        .into_iter()
        .map(|(key, message)| (key, Value::String(message)))
        .collect();
    for (i, raw) in cfg.games.iter().enumerate() {
        match Game::parse(raw, roots) {
            Ok(game) => games.push(game),
            Err(e) => match e.extra.get("fields") {
                Some(Value::Object(own)) => fields.extend(
                    own.iter()
                        .map(|(k, v)| (format!("game[{i}].{k}"), v.clone())),
                ),
                _ => {
                    fields.insert(format!("game[{i}]"), Value::String(e.detail));
                }
            },
        }
    }
    if fields.is_empty() {
        return Ok(games);
    }
    let detail = fields
        .iter()
        .map(|(k, v)| format!("{k}: {}", v.as_str().unwrap_or_default()))
        .collect::<Vec<_>>()
        .join("; ");
    Err(Error::new(Code::Invalid, detail).with("fields", Value::Object(fields)))
}

/// The games sandbox `sid` shows: the global list in its order minus the
/// sandbox's `hidden_games`. `Code::NotFound` for an unknown sandbox.
pub fn shown(cfg: &Config, roots: &Roots, sid: &Sid) -> Result<Vec<Game>> {
    let sandbox = cfg
        .sandboxes
        .iter()
        .find(|s| &s.name == sid)
        .ok_or_else(|| {
            Error::new(Code::NotFound, format!("no sandbox {sid}")).with("sandbox", sid.as_str())
        })?;
    Ok(all(cfg, roots)?
        .into_iter()
        .filter(|g| sandbox.shows(&g.id))
        .collect())
}

/// An own file as a caller writes it (`~`, `${HOST_HOME}` and the other
/// placeholders resolved), in the spelling the entry keeps: the one key of
/// its copy. `Code::Invalid` with the field `path` for a blank value, one
/// with a character of Unicode category C, or one that is not absolute once
/// resolved. The error carries no value.
pub fn own_path(value: &str, roots: &Roots) -> Result<PathBuf> {
    let refuse = |why: &str| {
        let mut fields = Map::new();
        fields.insert("path".to_owned(), Value::String(why.to_owned()));
        Error::new(Code::Invalid, format!("path: {why}")).with("fields", Value::Object(fields))
    };
    let value = trim_space(value);
    if value.is_empty() || has_category_c(value) {
        return Err(refuse("must be a path"));
    }
    let path = roots.expand(value).map_err(|_| refuse("must be a path"))?;
    if !path.starts_with('/') {
        return Err(refuse("must be an absolute path"));
    }
    Ok(own_file(&path, roots))
}

/// An own file: `..` folded, the environment's spelling of the home
/// rewritten to the resolved one.
fn own_file(path: &str, roots: &Roots) -> PathBuf {
    let path = fold(Path::new(path));
    match (&roots.home, &roots.host_home) {
        (Some(home), Some(real)) => match path.strip_prefix(home) {
            Ok(rel) => fold(&real.join(rel)),
            Err(_) => path,
        },
        _ => path,
    }
}

/// `path` as `pathlib` writes it: no `.` part, no repeated or trailing
/// slash; `..` kept.
pub(crate) fn pure(path: &str) -> PathBuf {
    Path::new(path).components().collect()
}

/// [`pure`] with `..` folded against the part before it: the one fold of
/// [`fsx::fold`], which the walk to a path uses as well.
fn fold(path: &Path) -> PathBuf {
    fsx::fold(path)
}

/// The host folder a save pair is known by.
pub fn host_key(roots: &Roots, host: &str) -> PathBuf {
    let host = host.trim();
    let expanded = roots.expand(host).unwrap_or_else(|_| host.to_owned());
    fsx::fold(&PathBuf::from(expanded))
}

/// Adds the pair to `list`; a host folder already known gets the session
/// path in place, else one folder would sync under two pairs.
pub fn add_pair(
    roots: &Roots,
    list: &mut Vec<podstage_proto::api::SavePair>,
    pair: podstage_proto::api::SavePair,
) {
    let key = host_key(roots, &pair.host);
    match list.iter_mut().find(|p| host_key(roots, &p.host) == key) {
        Some(known) => known.sandbox = pair.sandbox,
        None => list.push(pair),
    }
}
