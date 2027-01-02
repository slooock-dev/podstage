//! A [`Procs`] over a table the test fills.
//!
//! A process is added with a builder, `procs.add(pid).name("steam")
//! .cmdline(["steam"]).environ([("HOME", "/h")]).start(500)...`. A fact the
//! test never set is not a harmless default: reading it fails the test with
//! the pid and the fact's name, and records the read so the drop of the
//! [`World`](crate::World) fails the test even when the panic was swallowed
//! on another thread. The only default is the owner: a process belongs to
//! [`FakeProcs::own_uid`] unless the test says otherwise. Every fact can be
//! set to "gone" or "unreadable" ([`ProcRead::Gone`], [`ProcRead::Unknown`]):
//! the core must treat the two differently. A pid that was never added or
//! was removed reads as gone.
//!
//! [`FakeProcs::add_complete`] and [`FakeProcs::add_child`] set every fact,
//! for a test that needs a process to exist and overrides one fact.
//!
//! The ports of the machine are free unless the test holds one
//! ([`FakeProcs::hold_port`]): a probe through [`Procs::port_held`] never
//! binds a real port, which a sibling test or a program of the machine may
//! hold and so turn the answer, on some runs only.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use podstage_core::error::{Error, Result};
use podstage_core::sys::{Port, ProcRead, ProcStat, Procs};
use podstage_proto::Code;

use crate::{fail, lock};

/// One readable part of a process. `Stat` stands for name, state, ppid,
/// process group, session and start time together: they are one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Facet {
    Stat,
    Cmdline,
    Environ,
    PidNs,
    InnerPid,
    Uid,
}

impl Facet {
    fn label(self) -> &'static str {
        match self {
            Facet::Stat => "stat",
            Facet::Cmdline => "cmdline",
            Facet::Environ => "environ",
            Facet::PidNs => "pid namespace",
            Facet::InnerPid => "inner pid",
            Facet::Uid => "uid",
        }
    }
}

#[derive(Clone)]
enum Fact<T> {
    Unset,
    Value(T),
    Gone,
    Unreadable,
}

impl<T: Clone> Fact<T> {
    /// The read, or the reason the test forgot the fact.
    fn read(&self, pid: u32, facet: Facet) -> std::result::Result<ProcRead<T>, String> {
        match self {
            Fact::Value(v) => Ok(ProcRead::Found(v.clone())),
            Fact::Gone => Ok(ProcRead::Gone),
            Fact::Unreadable => Ok(ProcRead::Unknown),
            Fact::Unset => Err(format!(
                "pid {pid}: {} was never set; set it on the builder or use add_complete",
                facet.label()
            )),
        }
    }
}

/// The fields of the stat file; each may be unset on its own.
#[derive(Clone, Default)]
struct StatFacts {
    name: Option<Vec<u8>>,
    state: Option<u8>,
    ppid: Option<u32>,
    group: Option<(i32, i32)>,
    start_time: Option<u64>,
}

impl StatFacts {
    /// The one place that builds a [`ProcStat`]: a field the type gains is
    /// added here and to the builder.
    fn stat(&self, pid: u32) -> std::result::Result<ProcStat, String> {
        let missing: Vec<&str> = [
            ("name", self.name.is_none()),
            ("state", self.state.is_none()),
            ("ppid", self.ppid.is_none()),
            ("group and session", self.group.is_none()),
            ("start time", self.start_time.is_none()),
        ]
        .into_iter()
        .filter_map(|(n, unset)| unset.then_some(n))
        .collect();
        match (
            &self.name,
            self.state,
            self.ppid,
            self.group,
            self.start_time,
        ) {
            (Some(name), Some(state), Some(ppid), Some((group, session)), Some(start_time)) => {
                Ok(ProcStat {
                    name: name.clone(),
                    state,
                    ppid,
                    group,
                    session,
                    start_time,
                })
            }
            _ => Err(format!(
                "pid {pid}: stat {} never set; set it on the builder or use add_complete",
                missing.join(", ")
            )),
        }
    }
}

type Environ = Vec<(Vec<u8>, Vec<u8>)>;

#[derive(Clone)]
struct Proc {
    stat: Fact<StatFacts>,
    cmdline: Fact<Vec<Vec<u8>>>,
    environ: Fact<Environ>,
    pid_ns: Fact<u64>,
    inner_pid: Fact<u32>,
    uid: Fact<u32>,
}

