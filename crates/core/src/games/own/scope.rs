//! Where an own file may lie and how it is reached: the fence, the folders a
//! session of the sandbox mounts writable, and the walk below them.

use std::path::{Path, PathBuf};

use podstage_proto::{Code, Sid};
use rustix::io::Errno;

use crate::config::Config;
use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind, Place, Stop, Walked};
use crate::paths::Paths;
use crate::run::Ctx;

use super::super::model::{self, Game, Roots};
use super::super::mounts::{self, MountRow, Origin};
use super::super::places::{self, WRITES_UNREAD, Writable};
use super::{failed, forbidden, logged};

/// What the session of one sandbox shares with the host and what is
/// fenced. A scope belongs to its sandbox ([`Scope::sandbox`]) and has one
/// constructor; every own file function takes the sandbox from it.
///
/// The rows are the mount rows of every game the sandbox shows, the
/// sandbox's own `extra_mounts` and, with `library_rw`, what the session
/// mounts of the host Steam: each library's `steamapps` and the root's
/// `compatibilitytools.d`. An own file lies in a writable one of them.
///
/// The links are judged against every session's writable folders
/// ([`places::writable_here`], `writes`), not only this sandbox's: inside a
/// session every folder below a writable mount can be changed by a game,
/// links included, and a link another sandbox's session planted redirects
/// this one's walk the same. A folder missing there is a link the walk
/// follows, silently.
///
/// The fence is [`Fence`] with the `games` folder (the shared prefixes)
/// open.
#[derive(Debug, Clone)]
pub struct Scope {
    sandbox: Sid,
    fence: Fence,
    rows: Vec<MountRow>,
    writes: Writable,
}

/// The places a path a device or a config row named is never walked into:
/// the sandbox HOMEs ([`fence`]) and this program's folders
/// ([`Paths::program_folders`], the list the browse rules take too) except
/// one folder of them that stays open. A judge of [`fsx::walk`]
/// ([`Fence::judge`]).
#[derive(Debug, Clone)]
pub struct Fence {
    homes: Vec<PathBuf>,
    program: Vec<PathBuf>,
    open: PathBuf,
}

impl Fence {
    /// The fence of `cfg` with `open`, a folder of this program, left open.
    pub fn new(paths: &Paths, cfg: &Config, open: &Path) -> Fence {
        let program = paths
            .program_folders()
            .iter()
            .map(|dir| fsx::canonicalize_lax(dir))
            .collect();
        Fence {
            homes: fence(paths, cfg),
            program,
            open: fsx::canonicalize_lax(open),
        }
    }

    /// The fixed reason word when `path` lies in the fence, None when it
    /// does not. On the way a folder of this program that holds the open
    /// folder is passed through, never used.
    pub fn judge(&self, path: &Path, place: Place) -> Option<&'static str> {
        if self.homes.iter().any(|f| path.starts_with(f)) {
            Some("sandbox HOME")
        } else if self.program.iter().any(|f| path.starts_with(f))
            && !path.starts_with(&self.open)
            && !(place == Place::Way && self.open.starts_with(path))
        {
            Some("program folder")
        } else {
            None
        }
    }
}

impl Scope {
    /// The scope of `sandbox` as `cfg` has it. `Code::NotFound` for a
    /// sandbox the config does not have. While a sandbox has `library_rw`
    /// the host libraries are folders a session writes: a host Steam that
    /// cannot be found (no home to find Steam in, a root candidate that
    /// cannot be looked at) stops the scope. The answer is `Internal` with
    /// a text that names no path: a state of the host, not of the request,
    /// and a common code every route that takes a scope lists (`invalid`
    /// there carries the fields of a request). A library, the tools folder
    /// or the library list that cannot be read is [`Writable::unjudged`]
    /// (the list: `/`, no library can be named): an own file below it is
    /// refused with the reason, every other one goes on, and so does the
    /// start. A manifest that cannot be read leaves its library in the
    /// list and changes no mount.
    pub fn new(ctx: &Ctx, cfg: &Config, sandbox: &Sid) -> Result<Scope> {
        let entry = cfg
            .sandboxes
            .iter()
            .find(|s| &s.name == sandbox)
            .ok_or_else(|| Error::new(Code::NotFound, "no such sandbox"))?;
        let roots = Roots::resolve(&ctx.paths);
        let games = model::shown(cfg, &roots, sandbox)?;
        let mut rows: Vec<MountRow> = games.iter().flat_map(mounts::rows).collect();
        for mount in &entry.extra_mounts {
            let (path, writable) = match mount.strip_suffix(":rw") {
                Some(path) => (path, true),
                None => (mount.as_str(), false),
            };
            if let Ok(path) = roots.expand(path)
                && path.starts_with('/')
            {
                rows.push(MountRow {
                    path: Path::new(&path).components().collect(),
                    writable,
                    origin: Origin::Added,
                });
            }
        }
        let libraries = places::libraries_of(ctx, cfg)?;
        let writes = places::writable_with(ctx, cfg, &libraries)
            .map_err(|_| Error::new(Code::Internal, WRITES_UNREAD))?;
        if entry.library_rw {
            let paths = libraries.paths.iter();
            let written = paths.filter(|p| libraries.shared.as_ref() != Some(*p));
            rows.extend(written.map(|path| MountRow {
                path: path.clone(),
                writable: true,
                origin: Origin::Added,
            }));
        }
        Ok(Scope {
            sandbox: sandbox.clone(),
            fence: Fence::new(&ctx.paths, cfg, &ctx.paths.games_dir()),
            rows,
            writes,
        })
    }

