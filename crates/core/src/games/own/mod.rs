//! Own copies: a sandbox's copy of one host file of a game, bound over that
//! file at every start, and read and written as text by the surfaces.
//!
//! The copy lives at `own/<sandbox>/<game id>/<sha1(host path)[:12]>-<name>`,
//! made once from the host file and never refreshed (it holds the
//! sandbox's settings; a refresh would silently drop them). A second
//! spelling of one file would key a second copy, so every path goes through
//! [`model::own_path`] first.
//!
//! Nothing here follows a link below a folder this program owns. A game
//! can write in its shared folders and in its HOME, so a link it plants
//! must not turn a read or a write into one outside:
//!
//! - the host file is walked from `/` one component at a time
//!   ([`crate::fsx::walk`], see [`scope::locate`]): each candidate is
//!   judged against the fence before it is touched, a user's link in front
//!   of the session's writable folders is followed, one below them is not,
//!   and the file is opened with [`Folder::open_regular`] (`O_NOFOLLOW`,
//!   then `fstat` of the open file);
//! - the copy folder is `own/<sandbox>/<id>` below `own_dir`, opened the
//!   same way; the copy is written with [`Folder::write_atomic`]
//!   (`O_EXCL|O_NOFOLLOW` temp file, `renameat` in the folder) and read with
//!   [`Folder::open_regular`].
//!
//! A refusal text never carries a path: a device is told what is wrong, not
//! where.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use podstage_proto::api::OwnSource;
use podstage_proto::{Code, GameId, Sid};
use sha1::{Digest, Sha1};

use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind, Opened};
use crate::paths::Paths;
use crate::run::Ctx;

use super::model::{self, Game, Roots};

mod edit;
mod scope;
mod text;

pub use edit::{listed, read, write};
pub use scope::{Fence, Scope, fence, problem, problems};
pub use text::{TEXT_MAX, not_text};

use scope::{Located, locate};

/// One own file of a game in one sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnState {
    /// The host file, in the entry's spelling.
    pub host: PathBuf,
    pub copy: PathBuf,
    pub copied: bool,
    /// The host file is gone: neither a copy's source nor a bind target.
    pub desktop_missing: bool,
    /// A link or a folder at the host path: never bound, the session uses
    /// the host file.
    pub not_regular: bool,
    /// What keeps the file from getting a copy: [`problem`], a link on the
    /// way, a fenced folder, or a failure to look. None means live. The
    /// file's location is not examined further then, and `not_regular` and
    /// `desktop_missing` read false.
    pub problem: Option<String>,
}

impl OwnState {
    pub fn live(&self) -> bool {
        self.problem.is_none()
    }
}

/// An own file as the session mounts it: `copy` bound over `host`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bind {
    pub copy: PathBuf,
    pub host: PathBuf,
}

/// An own file read as text; `source` says whose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnText {
    pub host: PathBuf,
    pub text: String,
    pub size: u64,
    pub source: OwnSource,
    /// The file's line break: CRLF when it has one, else LF, else a lone CR
    /// (LF when the text has no line break).
    pub newline: &'static str,
}

/// The line the editor stores for a new own file: `~/...` inside the host
/// home, else the absolute path; `host` is the spelling that keys the copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedLine {
    pub line: String,
    pub host: PathBuf,
}

