//! Where a save pair's folders are and whether a session may sync them
//! (F-SAV-01, R-SAV-21, R-SAV-22): the session side a host folder maps to,
//! the placement rules that leave a game out of a start, and the verdict
//! on a host folder that is missing.
//!
//! Paths are compared by text, as 0.10 did: a pair's identity is
//! `[host_real, session path]` (R-SAV-08), and another spelling makes the
//! pair a new one.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use podstage_proto::Code;
use podstage_proto::session_files::Loose;

use crate::config::{
    GameKind, PREFIX_VAR, PrefixMode, SANDBOX_HOME, SANDBOX_HOME_VAR, SandboxConfig,
    is_system_path, trim_space,
};
use crate::error::Result;
use crate::fsx;
use crate::games::model::{Game, Roots};
use crate::games::mounts::{self, Origin};
use crate::games::places::{self, Reach};
use crate::i18n;
use crate::paths::Paths;

use super::plan::STAGING_ROOT;
use super::text::py_repr;
use super::vault::Vault;

/// Steam's folder below a HOME.
const STEAM_DIR: &str = ".local/share/Steam";
/// Folders of the sandbox HOME a session path may neither hold nor lie in:
/// Steam's data (its login) and this program's own files.
const SANDBOX_OWN: [&str; 3] = [STEAM_DIR, ".steam", ".local/share/podstage"];

/// A pair's host folder, `..` folded (the parse resolved its
/// placeholders).
pub fn host_path(host: &str) -> PathBuf {
    fsx::fold(Path::new(trim_space(host)))
}

/// `(prefix root, rest)` of a path below `<root>/drive_c/users/<name>`.
fn wine_user_path(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let parts: Vec<Component<'_>> = path.components().collect();
    (0..parts.len().saturating_sub(2)).find_map(|i| {
        let named = |j: usize, name: &str| parts[j].as_os_str() == name;
        (named(i, "drive_c") && named(i + 1, "users")).then(|| {
            (
                parts[..i].iter().collect(),
                parts[(i + 3).min(parts.len())..].iter().collect(),
            )
        })
    })
}

/// The session side a host folder maps to when the pair names none, as the
/// editors show it: inside a Wine user folder (proton, umu) the same folder
/// of the game's own prefix, user `steamuser`; inside one of the game's
/// folders the same path; below the host home the same place below
/// `${SANDBOX_HOME}`; any other path as it is.
pub fn default_sandbox_path(paths: &Paths, roots: &Roots, game: &Game, host: &str) -> String {
    let p = host_path(host);
    if let Some((_, rest)) = wine_user_path(&p)
        && game.kind != GameKind::Native
    {
        let rest = rest.to_string_lossy();
        let tail = if rest.is_empty() {
            String::new()
        } else {
            format!("/{rest}")
        };
        return format!("{PREFIX_VAR}/drive_c/users/steamuser{tail}");
    }
    let in_game_folder = mounts::rows(game)
        .iter()
        .filter(|r| !matches!(r.origin, Origin::Prefix | Origin::Lock))
        .any(|r| p.starts_with(&r.path));
    if !in_game_folder && p.is_absolute() {
        for home in [roots.host_home.as_ref(), paths.home.as_ref()]
            .into_iter()
            .flatten()
        {
            if let Ok(rel) = p.strip_prefix(home) {
                let rel = rel.to_string_lossy();
                return if rel.is_empty() {
                    "${SANDBOX_HOME}".to_owned()
                } else {
                    format!("${{SANDBOX_HOME}}/{rel}")
                };
            }
        }
    }
    p.to_string_lossy().into_owned()
}

