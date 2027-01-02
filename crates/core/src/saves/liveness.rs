//! Whether the game of a running marker still runs (R-SAV-11 to R-SAV-14).
//!
//! The game is alive when the marker's pid is still the process it
//! recorded (same pid namespace as the engine asking, same start time), or
//! when any process that is not an engine run carries the game's marker in
//! its environment, or when its prefix lock is held. A fact that cannot be
//! read is unknown, and unknown never counts as dead: a post while the game
//! writes copies a half-written save over the other side, silently.
//!
//! A process whose marker cannot be read counts only in the game's launch
//! tree ([`Root`]): the processes below the runner while it runs, below the
//! launcher for the launcher's own run. One elsewhere (a non-dumpable
//! helper of Steam or the desktop) would hold every post back while it
//! lives, silently. The launcher and the engine share this walk.
//!
//! Once the runner is gone its tree is out of sight: its orphans went to
//! another parent. A runner that deferred its post recorded that tree in
//! the marker ([`tree`]), and the post waits while a recorded process
//! lives; one outside the record does not count. Without a record every
//! unreadable process counts, and a record that could not be read holds
//! the post: a non-dumpable game forked by a wrapper that returned would
//! otherwise be synced while it writes, silently.
//!
//! A marker written in another pid namespace than the asker's ([`foreign`])
//! names a session that ended or runs elsewhere: no process of it is one
//! the asker can meet, so neither its pid, its tree, a null tree nor an
//! unreadable process counts, and the prefix lock alone decides. A sandbox
//! vault is bound in one session of its sandbox at a time, so such a marker
//! there is one a stopped or dead session left; a shared vault names the
//! game's prefix lock, held while the game runs in any session. Counting
//! the processes instead would hold the missed post until the same game
//! starts again, and every stop meanwhile reports its saves pending.

use std::path::Path;

use podstage_proto::session_files::{RunningMarker, TreeProcess, VaultPair, limits};
use serde_json::Map;

use crate::prefix::lock::{self, ProbeMode};
use crate::sys::{ProcRead, Procs};

/// The environment entry that marks a game's processes:
/// `PODSTAGE_SAVES_GAME=<game id>`. The runner sets it for the game only
/// and strips it from engine runs.
pub const GAME_ENV: &str = "PODSTAGE_SAVES_GAME";

/// A yes-or-no reading that may have failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    Yes,
    No,
    Unknown,
}

/// The processes carrying a game's marker.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Marked {
    /// Pids that carry the marker and are no engine run, ascending.
    pub pids: Vec<u32>,
    /// Pids of this user (or of an unknown user) whose uid, environment or
    /// command line could not be read: each may carry the marker.
    pub unreadable: Vec<u32>,
    /// The process list itself could not be read.
    pub unlisted: bool,
}

impl Marked {
    /// Whether the game runs, an unreadable process anywhere counting.
    pub fn seen(&self) -> Seen {
        if !self.pids.is_empty() {
            Seen::Yes
        } else if self.unlisted || !self.unreadable.is_empty() {
            Seen::Unknown
        } else {
            Seen::No
        }
    }

    /// [`Marked::seen`] for the game whose launch tree hangs below `root`:
    /// an unreadable process counts only where it may lie in that tree.
    pub fn seen_in(&self, procs: &dyn Procs, root: Root) -> Seen {
        if !self.pids.is_empty() {
            Seen::Yes
        } else if self.unlisted || !self.unreadable_in(procs, root).is_empty() {
            Seen::Unknown
        } else {
            Seen::No
        }
    }

    /// The unreadable pids that may lie in the tree below `root`.
    pub fn unreadable_in(&self, procs: &dyn Procs, root: Root) -> Vec<u32> {
        self.unreadable
            .iter()
            .copied()
            .filter(|p| root.may_hold(procs, *p))
            .collect()
    }
}

/// The most parents walked from a process towards its tree's root.
const DEPTH: usize = 64;