/// The name of the copy of `host`: `<sha1 of the path>[:12]-<file name>`.
/// The hash keeps two files of one name apart.
pub fn copy_name(host: &Path) -> OsString {
    let digest = Sha1::digest(host.as_os_str().as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let mut name = hex[..12].to_owned().into_bytes();
    name.push(b'-');
    name.extend_from_slice(host.file_name().unwrap_or_default().as_bytes());
    OsString::from_vec(name)
}

/// Where the copy of `host` lies, made or not.
pub fn copy_path(paths: &Paths, sandbox: &Sid, game: &GameId, host: &Path) -> PathBuf {
    paths
        .own_dir()
        .join(sandbox.as_str())
        .join(game.as_str())
        .join(copy_name(host))
}

/// The state of `game`'s own files in `sandbox`. Reads only. A file whose
/// location cannot be used (no shared folder, a link on the way, a fenced
/// folder, an I/O error) reads as not live with its problem; only a link or
/// a folder at the host path itself reads as `not_regular`.
pub fn state(ctx: &Ctx, scope: &Scope, game: &Game) -> Vec<OwnState> {
    let sandbox = scope.sandbox();
    game.own_files
        .iter()
        .map(|host| {
            let copy = copy_path(&ctx.paths, sandbox, &game.id, host);
            let copied = matches!(
                copy_folder(&ctx.paths, sandbox, &game.id, false)
                    .ok()
                    .flatten()
                    .and_then(|f| f.lstat(&copy_name(host)).ok().flatten()),
                Some(m) if m.kind == Kind::Regular
            );
            let (missing, odd, problem) = match locate(game, host, scope, false) {
                Ok(Located::Missing) => (true, false, None),
                Ok(Located::Regular { .. }) => (false, false, None),
                Ok(Located::NotRegular) => (false, true, None),
                Err(e) => (false, false, Some(e.detail)),
            };
            OwnState {
                host: host.clone(),
                copy,
                copied,
                desktop_missing: missing,
                not_regular: odd,
                problem,
            }
        })
        .collect()
}

/// The copy of `host`, made from the host file when it does not exist yet;
/// an existing copy is never refreshed. The one function that makes a copy:
/// the session start, the surfaces and the command line (which prints the
/// path) all call it. `Code::NotFound` for a file the game does not list,
/// `OwnRefused` for one that gets no copy or is gone with no copy,
/// `Forbidden` for a link in the way, `OwnFailed` for a failed copy.
pub fn ensure_copy(ctx: &Ctx, scope: &Scope, game: &Game, host: &Path) -> Result<PathBuf> {
    copy_from_host(ctx, scope, scope.sandbox(), game, host, false)
}

/// Copies the host file over the sandbox's copy again. A running session
/// keeps the old file until its next start (the copy is a new inode).
/// Refusals as [`ensure_copy`]; the host file must exist.
pub fn reset(ctx: &Ctx, scope: &Scope, game: &Game, host: &Path) -> Result<PathBuf> {
    copy_from_host(ctx, scope, scope.sandbox(), game, host, true)
}

fn copy_from_host(
    ctx: &Ctx,
    scope: &Scope,
    sandbox: &Sid,
    game: &Game,
    host: &Path,
    replace: bool,
) -> Result<PathBuf> {
    let at = Target::new(ctx, scope, sandbox, game, host)?;
    let name = copy_name(host);
    let copy = || -> Result<PathBuf> {
        let has_copy = at.has_copy(ctx, &name)?;
        if has_copy && !replace {
            return Ok(at.copy.clone());
        }
        // The source is checked before any folder is made.
        let Located::Regular { dir, name: file } = &at.located else {
            return Err(gone(has_copy));
        };
        let (src, meta) = match dir.open_regular(file).map_err(failed)? {
            Opened::Regular(f, m) => (f, m),
            Opened::Missing => return Err(gone(has_copy)),
            Opened::NotRegular => return Err(not_regular_desktop()),
        };
        let folder =
            copy_folder(&ctx.paths, sandbox, &game.id, true)?.ok_or_else(internal_folder)?;
        let mtime = meta.modified().map_err(failed)?;
        let mode = meta.permissions().mode() & 0o777;
        folder
            .write_atomic(&name, mode, |tmp| {
                io::copy(&mut &src, tmp)?;
                tmp.set_modified(mtime)
            })
            .map_err(failed)?;
        Ok(at.copy.clone())
    };
    copy().map_err(|e| logged(scope, game, e))
}

/// Deletes every copy of the removed game `game` in `sandbox`. A later
/// entry of the same id would otherwise start with the old copies, which
/// are never refreshed. A link at the game's folder is removed as a link;
/// nothing is followed.
pub fn drop_all(ctx: &Ctx, sandbox: &Sid, game: &GameId) -> Result<()> {
    let base = ctx.paths.own_dir();
    let parts = [OsStr::new(sandbox.as_str())];
    let folder = match Folder::open_beneath(&base, &parts, false) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) if is_link_error(&e) => return Err(forbidden("the own copies' folder is a link")),
        Err(e) => return Err(failed(e)),
    };
    folder.remove_all(OsStr::new(game.as_str())).map_err(failed)
}