#[derive(Default)]
struct Table {
    procs: BTreeMap<u32, Proc>,
    listing_fails: bool,
    reaped: Vec<u32>,
    held: BTreeSet<Port>,
    outgoing: BTreeSet<Port>,
    hostname: String,
}

/// The uid [`FakeProcs::own_uid`] answers.
pub const DEFAULT_UID: u32 = 1000;

/// The kernel's `PID_MAX_LIMIT`: no process of the machine has a pid above
/// it. A fake pid below it may be the test's own pid in a fresh pid
/// namespace, which the core leaves out of its scans, and the test fails
/// on some runs only.
pub const PID_MAX_LIMIT: u32 = 4_194_304;

/// The fake pid `n`: `n` above [`PID_MAX_LIMIT`], never a real one.
pub const fn fake_pid(n: u32) -> u32 {
    PID_MAX_LIMIT + n
}

pub struct FakeProcs {
    table: Mutex<Table>,
    unset_reads: Mutex<Vec<String>>,
}

impl Default for FakeProcs {
    fn default() -> FakeProcs {
        FakeProcs::new()
    }
}

impl FakeProcs {
    pub fn new() -> FakeProcs {
        FakeProcs {
            table: Mutex::new(Table::default()),
            unset_reads: Mutex::new(Vec::new()),
        }
    }

    /// A new table with what `fill` adds: for a test that hands a whole
    /// table to a context.
    pub fn of(fill: impl FnOnce(&FakeProcs)) -> FakeProcs {
        let procs = FakeProcs::new();
        fill(&procs);
        procs
    }

    /// Adds (or resets) the process `pid`: nothing is set but the owner,
    /// [`FakeProcs::own_uid`].
    pub fn add(&self, pid: u32) -> ProcBuilder<'_> {
        let mut table = lock(&self.table);
        let proc = Proc {
            stat: Fact::Unset,
            cmdline: Fact::Unset,
            environ: Fact::Unset,
            pid_ns: Fact::Unset,
            inner_pid: Fact::Unset,
            uid: Fact::Value(DEFAULT_UID),
        };
        table.procs.insert(pid, proc);
        drop(table);
        ProcBuilder { procs: self, pid }
    }

    /// A desktop-shaped process of the own user: state `S`, parent 1, group
    /// and session 1, start time `pid + 1000`, `name` as its only argument,
    /// no environment, the host's pid namespace, an inner pid equal to
    /// `pid`, owned by [`FakeProcs::own_uid`]. For a test that needs the
    /// process to exist; a guard test sets every fact its guard reads
    /// instead, so that a fact the guard reads cannot hide behind this
    /// default.
    pub fn add_complete(&self, pid: u32, name: &str) -> ProcBuilder<'_> {
        self.add(pid)
            .name(name)
            .state(b'S')
            .ppid(1)
            .group(1, 1)
            .start(u64::from(pid) + 1000)
            .cmdline([name])
            .environ(Vec::<(&str, &str)>::new())
            .ns(4_026_531_836)
            .inner_pid(pid)
    }

    /// [`FakeProcs::add_complete`] for a process that runs `argv`, named
    /// like the last part of its first argument.
    pub fn add_argv(&self, pid: u32, argv: &[&[u8]]) -> ProcBuilder<'_> {
        let name = argv
            .first()
            .and_then(|a| a.rsplit(|b| *b == b'/').next())
            .unwrap_or_default();
        self.add_complete(pid, "").name(name).cmdline(argv)
    }

    /// [`FakeProcs::add_complete`] with the parent `ppid`; the child starts
    /// after its parent when the parent's start time is set.
    pub fn add_child(&self, pid: u32, ppid: u32, name: &str) -> ProcBuilder<'_> {
        let parent_start = match lock(&self.table).procs.get(&ppid).map(|p| p.stat.clone()) {
            Some(Fact::Value(StatFacts {
                start_time: Some(t),
                ..
            })) => Some(t),
            _ => None,
        };
        let child = self.add_complete(pid, name).ppid(ppid);
        match parent_start {
            Some(t) => child.start(t.max(u64::from(pid) + 1000) + 1),
            None => child,
        }
    }

    /// The pids [`Procs::reap`] was called on, in order.
    pub fn reaped(&self) -> Vec<u32> {
        lock(&self.table).reaped.clone()
    }

    /// The process ends: it is no longer listed and every read is gone.
    pub fn remove(&self, pid: u32) {
        lock(&self.table).procs.remove(&pid);
    }

    /// The machine's name ([`Procs::hostname`]); "" until set.
    pub fn set_hostname(&self, name: &str) {
        lock(&self.table).hostname = name.to_owned();
    }

    /// Some program holds `port` from now on: [`Procs::port_held`] says so.
    pub fn hold_port(&self, port: Port) {
        lock(&self.table).held.insert(port);
    }

    /// An outgoing connection of some program has `port` from now on:
    /// [`Procs::port_outgoing`] says so too.
    pub fn connect_from(&self, port: Port) {
        let mut table = lock(&self.table);
        table.held.insert(port);
        table.outgoing.insert(port);
    }

    /// The holder of `port` let it go.
    pub fn release_port(&self, port: Port) {
        let mut table = lock(&self.table);
        table.held.remove(&port);
        table.outgoing.remove(&port);
    }

    /// `pids()` fails (a `/proc` that cannot be listed).
    pub fn fail_listing(&self, fails: bool) {
        lock(&self.table).listing_fails = fails;
    }

    /// The reads of facts nobody set, in order. The drop of the world fails
    /// the test when there is one.
    pub fn unset_reads(&self) -> Vec<String> {
        lock(&self.unset_reads).clone()
    }

    pub fn assert_no_unset_reads(&self) {
        let reads = self.unset_reads();
        if !reads.is_empty() {
            fail(format!(
                "facts read before they were set: {}",
                reads.join("; ")
            ));
        }
    }

    fn edit(&self, pid: u32, f: impl FnOnce(&mut Proc)) {
        if let Some(p) = lock(&self.table).procs.get_mut(&pid) {
            f(p);
        }
    }

    /// Reads one fact. A fact the test never set is recorded and fails the
    /// test here, with the table unlocked.
    fn read<T>(
        &self,
        pid: u32,
        f: impl FnOnce(&Proc) -> std::result::Result<ProcRead<T>, String>,
    ) -> ProcRead<T> {
        let answer = match lock(&self.table).procs.get(&pid) {
            None => return ProcRead::Gone,
            Some(p) => f(p),
        };
        match answer {
            Ok(read) => read,
            Err(reason) => {
                lock(&self.unset_reads).push(reason.clone());
                fail(reason)
            }
        }
    }
}

