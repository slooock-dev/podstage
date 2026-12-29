//! Desktop processes that use a game's prefix (R-PLK-06), read from the
//! host's process table: a command line that matches the game's
//! `host_lock` pattern, or Wine running in a prefix folder outside every
//! sandbox HOME (its `STEAM_COMPAT_DATA_PATH` or `WINEPREFIX` resolves to
//! the folder or its `pfx/`). Two Wine servers on one prefix corrupt it.
//!
//! Left out: the processes of a running session, which show the same host
//! paths (descendants of the session container's init, or in its pid
//! namespace), and this program's own ancestors, whose environment it
//! inherits. The ancestor walk reads each parent from `stat` as bytes
//! ([`crate::sys::ProcStat`]): a command name that is no UTF-8 does not
//! end it, else a session's game would count as a desktop process. A
//! container init podman does not name, or that cannot be read, leaves its
//! processes counted as the desktop's: unknown is never "a session's".
//! Only what runs now is seen.

use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use podstage_proto::GameId;

use crate::games::model::Game;
use crate::paths;
use crate::podman::calls::{self, PsRow};
use crate::run::Ctx;
use crate::sys::ProcRead;

/// How a desktop process uses a game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    /// Its command line matches the game's `host_lock`.
    Pattern,
    /// It runs Wine in the game's prefix folder.
    Prefix,
}

/// One desktop process that uses a game: the first found per game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub game: GameId,
    pub pid: u32,
    /// The command line, arguments joined by spaces, invalid bytes
    /// replaced, stripped.
    pub cmdline: String,
    pub via: Via,
}

/// The desktop processes that use `games`, one per game (R-PLK-06). The
/// pattern is searched in the stripped command line as a whole; no capture
/// of it is read. The prefix clause covers a game with a host folder
/// (`Prefix::host_folder`: a shared or a desktop prefix).
pub fn hits(ctx: &Ctx, games: &[&Game]) -> Vec<Hit> {
    hits_sharing(ctx, games, &SessionRows::new())
}

/// `podman::calls::ps_sessions`, asked at most once; None when it failed.
pub(crate) type SessionRows = OnceCell<Option<Vec<PsRow>>>;

/// The listing of `rows`, asked now when it was not yet.
pub(crate) fn session_rows<'a>(ctx: &Ctx, rows: &'a SessionRows) -> Option<&'a [PsRow]> {
    rows.get_or_init(|| {
        calls::ps_sessions(ctx)
            .map_err(|e| {
                log::warn!(
                    "the running sessions cannot be listed, their processes count as the desktop's: {e}"
                );
            })
            .ok()
    })
    .as_deref()
}

/// [`hits`] with the session listing of a caller that asks it too.
pub(crate) fn hits_sharing(ctx: &Ctx, games: &[&Game], rows: &SessionRows) -> Vec<Hit> {
    let mut scan = Scan::new(ctx, rows);
    let mut out: Vec<Hit> = Vec::new();
    let patterns: Vec<&Game> = games
        .iter()
        .copied()
        .filter(|g| g.host_lock.is_some())
        .collect();
    if !patterns.is_empty() {
        for pid in scan.pids() {
            if scan.skip(pid) {
                continue;
            }
            let cmd = scan.cmdline(pid);
            if cmd.is_empty() {
                continue;
            }
            let matched: Vec<&Game> = patterns
                .iter()
                .copied()
                .filter(|g| !out.iter().any(|h| h.game == g.id))
                .filter(|g| g.host_lock.as_ref().is_some_and(|rx| rx.is_match(&cmd)))
                .collect();
            if matched.is_empty() || scan.in_session(pid) {
                continue;
            }
            for g in matched {
                out.push(Hit {
                    game: g.id.clone(),
                    pid,
                    cmdline: cmd.clone(),
                    via: Via::Pattern,
                });
            }
        }
    }
    let folders: Vec<(PathBuf, &Game)> = games
        .iter()
        .filter(|g| !out.iter().any(|h| h.game == g.id))
        .filter_map(|g| {
            g.prefix()
                .host_folder()
                .map(|h| (h.path().to_path_buf(), *g))
        })
        .collect();
    let paths: Vec<PathBuf> = folders.iter().map(|(p, _)| p.clone()).collect();
    for (path, pid) in scan.users(&paths) {
        let cmdline = scan.cmdline(pid);
        for (_, g) in folders.iter().filter(|(p, _)| *p == path) {
            if !out.iter().any(|h| h.game == g.id) {
                out.push(Hit {
                    game: g.id.clone(),
                    pid,
                    cmdline: cmdline.clone(),
                    via: Via::Prefix,
                });
            }
        }
    }
    out
}

/// `(folder, pid)` for each of `folders` a desktop process runs Wine in,
/// the first such process per folder; a folder and its `pfx/` are
/// compared resolved, each on its own.
pub fn users(ctx: &Ctx, folders: &[PathBuf]) -> Vec<(PathBuf, u32)> {
    Scan::new(ctx, &SessionRows::new()).users(folders)
}

/// One pass over the process table, with the session containers looked up
/// on the first process that matches.
struct Scan<'a> {
    ctx: &'a Ctx,
    rows: &'a SessionRows,
    own: u32,
    ancestors: BTreeSet<u32>,
    sessions: Option<Vec<(u32, Option<u64>)>>,
    host_ns: Option<u64>,
}