    pub fn sandbox(&self) -> &Sid {
        &self.sandbox
    }

    /// The real path of the writable row `row` (links followed, each
    /// component judged before it is touched), its missing rest as
    /// written; None for a row that is refused or cannot be walked: it is
    /// not resolved, and no own file is reached from it. A row is a folder
    /// a walk to a file passes through, never used itself: it is judged as
    /// on the way at its end too, so a row of the whole data folder holds
    /// the shared prefixes and nothing else of it.
    fn row_real(&self, row: &Path) -> Option<PathBuf> {
        match fsx::walk(row, &|p, _| self.fence.judge(p, Place::Way), &[]) {
            Ok(Walked::Found(found)) => Some(found.real),
            Ok(Walked::Missing(path)) => Some(path),
            Ok(Walked::Refused(_)) | Err(_) => None,
        }
    }
}

/// The resolved folders nothing is read from or written to for a caller:
/// the folder of the sandbox HOMEs and every sandbox's own HOME (which may
/// lie anywhere). A HOME holds Steam's login and its own programs. A home
/// that cannot be named (no `~` target) is left out.
pub fn fence(paths: &Paths, cfg: &Config) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let homes = cfg.sandbox_root(paths).into_iter().chain(
        cfg.sandboxes
            .iter()
            .filter_map(|s| cfg.home_dir(paths, s).ok()),
    );
    for home in homes {
        let real = fsx::canonicalize_lax(&home);
        if !out.contains(&real) {
            out.push(real);
        }
    }
    out
}

/// Why `host`, an own file of `game`, gets no own copy; None when it does.
/// The copy is bound over the host file, so the file must lie in a folder
/// the session shares live (a writable row, a shared prefix included): in a
/// read-only row the sandbox's writes already land in its own overlay.
pub fn problem(game: &Game, host: &Path) -> Option<String> {
    let name = host.file_name().unwrap_or_default().to_string_lossy();
    if host.as_os_str().as_encoded_bytes().contains(&b':') {
        return Some(format!("own file {name}: ':' is not allowed in its path"));
    }
    let rows: Vec<_> = mounts::rows(game)
        .into_iter()
        .filter(|r| r.origin != Origin::Lock)
        .collect();
    if rows.iter().any(|r| r.writable && host.starts_with(&r.path)) {
        None
    } else if rows.iter().any(|r| host.starts_with(&r.path)) {
        Some(format!(
            "own file {name}: its folder is mounted read-only, writes there are already per sandbox"
        ))
    } else {
        Some(format!(
            "own file {name}: not in a folder the session shares live"
        ))
    }
}

/// [`problem`] of every own file of `game`, one line per file.
pub fn problems(game: &Game) -> Vec<String> {
    game.own_files
        .iter()
        .filter_map(|f| problem(game, f))
        .collect()
}

/// Where the host file of an own file is, reached without a link.
pub enum Located {
    Missing,
    /// A link or a folder at the host path.
    NotRegular,
    /// The host file's folder and its name: the file is opened from here.
    Regular {
        dir: Folder,
        name: std::ffi::OsString,
    },
}