/// Where a game's launch tree hangs: every process below the root is of
/// the game. Its orphans stay below a root that is a child
/// subreaper (the launcher, the runner).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Root {
    /// The process the tree hangs from.
    Pid(u32),
    /// The root ended: its orphans went to another parent, out of sight,
    /// and an unreadable process never counts.
    Gone,
    /// Whether the root still runs cannot be read: every unreadable
    /// process may be of the game.
    Unknown,
}

impl Root {
    /// The tree of a marker's game: below the recorded runner while it is
    /// that process ([`pid_counts`]).
    pub fn of(procs: &dyn Procs, marker: &RunningMarker) -> Root {
        match pid_counts(procs, marker) {
            Seen::Yes => Root::Pid(marker.pid),
            Seen::No => Root::Gone,
            Seen::Unknown => Root::Unknown,
        }
    }

    /// Whether the process `pid`, whose marker cannot be read, may be of
    /// the game: its parents, at most [`DEPTH`] of them, reach the root. A
    /// parent that cannot be read may be on the way: no answer is never
    /// "elsewhere". A zombie runs no more.
    pub fn may_hold(self, procs: &dyn Procs, pid: u32) -> bool {
        let root = match self {
            Root::Pid(root) => root,
            Root::Gone => return false,
            Root::Unknown => return true,
        };
        let mut at = pid;
        for _ in 0..DEPTH {
            let stat = match procs.stat(at) {
                ProcRead::Found(stat) => stat,
                ProcRead::Unknown => return true,
                ProcRead::Gone => return false,
            };
            if at == pid && matches!(stat.state, b'Z' | b'X') {
                return false;
            }
            if stat.ppid == root {
                return true;
            }
            if stat.ppid <= 1 {
                return false;
            }
            at = stat.ppid;
        }
        // Deeper than any game's tree: not told apart, so it may be one.
        true
    }
}

/// True unless the game is known to be gone (R-SAV-11): the recorded pid
/// does not count, no process carries the marker, and no process that
/// cannot be read lies in the game's tree ([`Root::of`]). Once the runner
/// is gone, the tree is the one the marker records ([`recorded_alive`]).
/// A [`foreign`] marker counts only through a process of the asker's own
/// namespace that carries it, or a process list that cannot be read: the
/// caller's prefix lock probe decides.
pub fn alive(procs: &dyn Procs, marker: &RunningMarker) -> bool {
    if Root::of(procs, marker) != Root::Gone {
        return true;
    }
    let marked = marked(procs, &marker.game);
    if !marked.pids.is_empty() || marked.unlisted {
        return true;
    }
    if foreign(procs, marker) {
        return false;
    }
    match &marker.tree {
        None => !marked.unreadable.is_empty(),
        Some(None) => true,
        Some(Some(tree)) => recorded_alive(procs, marker, tree),
    }
}

/// Whether `marker` was written in a pid namespace the asker can tell is
/// not its own: its `ns` is known, the asker's reads, and they differ. A
/// null `ns` or an own namespace that cannot be read is not foreign: the
/// marker's processes may be the asker's, and they keep holding.
pub fn foreign(procs: &dyn Procs, marker: &RunningMarker) -> bool {
    match (own_ns(procs), marker.ns.as_deref()) {
        (ProcRead::Found(own), Some(ns)) => own != ns,
        _ => false,
    }
}

/// Whether a process of the tree the runner recorded still runs: one with
/// the recorded pid and start that is no zombie, or one whose start was
/// not recorded at that pid. A pid that cannot be read counts; so does
/// every entry when the asker cannot tell the marker's pid namespace is
/// its own, where the pids may name other processes.
pub fn recorded_alive(procs: &dyn Procs, marker: &RunningMarker, tree: &[TreeProcess]) -> bool {
    match (own_ns(procs), marker.ns.as_deref()) {
        (ProcRead::Found(own), Some(ns)) if own == ns => {}
        _ => return !tree.is_empty(),
    }
    tree.iter().any(|t| match procs.stat(t.pid) {
        ProcRead::Found(stat) => {
            !matches!(stat.state, b'Z' | b'X')
                && t.start
                    .as_deref()
                    .is_none_or(|s| s == stat.start_time.to_string())
        }
        ProcRead::Unknown => true,
        ProcRead::Gone => false,
    })
}

