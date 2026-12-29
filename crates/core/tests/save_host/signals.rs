//! A process table that records the signals sent to it: a process ends at
//! SIGKILL, and at SIGTERM unless the test made it stubborn; one the test
//! made refusing answers every signal with `PermissionDenied` and lives.

#![allow(dead_code)] // each part uses some of it

use std::collections::BTreeSet;
use std::io;
use std::sync::{Arc, Mutex};

use podstage_core::error::Result;
use podstage_core::run::Ctx;
use podstage_core::sys::{ProcRead, ProcStat, Procs, Signal};
use podstage_testkit::FakeProcs;

pub struct Signals {
    pub inner: Arc<FakeProcs>,
    pub sent: Mutex<Vec<(u32, Signal)>>,
    /// Pids that live through SIGTERM.
    pub stubborn: Mutex<BTreeSet<u32>>,
    /// Pids that may not be signalled.
    pub refusing: Mutex<BTreeSet<u32>>,
}

impl Signals {
    pub fn over(inner: Arc<FakeProcs>) -> Arc<Signals> {
        Arc::new(Signals {
            inner,
            sent: Mutex::new(Vec::new()),
            stubborn: Mutex::new(BTreeSet::new()),
            refusing: Mutex::new(BTreeSet::new()),
        })
    }

    pub fn sent(&self) -> Vec<(u32, Signal)> {
        self.sent.lock().unwrap().clone()
    }

    /// The pids that got any signal, ascending.
    pub fn signalled(&self) -> BTreeSet<u32> {
        self.sent().into_iter().map(|(p, _)| p).collect()
    }
}

/// `ctx` with `procs` as its process table.
pub fn with_procs(ctx: &Ctx, procs: Arc<Signals>) -> Ctx {
    Ctx {
        procs,
        ..ctx.clone()
    }
}

impl Procs for Signals {
    fn pids(&self) -> Result<Vec<u32>> {
        self.inner.pids()
    }
    fn stat(&self, pid: u32) -> ProcRead<ProcStat> {
        self.inner.stat(pid)
    }
    fn cmdline(&self, pid: u32) -> ProcRead<Vec<Vec<u8>>> {
        self.inner.cmdline(pid)
    }
    fn environ(&self, pid: u32) -> ProcRead<Vec<(Vec<u8>, Vec<u8>)>> {
        self.inner.environ(pid)
    }
    fn pid_ns(&self, pid: u32) -> ProcRead<u64> {
        self.inner.pid_ns(pid)
    }
    fn inner_pid(&self, pid: u32) -> ProcRead<u32> {
        self.inner.inner_pid(pid)
    }
    fn uid(&self, pid: u32) -> ProcRead<u32> {
        self.inner.uid(pid)
    }
    fn own_uid(&self) -> u32 {
        self.inner.own_uid()
    }
    fn signal(&self, pid: u32, sig: Signal) -> io::Result<()> {
        self.sent.lock().unwrap().push((pid, sig));
        if self.refusing.lock().unwrap().contains(&pid) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let ends = sig == Signal::Kill || !self.stubborn.lock().unwrap().contains(&pid);
        if ends {
            self.inner.remove(pid);
        }
        Ok(())
    }
}