/// Sets the facts of one process; each method returns the builder.
pub struct ProcBuilder<'a> {
    procs: &'a FakeProcs,
    pid: u32,
}

impl ProcBuilder<'_> {
    fn stat(self, f: impl FnOnce(&mut StatFacts)) -> Self {
        self.procs.edit(self.pid, |p| {
            let mut facts = match &p.stat {
                Fact::Value(s) => s.clone(),
                _ => StatFacts::default(),
            };
            f(&mut facts);
            p.stat = Fact::Value(facts);
        });
        self
    }

    /// The process name (`comm`).
    pub fn name(self, name: impl AsRef<[u8]>) -> Self {
        let name = name.as_ref().to_vec();
        self.stat(|s| s.name = Some(name))
    }

    pub fn ppid(self, ppid: u32) -> Self {
        self.stat(|s| s.ppid = Some(ppid))
    }

    /// Process group and session, fields 5 and 6 of `stat`.
    pub fn group(self, group: i32, session: i32) -> Self {
        self.stat(|s| s.group = Some((group, session)))
    }

    /// Clock ticks since boot, field 22 of `stat`.
    pub fn start(self, start_time: u64) -> Self {
        self.stat(|s| s.start_time = Some(start_time))
    }

    /// The state letter of `stat`: `R`, `S`, `D`, `Z`.
    pub fn state(self, state: u8) -> Self {
        self.stat(|s| s.state = Some(state))
    }

    pub fn cmdline<I, A>(self, args: I) -> Self
    where
        I: IntoIterator<Item = A>,
        A: AsRef<[u8]>,
    {
        let args = args.into_iter().map(|a| a.as_ref().to_vec()).collect();
        self.procs.edit(self.pid, |p| p.cmdline = Fact::Value(args));
        self
    }

    pub fn environ<I, K, V>(self, vars: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<[u8]>,
        V: AsRef<[u8]>,
    {
        let vars = vars
            .into_iter()
            .map(|(k, v)| (k.as_ref().to_vec(), v.as_ref().to_vec()))
            .collect();
        self.procs.edit(self.pid, |p| p.environ = Fact::Value(vars));
        self
    }

    /// The environment `HOME=home` alone.
    pub fn home(self, home: impl AsRef<[u8]>) -> Self {
        self.environ([("HOME", home)])
    }

    /// The inode of the pid namespace.
    pub fn ns(self, inode: u64) -> Self {
        self.procs.edit(self.pid, |p| p.pid_ns = Fact::Value(inode));
        self
    }

    /// The pid inside the process's own namespace.
    pub fn inner_pid(self, pid: u32) -> Self {
        self.procs
            .edit(self.pid, |p| p.inner_pid = Fact::Value(pid));
        self
    }

    /// The owner, when it is not [`FakeProcs::own_uid`].
    pub fn uid(self, uid: u32) -> Self {
        self.procs.edit(self.pid, |p| p.uid = Fact::Value(uid));
        self
    }

    /// The fact does not exist (any more): reads as [`ProcRead::Gone`].
    pub fn gone(self, facet: Facet) -> Self {
        self.set_unavailable(facet, false)
    }

    /// The fact exists but cannot be read, as another user's environment:
    /// reads as [`ProcRead::Unknown`].
    pub fn unreadable(self, facet: Facet) -> Self {
        self.set_unavailable(facet, true)
    }

    fn set_unavailable(self, facet: Facet, unreadable: bool) -> Self {
        self.procs.edit(self.pid, |p| {
            fn put<T>(slot: &mut Fact<T>, unreadable: bool) {
                *slot = if unreadable {
                    Fact::Unreadable
                } else {
                    Fact::Gone
                };
            }
            match facet {
                Facet::Stat => put(&mut p.stat, unreadable),
                Facet::Cmdline => put(&mut p.cmdline, unreadable),
                Facet::Environ => put(&mut p.environ, unreadable),
                Facet::PidNs => put(&mut p.pid_ns, unreadable),
                Facet::InnerPid => put(&mut p.inner_pid, unreadable),
                Facet::Uid => put(&mut p.uid, unreadable),
            }
        });
        self
    }
}