/// Whether the runner of `marker` ended and the processes of its game that
/// still run are all known and readable: the runner deferred its post and
/// recorded its tree, in the asker's own pid namespace, and no process that
/// cannot be read is one of that tree, hangs below a process that is left
/// of it, or below one that carries the marker. Anything that cannot be
/// told is no: an interim sync of a game that may still be starting, or
/// that may write unseen, copies a half-written save.
pub fn left_behind(procs: &dyn Procs, marker: &RunningMarker) -> bool {
    let Some(Some(tree)) = &marker.tree else {
        return false;
    };
    match (own_ns(procs), marker.ns.as_deref()) {
        (ProcRead::Found(own), Some(ns)) if own == ns => {}
        _ => return false,
    }
    if Root::of(procs, marker) != Root::Gone {
        return false;
    }
    let marked = marked(procs, &marker.game);
    if marked.unlisted {
        return false;
    }
    let mut left = marked.pids;
    for t in tree {
        match procs.stat(t.pid) {
            ProcRead::Found(stat) if matches!(stat.state, b'Z' | b'X') => {}
            ProcRead::Found(stat) => {
                let start = stat.start_time.to_string();
                if t.start.as_deref().is_none_or(|s| s == start) {
                    left.push(t.pid);
                }
            }
            ProcRead::Gone => {}
            ProcRead::Unknown => return false,
        }
    }
    let unread = |p: u32| {
        left.iter()
            .any(|l| *l == p || Root::Pid(*l).may_hold(procs, p))
    };
    !left.is_empty() && !marked.unreadable.into_iter().any(unread)
}

/// What a final reconcile may end of a marker's game ([`to_end`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToEnd {
    /// The processes it signals, ascending: [`game_pids`], the unreadable
    /// ones below the live runner, and the recorded tree's that are still
    /// the recorded process. Never the runner, pid 1, this process or an
    /// engine run.
    pub pids: Vec<u32>,
    /// A process that may be of the game is left that it may not signal:
    /// the process list does not read, the tree cannot be told (no record
    /// with an unreadable process, a null record, a namespace that cannot
    /// be read), or a process of the tree cannot be told from an engine
    /// run or from a reused pid. The post holds: it would copy a save the
    /// process may still write, silently.
    pub unsure: bool,
}

/// The processes of `marker`'s game a final reconcile ends, by the rules
/// of [`alive`]: the unreadable processes that count there are signalled
/// where they lie in the game's tree, and make [`ToEnd::unsure`] where the
/// tree cannot be told. A [`foreign`] marker's tree is not looked at.
pub fn to_end(procs: &dyn Procs, marker: &RunningMarker) -> ToEnd {
    let root = Root::of(procs, marker);
    let runner = (root != Root::Gone).then_some(marker.pid);
    let marked = marked(procs, &marker.game);
    let mut out = ToEnd {
        pids: game_pids(procs, &marker.game),
        unsure: marked.unlisted,
    };
    if !foreign(procs, marker) {
        match root {
            Root::Pid(_) => {
                for pid in marked.unreadable_in(procs, root) {
                    match procs.cmdline(pid) {
                        ProcRead::Found(args) if is_engine(&args) => {}
                        ProcRead::Found(_) => out.pids.push(pid),
                        ProcRead::Gone => {}
                        ProcRead::Unknown => out.unsure = true,
                    }
                }
            }
            Root::Unknown => out.unsure |= !marked.unreadable.is_empty(),
            Root::Gone => match &marker.tree {
                None => out.unsure |= !marked.unreadable.is_empty(),
                Some(None) => out.unsure = true,
                Some(Some(tree)) => recorded_to_end(procs, marker, tree, &mut out),
            },
        }
    }
    let own = std::process::id();
    out.pids
        .retain(|p| *p != 1 && *p != own && Some(*p) != runner);
    out.pids.sort_unstable();
    out.pids.dedup();
    out
}