/// The session side of pair `(host, sandbox)` of `game`: the written side
/// or the default, `${PREFIX}` replaced by the prefix root (empty for
/// native, which [`problems`] refuses), placeholders resolved, `..` folded.
pub fn sandbox_path(
    paths: &Paths,
    roots: &Roots,
    game: &Game,
    host: &str,
    sandbox: &str,
) -> Result<String> {
    let written = trim_space(sandbox);
    let raw = if written.is_empty() {
        default_sandbox_path(paths, roots, game, host)
    } else {
        written.to_owned()
    };
    let raw = raw.replace(PREFIX_VAR, game.prefix().root().unwrap_or(""));
    let expanded = roots.expand(&raw)?;
    Ok(fsx::fold(Path::new(&expanded))
        .to_string_lossy()
        .into_owned())
}

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// Why `p` cannot be a session side, None when it can. The engine hashes
/// and mirrors the whole folder: the sandbox HOME or a folder at or above
/// Steam's data would copy the logged-in Steam to the host. A Proton prefix
/// below `compatdata/<appid>/pfx/` is allowed. Lexical only.
fn session_path_problem(p: &Path, saves: &Path) -> Option<String> {
    let home = Path::new(SANDBOX_HOME);
    if home.starts_with(p) {
        return Some("holds the whole sandbox home".into());
    }
    let steam = home.join(STEAM_DIR);
    if let Ok(rest) = p.strip_prefix(&steam) {
        let parts: Vec<&OsStr> = rest.iter().collect();
        let prefix = parts.len() > 4
            && parts[0] == "steamapps"
            && parts[1] == "compatdata"
            && parts[3] == "pfx";
        if !prefix {
            return Some("lies in the sandbox Steam (only below a Proton prefix)".into());
        }
    } else if let Some(own) = SANDBOX_OWN.iter().find(|o| overlaps(p, &home.join(o))) {
        return Some(format!("overlaps the sandbox's {own}"));
    }
    if p.starts_with(STAGING_ROOT) {
        return Some(format!(
            "lies in the save sync staging folder {STAGING_ROOT}"
        ));
    }
    if overlaps(p, saves) {
        return Some(format!(
            "overlaps the save sync vaults ({})",
            saves.display()
        ));
    }
    if is_system_path(p) && !p.starts_with(home) {
        return Some("is a system path".into());
    }
    None
}

/// The writable folders of `extra_mounts` (`/path:rw`), read by the
/// parser a start mounts them by; an entry of no valid form is skipped
/// (the config refuses it at load).
fn writable_extra(paths: &Paths, sandbox: Option<&SandboxConfig>) -> Vec<PathBuf> {
    sandbox
        .into_iter()
        .flat_map(|s| &s.extra_mounts)
        .filter_map(|e| places::extra_entry(paths, e).ok().flatten())
        .filter_map(|(path, writable)| writable.then_some(path))
        .collect()
}

/// Why `game`'s pairs cannot be synced in `sandbox` (R-SAV-22), one line
/// per broken pair; a session start leaves such a game out. A session side
/// in a folder the session shares live with the host (the game's or the
/// sandbox's `:rw` mounts, a prefix on the host) is refused: the game would
/// write the host folder directly and the sync would act on a moving
/// target. A shared prefix is this program's folder and syncs through its
/// vault. With save sync on, a session side the session does not have
/// ([`Reach::has`]) is refused: the engine finds no folder there and syncs
/// nothing; with sync off nothing is bound or synced, and the rule stays
/// silent.
pub fn problems(
    paths: &Paths,
    roots: &Roots,
    reach: &Reach<'_>,
    sandbox: Option<&SandboxConfig>,
    game: &Game,
) -> Vec<String> {
    pair_problems(paths, roots, reach, sandbox, game)
        .into_iter()
        .map(|(_, line)| line)
        .collect()
}