/// Deletes the copy of the one own file `host` of `game` in `sandbox`, the
/// host file stays; false when there was none. A game save calls it for
/// each line it removes from the entry: a copy left behind would come back
/// stale when the file is listed again. A link at the copy is removed as a
/// link.
pub fn drop_one(ctx: &Ctx, sandbox: &Sid, game: &GameId, host: &Path) -> Result<bool> {
    let Some(folder) = copy_folder(&ctx.paths, sandbox, game, false)? else {
        return Ok(false);
    };
    folder.remove(&copy_name(host)).map_err(failed)
}

/// The binds of the own files of `games` (the kept games of a start, the
/// games `scope` was made with) in the scope's sandbox, each copy made on
/// first use, and one message per file left on the host's version. Podman
/// orders mounts by destination (parents first), so a file bind lands on
/// top of the folder bind that holds it. A host path that is a link or a
/// folder, or whose location holds a link, is never bound: the bind would
/// follow the link or hide a tree. A missing host file gets no bind and
/// its copy stays for its return. The messages name the file, not its
/// folder. The bind's target is a string the container runtime resolves
/// later, inside the container's root: a link planted after the check
/// above moves the bind only inside that session's own view, never on the
/// host.
///
/// Whatever concerns one file (a refusal, an error below the start, a
/// failed copy) is that file's message, its reason in the service log, and
/// the other files are bound: a game can make any of these happen to a
/// file it writes, and an error would stop every start of the sandbox. The
/// `Result` stays for the caller's sake; only a scope that cannot be built
/// ([`Scope::new`]) stops a start.
pub fn binds(ctx: &Ctx, scope: &Scope, games: &[Game]) -> Result<(Vec<Bind>, Vec<String>)> {
    let mut binds = Vec::new();
    let mut messages = Vec::new();
    for game in games {
        for host in &game.own_files {
            let name = host.file_name().unwrap_or_default().to_string_lossy();
            let refusal = match locate(game, host, scope, true) {
                Ok(Located::Regular { .. }) => None,
                Ok(Located::Missing) => Some("the file is gone on the host".to_owned()),
                Ok(Located::NotRegular) => Some("not a regular file".to_owned()),
                Err(e) => Some(e.detail),
            };
            let copy = match refusal {
                None => ensure_copy(ctx, scope, game, host).map_err(|e| e.detail),
                Some(why) => Err(why),
            };
            match copy {
                Ok(copy) => binds.push(Bind {
                    copy,
                    host: host.clone(),
                }),
                Err(why) => messages.push(format!("own copy of {name} not applied, {why}")),
            }
        }
    }
    Ok((binds, messages))
}

/// The line the editor's *Add file* adds for `path` to `entry` (the editor's
/// entry as it would be saved), checked and written nowhere. `Invalid` with
/// the field `path` for a path that is not absolute, a file the entry lists
/// already, one outside every folder the session shares live, one that lies
/// in the fence or behind a link, one that is a link or a folder, and one
/// whose way cannot be walked (a folder this user cannot search, the
/// errno's name in the text; the service log has the line of [`locate`]).
pub fn add(ctx: &Ctx, scope: &Scope, entry: &Game, path: &str) -> Result<AddedLine> {
    let roots = Roots::resolve(&ctx.paths);
    let host = model::own_path(path, &roots)?;
    if entry.own_files.contains(&host) {
        return Err(field("path", "the file is listed already"));
    }
    match scope::locate(entry, &host, scope, true) {
        Ok(Located::NotRegular) => {
            return Err(field(
                "path",
                "the file is a link or a folder on the host: the session never uses a copy of it",
            ));
        }
        Ok(_) => {}
        Err(e) if matches!(e.code, Code::Forbidden | Code::OwnRefused) => {
            return Err(field("path", &e.detail));
        }
        Err(e) if e.code == Code::OwnFailed => {
            let errno = e.extra.get("errno").and_then(|v| v.as_str());
            let why = format!(
                "the path cannot be walked ({})",
                errno.unwrap_or("no errno")
            );
            return Err(field("path", &why));
        }
        Err(e) => return Err(e),
    }
    let line = match roots.host_home.as_deref().map(|h| host.strip_prefix(h)) {
        Some(Ok(rel)) if rel.as_os_str().is_empty() => "~".to_owned(),
        Some(Ok(rel)) => format!("~/{}", rel.display()),
        _ => host.to_string_lossy().into_owned(),
    };
    Ok(AddedLine { line, host })
}