/// The entries of a recorded tree that are still the recorded process
/// join `out.pids`; one that cannot be told so makes it unsure, as every
/// entry does when the marker's namespace cannot be told to be the own.
fn recorded_to_end(
    procs: &dyn Procs,
    marker: &RunningMarker,
    tree: &[TreeProcess],
    out: &mut ToEnd,
) {
    match (own_ns(procs), marker.ns.as_deref()) {
        (ProcRead::Found(own), Some(ns)) if own == ns => {}
        _ => {
            out.unsure |= !tree.is_empty();
            return;
        }
    }
    for t in tree {
        match procs.stat(t.pid) {
            ProcRead::Found(stat) if matches!(stat.state, b'Z' | b'X') => {}
            ProcRead::Found(stat) => match t.start.as_deref() {
                Some(s) if s == stat.start_time.to_string() => out.pids.push(t.pid),
                Some(_) => {}
                None => out.unsure = true,
            },
            ProcRead::Unknown => out.unsure = true,
            ProcRead::Gone => {}
        }
    }
}

/// The processes below `root`, the runner, when it defers its post: every
/// process whose parents reach it ([`Root::may_hold`]), engine runs and
/// zombies left out, each with its start. None when the process list
/// cannot be read or the tree is longer than `RunningMarker.tree.items`:
/// such a record (null) holds the post in the session that wrote it, also
/// at its final reconcile, and the vault stays pending; another session
/// meets it as [`foreign`].
pub fn tree(procs: &dyn Procs, root: u32) -> Option<Vec<TreeProcess>> {
    let own = std::process::id();
    let pids = procs.pids().ok()?;
    let mut out = Vec::new();
    for pid in pids {
        if pid == root || pid == own || !Root::Pid(root).may_hold(procs, pid) {
            continue;
        }
        if let ProcRead::Found(args) = procs.cmdline(pid)
            && is_engine(&args)
        {
            continue;
        }
        let start = match procs.stat(pid) {
            ProcRead::Found(stat) if matches!(stat.state, b'Z' | b'X') => continue,
            ProcRead::Found(stat) => Some(stat.start_time.to_string()),
            ProcRead::Gone => continue,
            ProcRead::Unknown => None,
        };
        if out.len() as u64 >= limits::RUNNING_MARKER_TREE_ITEMS {
            return None;
        }
        out.push(TreeProcess {
            pid,
            start,
            extra: Map::new(),
        });
    }
    Some(out)
}

/// Whether the marker's pid is still the process it recorded: the engine
/// asking sees the pid namespace the marker names, and the pid's start
/// time is the recorded one. A null `ns` or `start` makes the pid not
/// count (`No`): pids and namespace inodes are reused, a reused one must
/// not keep a dead game alive.
pub fn pid_counts(procs: &dyn Procs, marker: &RunningMarker) -> Seen {
    let (Some(ns), Some(start)) = (marker.ns.as_deref(), marker.start.as_deref()) else {
        return Seen::No;
    };
    let own = own_ns(procs);
    if matches!(&own, ProcRead::Found(own) if own != ns) {
        // The pid names another process here, whatever it reads.
        return Seen::No;
    }
    let stat = match procs.stat(marker.pid) {
        ProcRead::Found(stat) => stat,
        ProcRead::Gone => return Seen::No,
        ProcRead::Unknown => return Seen::Unknown,
    };
    if stat.start_time.to_string() != start {
        return Seen::No;
    }
    match own {
        ProcRead::Found(_) => Seen::Yes,
        ProcRead::Gone | ProcRead::Unknown => Seen::Unknown,
    }
}