impl<'a> Scan<'a> {
    fn new(ctx: &'a Ctx, rows: &'a SessionRows) -> Scan<'a> {
        let own = std::process::id();
        let mut ancestors = BTreeSet::new();
        let mut pid = own;
        while let ProcRead::Found(ppid) = ctx.procs.ppid(pid) {
            if ppid <= 1 || !ancestors.insert(ppid) {
                break;
            }
            pid = ppid;
        }
        Scan {
            ctx,
            rows,
            own,
            ancestors,
            sessions: None,
            host_ns: None,
        }
    }

    fn pids(&self) -> Vec<u32> {
        match self.ctx.procs.pids() {
            Ok(pids) => pids,
            Err(e) => {
                log::warn!("the host's processes cannot be listed: {e}");
                Vec::new()
            }
        }
    }

    fn skip(&self, pid: u32) -> bool {
        pid == self.own || self.ancestors.contains(&pid)
    }

    fn cmdline(&self, pid: u32) -> String {
        match self.ctx.procs.cmdline(pid) {
            ProcRead::Found(argv) => {
                let joined = argv.join(&b' ');
                String::from_utf8_lossy(&joined).trim().to_owned()
            }
            ProcRead::Gone | ProcRead::Unknown => String::new(),
        }
    }

    /// The live session containers: init pid and pid namespace (None
    /// for a container in the host's namespace).
    fn sessions(&mut self) -> &[(u32, Option<u64>)] {
        if self.sessions.is_none() {
            let rows = session_rows(self.ctx, self.rows).unwrap_or_default();
            let own_ns = match self.ctx.procs.pid_ns(self.own) {
                ProcRead::Found(ns) => Some(ns),
                ProcRead::Gone | ProcRead::Unknown => None,
            };
            self.host_ns = own_ns;
            let mut out = Vec::new();
            for row in rows.iter().filter(|r| r.live()) {
                let Some(init) = row.pid.or_else(|| calls::init_pid(self.ctx, &row.name)) else {
                    log::warn!(
                        "the init of {} is unknown, its processes count as the desktop's",
                        row.name
                    );
                    continue;
                };
                let ns = match self.ctx.procs.pid_ns(init) {
                    ProcRead::Found(ns) if Some(ns) != own_ns => Some(ns),
                    _ => None,
                };
                out.push((init, ns));
            }
            self.sessions = Some(out);
        }
        self.sessions.as_deref().unwrap_or_default()
    }

    /// `pid` runs in a session container: in an init's pid namespace, or
    /// an init is among its ancestors.
    fn in_session(&mut self, pid: u32) -> bool {
        let ctx = self.ctx;
        let sessions = self.sessions().to_vec();
        if sessions.is_empty() {
            return false;
        }
        if let ProcRead::Found(ns) = ctx.procs.pid_ns(pid)
            && sessions.iter().any(|(_, s)| *s == Some(ns))
        {
            return true;
        }
        let mut seen = BTreeSet::new();
        let mut at = pid;
        while at > 1 && seen.insert(at) {
            if sessions.iter().any(|(init, _)| *init == at) {
                return true;
            }
            match ctx.procs.ppid(at) {
                ProcRead::Found(ppid) => at = ppid,
                ProcRead::Gone | ProcRead::Unknown => return false,
            }
        }
        false
    }

    fn users(&mut self, folders: &[PathBuf]) -> Vec<(PathBuf, u32)> {
        let mut keys: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::new();
        for f in folders {
            if !keys.iter().any(|(p, _, _)| p == f) {
                keys.push((f.clone(), paths::resolve(f), paths::resolve(&f.join("pfx"))));
            }
        }
        let mut out: Vec<(PathBuf, u32)> = Vec::new();
        if keys.is_empty() {
            return out;
        }
        for pid in self.pids() {
            if self.skip(pid) {
                continue;
            }
            let todo: Vec<&(PathBuf, PathBuf, PathBuf)> = keys
                .iter()
                .filter(|(p, _, _)| !out.iter().any(|(o, _)| o == p))
                .collect();
            if todo.is_empty() {
                break;
            }
            let env = match self.ctx.procs.environ(pid) {
                ProcRead::Found(env) => env,
                ProcRead::Gone | ProcRead::Unknown => continue,
            };
            let hit: Vec<PathBuf> = todo
                .iter()
                .filter(|(_, data, pfx)| uses(&env, data, pfx))
                .map(|(p, _, _)| p.clone())
                .collect();
            if hit.is_empty() || self.in_session(pid) {
                continue;
            }
            out.extend(hit.into_iter().map(|p| (p, pid)));
        }
        out
    }
}

/// `env` runs Wine in the prefix: `STEAM_COMPAT_DATA_PATH` names its data
/// folder, `WINEPREFIX` its `pfx/` or (as umu-run takes it) the data
/// folder; in any spelling.
fn uses(env: &[(Vec<u8>, Vec<u8>)], data: &Path, pfx: &Path) -> bool {
    let get = |key: &[u8]| {
        env.iter()
            .find(|(k, v)| k == key && !v.is_empty())
            .map(|(_, v)| paths::resolve(Path::new(OsStr::from_bytes(v))))
    };
    get(b"STEAM_COMPAT_DATA_PATH").is_some_and(|c| c == data)
        || get(b"WINEPREFIX").is_some_and(|w| w == data || w == pfx)
}
