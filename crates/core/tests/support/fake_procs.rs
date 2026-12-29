//! A scripted `/proc` for the process facts: each entry answers what the
//! test gave it and `Gone` for anything else.

#![allow(dead_code)] // each test crate uses part of it

use std::sync::Arc;

use podstage_core::error::{Error, Result};
use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_core::sys::{ProcRead, ProcStat, Procs, SystemClock};
use podstage_proto::Code;

pub type Env = Vec<(Vec<u8>, Vec<u8>)>;

/// The pid namespace of the process under test.
pub const OWN_NS: u64 = 4_026_531_836;
/// The user the process under test runs as.
pub const OWN_UID: u32 = 1000;
/// The namespace of another process group, as a Flatpak or a container has.
pub const CONTAINER_NS: u64 = 4_026_532_900;

#[derive(Clone)]
pub struct Proc {
    pub pid: u32,
    pub cmdline: ProcRead<Vec<Vec<u8>>>,
    pub environ: ProcRead<Env>,
    pub ns: ProcRead<u64>,
    /// The process name (`comm`), as `stat` answers it.
    pub name: ProcRead<Vec<u8>>,
    pub uid: ProcRead<u32>,
}

impl Proc {
    /// A process of the own user and namespace with a readable, empty
    /// environment, named like the last part of its first argument.
    pub fn new(pid: u32, argv: &[&[u8]]) -> Proc {
        let name = argv
            .first()
            .and_then(|a| a.rsplit(|b| *b == b'/').next())
            .unwrap_or_default()
            .to_vec();
        Proc {
            pid,
            name: ProcRead::Found(name),
            uid: ProcRead::Found(OWN_UID),
            cmdline: ProcRead::Found(argv.iter().map(|a| a.to_vec()).collect()),
            environ: ProcRead::Found(Vec::new()),
            ns: ProcRead::Found(OWN_NS),
        }
    }

    pub fn home(mut self, home: &[u8]) -> Proc {
        self.environ = ProcRead::Found(vec![(b"HOME".to_vec(), home.to_vec())]);
        self
    }

    pub fn name(mut self, name: &[u8]) -> Proc {
        self.name = ProcRead::Found(name.to_vec());
        self
    }

    pub fn uid(mut self, uid: ProcRead<u32>) -> Proc {
        self.uid = uid;
        self
    }

    pub fn ns(mut self, ns: ProcRead<u64>) -> Proc {
        self.ns = ns;
        self
    }

    pub fn cmdline(mut self, c: ProcRead<Vec<Vec<u8>>>) -> Proc {
        self.cmdline = c;
        self
    }

    pub fn environ(mut self, e: ProcRead<Env>) -> Proc {
        self.environ = e;
        self
    }
}

pub struct FakeProcs {
    pub procs: Vec<Proc>,
    pub listing_fails: bool,
}

impl FakeProcs {
    fn find(&self, pid: u32) -> Option<&Proc> {
        self.procs.iter().find(|p| p.pid == pid)
    }

    fn answer<T: Clone>(&self, pid: u32, f: impl Fn(&Proc) -> &ProcRead<T>) -> ProcRead<T> {
        self.find(pid).map_or(ProcRead::Gone, |p| f(p).clone())
    }
}

impl Procs for FakeProcs {
    fn pids(&self) -> Result<Vec<u32>> {
        if self.listing_fails {
            return Err(Error::new(Code::Internal, "cannot list the fake /proc"));
        }
        let mut pids: Vec<u32> = self.procs.iter().map(|p| p.pid).collect();
        pids.sort_unstable();
        Ok(pids)
    }

    fn stat(&self, pid: u32) -> ProcRead<ProcStat> {
        self.answer(pid, |p| &p.name).map(|name| ProcStat {
            name,
            state: b'S',
            ppid: 1,
            start_time: u64::from(pid),
        })
    }

    fn cmdline(&self, pid: u32) -> ProcRead<Vec<Vec<u8>>> {
        self.answer(pid, |p| &p.cmdline)
    }

    fn environ(&self, pid: u32) -> ProcRead<Env> {
        self.answer(pid, |p| &p.environ)
    }

    fn pid_ns(&self, pid: u32) -> ProcRead<u64> {
        self.answer(pid, |p| &p.ns)
    }

    fn inner_pid(&self, _pid: u32) -> ProcRead<u32> {
        ProcRead::Unknown
    }

    fn uid(&self, pid: u32) -> ProcRead<u32> {
        self.answer(pid, |p| &p.uid)
    }

    fn own_uid(&self) -> u32 {
        OWN_UID
    }
}

/// A context over the scripted processes.
pub fn ctx(paths: Paths, procs: Vec<Proc>) -> Ctx {
    ctx_raw(
        paths,
        FakeProcs {
            procs,
            listing_fails: false,
        },
    )
}

pub fn ctx_raw(paths: Paths, procs: FakeProcs) -> Ctx {
    let real = Ctx::system(paths);
    Ctx {
        procs: Arc::new(procs),
        clock: Arc::new(SystemClock),
        ..real
    }
}
