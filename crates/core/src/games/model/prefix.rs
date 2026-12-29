//! The prefix a game runs in: its folders per mode and kind. Three
//! questions, three names: the folder this program owns for the game now
//! ([`prefix_dir`]), the folder a parallel prefix of the game has in a
//! sandbox ([`parallel_dir`]), and the host folder the game runs on, the
//! user's included (`Prefix::host_folder`).

use std::path::{Path, PathBuf};

use podstage_proto::Code;

use crate::config::{PrefixMode, RawGame, SANDBOX_HOME, env_prefix_key, trim_space};
use crate::error::{Error, Result};

use super::{Game, HostPrefix, Kind, Prefix, Roots, pure};

/// Steam's per-app compat data below a HOME; a parallel proton prefix is
/// `<COMPATDATA>/<appid>`.
pub(crate) const COMPATDATA: &str = ".local/share/Steam/steamapps/compatdata";
/// Below a HOME: the parallel umu prefixes, `<UMU_DIR>/podstage-<id>`, and
/// umu-run's own default folders beside them.
pub(crate) const UMU_DIR: &str = "Games/umu";

/// The host folder this program owns for `game` in its current mode, for
/// a sandbox whose HOME is `home`: shared `games/<id>/prefix` (the host
/// folder the parse stored as owned), parallel [`parallel_dir`]. None for
/// desktop (the user's folder), for every prefix the entry's env names,
/// and for native. Later areas move, seed and delete what this names: a
/// folder the user chose must never be one of them. `home` is a sandbox
/// HOME, which the config keeps off the host home and every folder above
/// it.
pub fn prefix_dir(home: &Path, game: &Game) -> Option<PathBuf> {
    let prefix = game.prefix();
    if prefix.from_env() {
        return None;
    }
    match prefix.mode() {
        PrefixMode::Shared => prefix
            .host_folder()
            .filter(|h| h.owned())
            .map(|h| h.path().to_path_buf()),
        PrefixMode::Parallel => parallel_dir(home, game),
        PrefixMode::Desktop | PrefixMode::None => None,
    }
}

/// The host folder a parallel prefix of `game` has in the sandbox whose
/// HOME is `home`, whatever the current mode: the target of a switch to
/// parallel. Proton, any mode: `compatdata/<appid>` below Steam's folder.
/// Umu: `Games/umu/podstage-<id>` while the game is in mode parallel, None
/// in the other modes. A switch asks with the game in its parallel form:
/// the entry with `prefix_mode = parallel` (a changed `RawGame`), parsed
/// by [`Game::parse`]; a parsed game's mode cannot be set. None for
/// native and while the env names the prefix: this program does not
/// choose that folder.
pub fn parallel_dir(home: &Path, game: &Game) -> Option<PathBuf> {
    if named_by_env(game) {
        return None;
    }
    match game.kind {
        Kind::Proton => Some(home.join(COMPATDATA).join(game.appid().to_string())),
        Kind::Umu if game.prefix().mode() == PrefixMode::Parallel => {
            Some(home.join(UMU_DIR).join(format!("podstage-{}", game.id)))
        }
        Kind::Umu | Kind::Native => None,
    }
}

/// The env prefix key of the game's kind holds a non-blank value.
fn named_by_env(game: &Game) -> bool {
    env_prefix_key(game.kind)
        .and_then(|key| game.env.get(key))
        .is_some_and(|value| !trim_space(value).is_empty())
}

/// The prefix of `raw`, resolved; the only place a [`Prefix`] is built.
/// `appid` keys a parallel proton prefix. The owned flag of the host
/// folder is set in the branch that chooses the folder. Textual: an env
/// prefix stays as written (resolved) and `pfx` is joined with one `/`,
/// so the folder Steam and umu-run get is the one the entry names; a
/// normalised spelling would differ from what a script of the user writes
/// into the same prefix.
pub(super) fn prefix(raw: &RawGame, roots: &Roots, appid: u32) -> Result<Prefix> {
    let mut p = Prefix {
        mode: raw.prefix_mode,
        compat_dir: None,
        root: None,
        host: None,
        lock_dir: None,
        from_env: false,
    };
    let proton = raw.kind == Kind::Proton;
    let (compat, root) = match (raw.kind, raw.prefix_mode) {
        (Kind::Native, _) => return Ok(p),
        (_, PrefixMode::Shared) => {
            let dir = roots.games_dir.join(raw.id.as_str()).join("prefix");
            let compat = text(&dir)?;
            p.host = Some(HostPrefix {
                path: dir,
                owned: true,
            });
            (compat.clone(), format!("{compat}/pfx"))
        }
        (_, PrefixMode::Desktop) => {
            let written = roots.expand(trim_space(&raw.prefix_path))?;
            let dir = pure(&written);
            let compat = text(&dir)?;
            p.host = Some(HostPrefix {
                path: dir,
                owned: false,
            });
            // A umu prefix is the Wine prefix itself, as written.
            let root = if proton {
                format!("{compat}/pfx")
            } else {
                written
            };
            (compat, root)
        }
        (_, PrefixMode::Parallel) => {
            let named = env_prefix_key(raw.kind)
                .and_then(|key| raw.env.get(key))
                .map(|v| trim_space(v))
                .filter(|v| !v.is_empty());
            let compat = match named {
                Some(value) => {
                    p.from_env = true;
                    roots.expand(value)?
                }
                None if proton => format!("{SANDBOX_HOME}/{COMPATDATA}/{appid}"),
                None => format!("{SANDBOX_HOME}/{UMU_DIR}/podstage-{}", raw.id),
            };
            let root = if proton {
                format!("{compat}/pfx")
            } else {
                compat.clone()
            };
            (compat, root)
        }
        (_, PrefixMode::None) => {
            return Err(Error::new(
                Code::Invalid,
                "prefix_mode: must be desktop, parallel or shared for kind proton and umu",
            ));
        }
    };
    p.compat_dir = Some(compat);
    p.root = Some(root);
    if p.host.is_some() {
        p.lock_dir = Some(roots.locks_dir.clone());
    }
    Ok(p)
}

/// `path` as UTF-8; `Code::Invalid` for a data folder that is not.
fn text(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::new(Code::Invalid, "the data folder is not UTF-8"))
}