impl Procs for FakeProcs {
    fn pids(&self) -> Result<Vec<u32>> {
        let table = lock(&self.table);
        if table.listing_fails {
            return Err(Error::new(Code::Internal, "cannot list /proc"));
        }
        Ok(table.procs.keys().copied().collect())
    }

    fn stat(&self, pid: u32) -> ProcRead<ProcStat> {
        self.read(pid, |p| match p.stat.read(pid, Facet::Stat)? {
            ProcRead::Found(s) => s.stat(pid).map(ProcRead::Found),
            ProcRead::Gone => Ok(ProcRead::Gone),
            ProcRead::Unknown => Ok(ProcRead::Unknown),
        })
    }

    fn cmdline(&self, pid: u32) -> ProcRead<Vec<Vec<u8>>> {
        self.read(pid, |p| p.cmdline.read(pid, Facet::Cmdline))
    }

    fn environ(&self, pid: u32) -> ProcRead<Environ> {
        self.read(pid, |p| p.environ.read(pid, Facet::Environ))
    }

    fn pid_ns(&self, pid: u32) -> ProcRead<u64> {
        self.read(pid, |p| p.pid_ns.read(pid, Facet::PidNs))
    }

    fn inner_pid(&self, pid: u32) -> ProcRead<u32> {
        self.read(pid, |p| p.inner_pid.read(pid, Facet::InnerPid))
    }

    fn uid(&self, pid: u32) -> ProcRead<u32> {
        self.read(pid, |p| p.uid.read(pid, Facet::Uid))
    }

    fn own_uid(&self) -> u32 {
        DEFAULT_UID
    }

    fn hostname(&self) -> String {
        lock(&self.table).hostname.clone()
    }

    /// The process ends for good: it is removed, and the pid recorded for
    /// [`FakeProcs::reaped`].
    fn reap(&self, pid: u32) -> std::io::Result<bool> {
        let mut table = lock(&self.table);
        let was = table.procs.remove(&pid).is_some();
        table.reaped.push(pid);
        Ok(was)
    }

    /// Held only when the test holds it ([`FakeProcs::hold_port`]).
    fn port_held(&self, port: Port) -> Result<bool> {
        Ok(lock(&self.table).held.contains(&port))
    }

    fn port_outgoing(&self, port: Port) -> bool {
        lock(&self.table).outgoing.contains(&port)
    }
}