/// [`problems`] with the index of the pair each line is about.
pub fn pair_problems(
    paths: &Paths,
    roots: &Roots,
    reach: &Reach<'_>,
    sandbox: Option<&SandboxConfig>,
    game: &Game,
) -> Vec<(usize, String)> {
    let own = game.prefix().mode() == PrefixMode::Shared;
    let mut shared: Vec<PathBuf> = mounts::rows(game)
        .into_iter()
        .filter(|r| r.writable && !(own && r.origin == Origin::Prefix))
        .map(|r| r.path)
        .collect();
    shared.extend(writable_extra(paths, sandbox));
    let homes: Vec<&PathBuf> = [roots.host_home.as_ref(), paths.home.as_ref()]
        .into_iter()
        .flatten()
        .collect();
    let saves = paths.saves_dir();
    let games = paths.games_dir();
    let mut out = Vec::new();
    for (i, pair) in game.saves.iter().enumerate() {
        let tag = format!("game {}, save folder {}", py_repr(game.id.as_str()), i + 1);
        let raw = trim_space(&pair.host);
        let host = if raw.is_empty() {
            PathBuf::new()
        } else {
            host_path(raw)
        };
        let shown = host.display();
        let why = if !host.is_absolute() {
            format!(
                "the host folder must be an absolute path (got {})",
                py_repr(&pair.host)
            )
        } else if host.to_string_lossy().contains(':') {
            format!("':' is not allowed in a save folder ({shown})")
        } else if is_system_path(&host) {
            format!("{shown} is a system path")
        } else if homes.iter().any(|h| h.starts_with(&host)) {
            format!("{shown} holds the whole host home")
        } else if overlaps(&host, &saves) {
            format!(
                "{shown} overlaps the save sync vaults ({})",
                saves.display()
            )
        } else if overlaps(&host, &games) {
            // A shared prefix is the session side of its pairs: as a host
            // folder it would sync with itself, or another game's prefix
            // would be written behind its lock.
            format!(
                "{shown} overlaps podstage's game prefixes ({})",
                games.display()
            )
        } else if pair.sandbox.contains(PREFIX_VAR) && game.kind == GameKind::Native {
            format!("{PREFIX_VAR} needs a Wine prefix, the game is native")
        } else {
            let at = Session {
                paths,
                roots,
                reach,
                game,
            };
            match at.problem(pair, &saves, &shared) {
                Some(why) => why,
                None => continue,
            }
        };
        out.push((i, format!("{tag}: {why}")));
    }
    out
}

/// Where a pair's session side is judged.
struct Session<'a> {
    paths: &'a Paths,
    roots: &'a Roots,
    reach: &'a Reach<'a>,
    game: &'a Game,
}

/// A session side outside the session, below the host home: `{fix}` is
/// the same folder below `${SANDBOX_HOME}`.
const UNREACHED_HOME: &str = crate::tr_key!(
    "{path} is not in the session, which has only the sandbox home and the folders it mounts; ~ is the host home; write {fix} for the sandbox home"
);
/// A session side outside the session elsewhere; `{var}` is
/// `${SANDBOX_HOME}`.
const UNREACHED: &str = crate::tr_key!(
    "{path} is not in the session, which has only the sandbox home and the folders it mounts; write the sandbox home as {var}"
);

impl Session<'_> {
    /// The session side's part of [`problems`] for one pair.
    fn problem(
        &self,
        pair: &crate::config::SavePair,
        saves: &Path,
        shared: &[PathBuf],
    ) -> Option<String> {
        let Session {
            paths, roots, game, ..
        } = *self;
        let sandbox = match sandbox_path(paths, roots, game, &pair.host, &pair.sandbox) {
            Ok(s) => s,
            Err(e) => return Some(e.detail),
        };
        let p = Path::new(&sandbox);
        if !sandbox.starts_with('/') {
            return Some(format!(
                "the session path must be an absolute path (got {})",
                py_repr(&pair.sandbox)
            ));
        }
        if sandbox.contains(':') {
            return Some(format!("':' is not allowed in a save folder ({sandbox})"));
        }
        if let Some(why) = session_path_problem(p, saves) {
            return Some(format!("{sandbox} {why}"));
        }
        if let Some(s) = shared.iter().find(|s| p.starts_with(s)) {
            return Some(format!(
                "{sandbox} lies in {}, which the session shares live with the host; \
             drop that share, save sync replaces it",
                s.display()
            ));
        }
        self.unreached(p)
    }

    /// Why the session side `p` (resolved, absolute) is not in the session,
    /// None when it is ([`Reach::has`]) or when the game does not sync
    /// (nothing is bound then, the rule is silent). `~` keeps naming the
    /// host home; the line says how to name the sandbox home instead. The
    /// lines are catalog keys; the English one is the problem text.
    fn unreached(&self, p: &Path) -> Option<String> {
        if !self.game.save_sync || self.reach.has(p) {
            return None;
        }
        let shown = p.display().to_string();
        let below_home = self
            .roots
            .host_home
            .as_deref()
            .and_then(|h| p.strip_prefix(h).ok())
            .map(|rel| rel.to_string_lossy().into_owned());
        Some(match below_home {
            Some(rel) if !rel.is_empty() => {
                let fix = format!("{SANDBOX_HOME_VAR}/{rel}");
                i18n::fill(UNREACHED_HOME, &[("path", &shown), ("fix", &fix)])
            }
            _ => i18n::fill(UNREACHED, &[("path", &shown), ("var", SANDBOX_HOME_VAR)]),
        })
    }
}