/// The host file `host` of `game`, reached by [`fsx::walk`].
///
/// The writable rows of `scope` and of the game are resolved first, each
/// by its own walk ([`Scope::row_real`]). Then `host` is walked from `/`:
/// every candidate is judged against the fence (the sandbox HOMEs and this
/// program's folders) and the unjudged roots of the scope's writes (a
/// host library under `library_rw` that cannot be read) before it is
/// touched, so a refused path answers the one refusal whatever is on the
/// disk there, and nothing tells which names exist in it. A user's link
/// in front of the writable folders is followed and its target judged the
/// same way; below a folder any session writes ([`Scope`]) a link is not
/// followed (a game can plant one there). What was found is judged once
/// more on the path read back from its descriptor. The outermost writable
/// row holding the found path is the file's row: the file is that row's
/// real path plus the rest, no link in between.
///
/// `OwnRefused` when [`problem`] says so, the file lies in no writable row,
/// or the file is its row (a folder, or a row that is a single file).
/// `Forbidden` (one text, [`REFUSED`]) for a fenced path, a path below an
/// unjudged root, a link below a written folder, more than
/// [`fsx::LINKS_MAX`] links or a file where a folder is needed.
/// `OwnFailed` for any other error below the start, its errno in the extra
/// `errno`. `log` writes the reason of a refusal or a failure to the
/// service log; a polled caller passes false.
pub fn locate(game: &Game, host: &Path, scope: &Scope, log: bool) -> Result<Located> {
    if let Some(why) = problem(game, host) {
        return Err(Error::new(Code::OwnRefused, why));
    }
    let own_rows = mounts::rows(game);
    let rows: Vec<PathBuf> = scope
        .rows
        .iter()
        .chain(own_rows.iter())
        .filter(|r| r.writable)
        .filter_map(|r| scope.row_real(&r.path))
        .collect();
    fsx::failpoint::reached("own start", host);
    let refuse = |reason: &str| refused(scope, game, reason, log);
    let fail = |e| {
        let e = failed(e);
        if log { logged(scope, game, e) } else { e }
    };
    let judge = |p: &Path, place: Place| {
        scope
            .fence
            .judge(p, place)
            .or_else(|| scope.writes.unjudged_at(p).map(places::Unjudged::word))
    };
    let walked = fsx::walk(host, &judge, &scope.writes.folders);
    let (real, found) = match walked {
        Ok(Walked::Found(found)) => (found.real.clone(), Some(found)),
        Ok(Walked::Missing(path)) => (path, None),
        Ok(Walked::Refused(Stop::Judged(reason))) => return Err(refuse(reason)),
        Ok(Walked::Refused(Stop::Link)) => return Err(refuse("link below the shared folder")),
        Ok(Walked::Refused(Stop::Bound)) => return Err(refuse("more links than a walk follows")),
        Err(e) if e.raw_os_error() == Some(Errno::NOTDIR.raw_os_error()) => {
            return Err(refuse("a file where a folder is needed (ENOTDIR)"));
        }
        Err(e) => return Err(fail(e)),
    };
    let row = rows
        .iter()
        .filter(|w| real.starts_with(w))
        .min_by_key(|w| w.components().count())
        .ok_or_else(|| Error::new(Code::OwnRefused, "the file is in no shared folder"))?;
    let Some(found) = found else {
        return Ok(Located::Missing);
    };
    if real == *row {
        return Err(match found.kind {
            Kind::Dir => Error::new(Code::OwnRefused, "the own file is a folder"),
            _ => single_file(),
        });
    }
    match (found.kind, &found.name) {
        (Kind::Regular, Some(name)) => Ok(Located::Regular {
            dir: found.folder().map_err(fail)?,
            name: name.clone(),
        }),
        _ => Ok(Located::NotRegular),
    }
}

fn single_file() -> Error {
    Error::new(
        Code::OwnRefused,
        "the shared folder is a single file, not a folder holding the own file",
    )
}

/// The one text of a refusal of a path: a link below the shared folder, a
/// sandbox HOME, a folder of this program. The reason is in the service log
/// ([`refused`]), not in the answer: a signed-in device composes the path
/// itself and could use distinct answers to ask where the HOMEs lie.
const REFUSED: &str = crate::tr_key!("the file may not be used, the service log names the reason");

/// The refusal [`REFUSED`] and, with `log`, its reason, a fixed word, in the
/// log with the sandbox and the game. The line carries no path and no file
/// name.
fn refused(scope: &Scope, game: &Game, reason: &str, log: bool) -> Error {
    if log {
        log::warn!(
            "own file refused in sandbox {} for game {}: {reason}",
            scope.sandbox,
            game.id
        );
    }
    forbidden(REFUSED)
}