/// The engine's own pid namespace as `/proc/self/ns/pid` reads:
/// `pid:[<inode>]`.
pub fn own_ns(procs: &dyn Procs) -> ProcRead<String> {
    procs
        .pid_ns(std::process::id())
        .map(|inode| format!("pid:[{inode}]"))
}

/// The processes of this user whose environment holds exactly
/// `PODSTAGE_SAVES_GAME=<game>`, engine runs left out (R-SAV-12). Another
/// user's process cannot be the game and is skipped.
pub fn marked(procs: &dyn Procs, game: &str) -> Marked {
    let mut out = Marked::default();
    let Ok(pids) = procs.pids() else {
        out.unlisted = true;
        return out;
    };
    let own = procs.own_uid();
    for pid in pids {
        match procs.uid(pid) {
            ProcRead::Found(uid) if uid == own => {}
            ProcRead::Found(_) | ProcRead::Gone => continue,
            ProcRead::Unknown => {
                out.unreadable.push(pid);
                continue;
            }
        }
        let carries = match procs.environ(pid) {
            ProcRead::Found(env) => env.iter().any(|(k, v)| {
                k.as_slice() == GAME_ENV.as_bytes() && v.as_slice() == game.as_bytes()
            }),
            ProcRead::Gone => false,
            ProcRead::Unknown => {
                out.unreadable.push(pid);
                false
            }
        };
        if !carries {
            continue;
        }
        match procs.cmdline(pid) {
            ProcRead::Found(args) if is_engine(&args) => {}
            ProcRead::Found(_) => out.pids.push(pid),
            ProcRead::Gone => {}
            ProcRead::Unknown => out.unreadable.push(pid),
        }
    }
    out
}

/// The processes a final reconcile may signal: [`marked`] pids that are
/// neither pid 1 nor this process. The recorded pid is not among them: it
/// is the runner, which runs post after the game.
pub fn game_pids(procs: &dyn Procs, game: &str) -> Vec<u32> {
    let own = std::process::id();
    marked(procs, game)
        .pids
        .into_iter()
        .filter(|p| *p != 1 && *p != own)
        .collect()
}

/// An engine run (R-SAV-12): `podstage saves ...` (argv[0] with the base
/// name `podstage`, argv[1] `saves`), or the 0.10 engine, a python whose
/// arguments name `savesync.py` or the module `savesync` or
/// `podstage.core.savesync`. Neither alive nor signalled, also when it
/// carries the marker.
pub fn is_engine(args: &[Vec<u8>]) -> bool {
    let base = |a: &[u8]| -> Vec<u8> { a.rsplit(|c| *c == b'/').next().unwrap_or(a).to_vec() };
    let Some(first) = args.first().map(|a| base(a)) else {
        return false;
    };
    if first == b"podstage" {
        return args.get(1).is_some_and(|a| a == b"saves");
    }
    first.starts_with(b"python")
        && args[1..].iter().any(|a| {
            base(a) == b"savesync.py"
                || a.as_slice() == b"savesync"
                || a.as_slice() == b"podstage.core.savesync"
        })
}

/// Whether the prefix lock that the vault's first pair names is held
/// (R-SAV-14): `lock::probe_in` shared. No lock named, or a missing file:
/// free. A file that exists but cannot be opened or probed counts as held
/// (contract LockFile), as does a folder that cannot be opened and a path
/// with no folder or no name.
pub fn prefix_lock_held(pairs: &[VaultPair]) -> bool {
    let Some(lock) = pairs
        .first()
        .and_then(|p| p.lock.as_deref())
        .filter(|l| !l.is_empty())
    else {
        return false;
    };
    let path = Path::new(lock);
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return true;
    };
    lock::probe_in(parent, name, ProbeMode::Shared).held()
}