/// The pairs of `game` whose session side a session of `sandbox` does not
/// have, with why: the one placement rule a game write refuses. A pair
/// whose session side does not resolve (`${PREFIX}` without a prefix
/// root among them) is [`problems`]'s to report.
pub fn unreached(
    paths: &Paths,
    roots: &Roots,
    reach: &Reach<'_>,
    game: &Game,
) -> Vec<(usize, String)> {
    let at = Session {
        paths,
        roots,
        reach,
        game,
    };
    game.saves
        .iter()
        .enumerate()
        .filter_map(|(i, pair)| {
            let written = trim_space(&pair.sandbox);
            let raw = if written.is_empty() {
                default_sandbox_path(paths, roots, game, &pair.host)
            } else {
                written.to_owned()
            };
            if raw.contains(PREFIX_VAR) && game.prefix().root().is_none() {
                return None;
            }
            let side = sandbox_path(paths, roots, game, &pair.host, &pair.sandbox).ok()?;
            let p = Path::new(&side);
            if !p.is_absolute() || side.contains(':') {
                return None;
            }
            at.unreached(p).map(|why| (i, why))
        })
        .collect()
}

/// What a session start does with a host save folder that is no folder
/// (R-SAV-21).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Missing {
    /// Safe to make at the start.
    Create,
    /// Inside a Wine prefix without `drive_c`: a tree made ahead of Wine
    /// leaves a half prefix; the pair waits.
    Pending(String),
    /// Not a folder, missing although it synced before (an unmounted drive
    /// or a moved folder), or its nearest existing parent is no writable
    /// folder.
    Problem(String),
}

impl Missing {
    /// `create`, `pending`, `problem`: the status's word.
    pub fn word(&self) -> &'static str {
        match self {
            Missing::Create => "create",
            Missing::Pending(_) => "pending",
            Missing::Problem(_) => "problem",
        }
    }

    pub fn reason(&self) -> &str {
        match self {
            Missing::Create => "",
            Missing::Pending(r) | Missing::Problem(r) => r,
        }
    }
}

/// The verdict for host folder `host`, which is no folder; `synced`: its
/// pair has an agreed state for its current folders ([`pair_synced`]).
pub fn missing_host(host: &Path, synced: bool) -> Missing {
    if std::fs::metadata(host).is_ok() {
        return Missing::Problem("is not a folder".into());
    }
    if synced {
        return Missing::Problem(
            "is missing; it synced before, so it is not recreated empty \
             (unmounted drive or moved folder?)"
                .into(),
        );
    }
    if let Some((root, _)) = wine_user_path(host)
        && !root.join("drive_c").is_dir()
    {
        return Missing::Pending(
            "lies in a Wine prefix that is not set up yet (no drive_c)".into(),
        );
    }
    let mut base = host.parent().unwrap_or(host).to_path_buf();
    while std::fs::metadata(&base).is_err() {
        match base.parent() {
            Some(up) => base = up.to_path_buf(),
            None => break,
        }
    }
    if !base.is_dir() {
        return Missing::Problem(format!(
            "cannot be created: {} is not a folder",
            base.display()
        ));
    }
    let access = rustix::fs::Access::WRITE_OK | rustix::fs::Access::EXEC_OK;
    if rustix::fs::access(&base, access).is_err() {
        return Missing::Problem(format!(
            "cannot be created: {} is not writable",
            base.display()
        ));
    }
    Missing::Create
}

/// Whether pair `index` of the vault at `vault` has an agreed state for
/// `identity`. A state that cannot be read counts as synced: not knowing
/// must never make an empty host folder.
pub fn pair_synced(vault: &Path, index: usize, identity: &[String; 2]) -> bool {
    let state = match Vault::open(vault) {
        Ok(v) => v.state(),
        Err(e) if e.code == Code::NotFound => return false,
        Err(_) => return true,
    };
    let Ok(state) = state else {
        return true;
    };
    state.pairs.get(&index.to_string()).is_some_and(|e| {
        e.manifest.is_some()
            && e.identity
                .as_ref()
                .is_none_or(|i| *i == Loose::Typed(identity.clone()))
    })
}