/// An own file of a game ready for use: listed, [`locate`]d, its copy named.
struct Target {
    located: Located,
    copy: PathBuf,
    sandbox: Sid,
    game: GameId,
}

impl Target {
    /// `host` must be an own file of `game`; a host file that is a link or
    /// a folder is `OwnRefused` (the session never uses a copy of it).
    fn new(ctx: &Ctx, scope: &Scope, sandbox: &Sid, game: &Game, host: &Path) -> Result<Target> {
        if !game.own_files.iter().any(|f| f == host) {
            return Err(Error::new(
                Code::NotFound,
                "the game lists no such own file",
            ));
        }
        let located = locate(game, host, scope, true)?;
        if let Located::NotRegular = located {
            return Err(not_regular_desktop());
        }
        Ok(Target {
            located,
            copy: copy_path(&ctx.paths, sandbox, &game.id, host),
            sandbox: sandbox.clone(),
            game: game.id.clone(),
        })
    }

    /// A regular copy exists. A copy that is a link or a folder is
    /// `Forbidden`; the folder is not made.
    fn has_copy(&self, ctx: &Ctx, name: &OsStr) -> Result<bool> {
        let Some(folder) = copy_folder(&ctx.paths, &self.sandbox, &self.game, false)? else {
            return Ok(false);
        };
        match folder.lstat(name).map_err(failed)? {
            None => Ok(false),
            Some(m) if m.kind == Kind::Regular => Ok(true),
            Some(_) => Err(not_regular_copy()),
        }
    }
}

/// `own/<sandbox>/<id>` opened below `own_dir`, a link on the way refused;
/// made when `create`, None while it does not exist and is not made.
fn copy_folder(
    paths: &Paths,
    sandbox: &Sid,
    game: &GameId,
    create: bool,
) -> Result<Option<Folder>> {
    let base = paths.own_dir();
    if create {
        Folder::own(&base).map_err(failed)?;
    }
    let parts = [OsStr::new(sandbox.as_str()), OsStr::new(game.as_str())];
    match Folder::open_beneath(&base, &parts, create) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.kind() == io::ErrorKind::NotFound && !create => Ok(None),
        Err(e) if is_link_error(&e) => Err(forbidden("the copy's folder is a link")),
        Err(e) => Err(failed(e)),
    }
}

/// A link (or a plain file) where a folder was expected.
fn is_link_error(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(code) if code == rustix::io::Errno::LOOP.raw_os_error()
        || code == rustix::io::Errno::NOTDIR.raw_os_error())
}

fn forbidden(what: &str) -> Error {
    Error::new(Code::Forbidden, what)
}

/// `OwnFailed` for `e`; the extra `errno` names its errno ([`fsx::errno_name`]).
fn failed(e: io::Error) -> Error {
    Error::new(Code::OwnFailed, format!("the own file failed: {e}"))
        .with("errno", fsx::errno_name(&e))
}

/// `e`, and for a failure (`OwnFailed`) a line in the service log with the
/// sandbox, the game and the errno's name: the answer names no path, the
/// line tells a person at the host what broke. No path in the line.
fn logged(scope: &Scope, game: &Game, e: Error) -> Error {
    if e.code == Code::OwnFailed {
        let errno = e.extra.get("errno").and_then(|v| v.as_str());
        log::warn!(
            "own file failed in sandbox {} for game {}: {}",
            scope.sandbox(),
            game.id,
            errno.unwrap_or("no errno")
        );
    }
    e
}

fn internal_folder() -> Error {
    Error::new(
        Code::Internal,
        "the copy folder is missing after it was made",
    )
}

fn not_regular_copy() -> Error {
    forbidden("the sandbox's copy is no regular file")
}

fn not_regular_desktop() -> Error {
    Error::new(
        Code::OwnRefused,
        "the file is a link or a folder on the host: the session never uses a copy of it",
    )
}

/// The host file is gone and, unless `has_copy`, there is no copy either.
fn gone(has_copy: bool) -> Error {
    Error::new(
        Code::OwnRefused,
        if has_copy {
            "the file is gone on the host"
        } else {
            "the file is gone on the host and has no copy in this sandbox"
        },
    )
}

fn field(key: &str, why: &str) -> Error {
    let mut fields = serde_json::Map::new();
    fields.insert(key.to_owned(), why.into());
    Error::new(Code::Invalid, format!("{key}: {why}")).with("fields", fields)
}
