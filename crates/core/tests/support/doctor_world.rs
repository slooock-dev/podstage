//! A machine for the doctor tests: a temp tree (host files, home, config
//! and data folders), a runner that answers by command line and keeps
//! every call, and the ports a test holds by name ([`Table`]). Nothing of
//! the real machine is looked at, no port is bound and no program is
//! started. A command the test did not script answers `NotFound`, and is
//! listed in [`Sim::unscripted`].

// Each test binary uses a part of this module.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use podstage_core::config::{self, Config, SandboxConfig};
use podstage_core::doctor::{Host, Report, Row};
use podstage_core::error::{Error, Result};
use podstage_core::paths::Paths;
use podstage_core::run::{Cmd, Ctx, Outcome, Progress, Runner, Stream};
use podstage_core::sys::{Port, ProcRead, ProcStat, Procs, Proto, SystemClock, SystemProcs};
use podstage_proto::{Code, Sid};

/// The user name the scripted `id -un` answers; the tests assert it never
/// reaches a detail string.
pub const USER: &str = "player1";

#[derive(Default)]
pub struct Sim {
    answers: Mutex<BTreeMap<String, Outcome>>,
    calls: Mutex<Vec<Cmd>>,
    detached: Mutex<Vec<String>>,
    once: Mutex<BTreeMap<String, Outcome>>,
    unscripted: Mutex<Vec<String>>,
}

impl Sim {
    /// `line` (program and arguments, blank separated) answers `answer`.
    pub fn on(&self, line: &str, answer: Outcome) {
        self.answers.lock().unwrap().insert(line.to_owned(), answer);
    }

    /// `line` answers `answer` for its first call only; later calls get
    /// the answer of [`Sim::on`], or `NotFound`.
    pub fn on_once(&self, line: &str, answer: Outcome) {
        self.once.lock().unwrap().insert(line.to_owned(), answer);
    }

    /// Every program answers `NoAnswer`: all scripted answers are replaced.
    pub fn silent(&self) {
        let mut answers = self.answers.lock().unwrap();
        for answer in answers.values_mut() {
            *answer = Outcome::NoAnswer;
        }
        drop(answers);
        self.on("*", Outcome::NoAnswer);
    }

    /// Programs a check tried to start detached; none may.
    pub fn detached(&self) -> Vec<String> {
        self.detached.lock().unwrap().clone()
    }

    pub fn calls(&self) -> Vec<Cmd> {
        self.calls.lock().unwrap().clone()
    }

    pub fn unscripted(&self) -> Vec<String> {
        self.unscripted.lock().unwrap().clone()
    }

    pub fn clear(&self) {
        self.calls.lock().unwrap().clear();
        self.unscripted.lock().unwrap().clear();
    }
}

impl Runner for Sim {
    fn run_lines(&self, cmd: &Cmd, on_line: &mut dyn FnMut(Stream, &[u8])) -> Outcome {
        let line = cmd.display();
        self.calls.lock().unwrap().push(cmd.clone());
        let first = self.once.lock().unwrap().remove(&line);
        let answers = self.answers.lock().unwrap();
        let answer = first.or_else(|| answers.get(&line).or_else(|| answers.get("*")).cloned());
        drop(answers);
        let Some(answer) = answer else {
            self.unscripted.lock().unwrap().push(line);
            return Outcome::NotFound;
        };
        if let Outcome::Ran { out, err, .. } = &answer {
            for (stream, text) in [(Stream::Out, out), (Stream::Err, err)] {
                for l in text.lines() {
                    on_line(stream, l.as_bytes());
                }
            }
        }
        answer
    }

    fn spawn_detached(&self, cmd: &Cmd) -> Result<u32> {
        self.detached.lock().unwrap().push(cmd.display());
        Err(Error::new(
            Code::Internal,
            "no program starts in a doctor test",
        ))
    }
}

pub fn ran(status: i32, out: &str) -> Outcome {
    Outcome::Ran {
        status,
        out: out.to_owned(),
        err: String::new(),
        truncated: false,
    }
}

pub fn failed(status: i32, err: &str) -> Outcome {
    Outcome::Ran {
        status,
        out: String::new(),
        err: err.to_owned(),
        truncated: false,
    }
}

/// Progress lines of a run, in order.
#[derive(Default)]
pub struct Lines(Mutex<Vec<String>>);

impl Lines {
    pub fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

impl Progress for Lines {
    fn step(&self, line: &str) {
        self.0.lock().unwrap().push(line.to_owned());
    }
}

/// The doctor's process table: the fixture's empty `/proc`, and the TCP
/// ports a test holds ([`World::hold`]). A port bind of the doctor would
/// otherwise find a default port (47984, 47989, 47800) taken by a sibling
/// test, a browser or a live install, and turn its row.
pub struct Table {
    procs: SystemProcs,
    held: Mutex<BTreeSet<Port>>,
}

impl Procs for Table {
    fn pids(&self) -> Result<Vec<u32>> {
        self.procs.pids()
    }
    fn stat(&self, pid: u32) -> ProcRead<ProcStat> {
        self.procs.stat(pid)
    }
    fn cmdline(&self, pid: u32) -> ProcRead<Vec<Vec<u8>>> {
        self.procs.cmdline(pid)
    }
    fn environ(&self, pid: u32) -> ProcRead<Vec<(Vec<u8>, Vec<u8>)>> {
        self.procs.environ(pid)
    }
    fn pid_ns(&self, pid: u32) -> ProcRead<u64> {
        self.procs.pid_ns(pid)
    }
    fn inner_pid(&self, pid: u32) -> ProcRead<u32> {
        self.procs.inner_pid(pid)
    }
    fn uid(&self, pid: u32) -> ProcRead<u32> {
        self.procs.uid(pid)
    }
    fn own_uid(&self) -> u32 {
        self.procs.own_uid()
    }
    fn port_held(&self, port: Port) -> Result<bool> {
        Ok(self.held.lock().unwrap().contains(&port))
    }
}

pub struct World {
    pub dir: tempfile::TempDir,
    pub sim: Arc<Sim>,
    pub table: Arc<Table>,
    pub ctx: Ctx,
    pub host: Host,
}

impl World {
    /// A machine where nothing is installed and every program is missing,
    /// except `id -un`, which names [`USER`].
    pub fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let paths = Paths::under(&root);
        fs::create_dir_all(paths.home.as_ref().unwrap()).unwrap();
        // No process of this machine reaches a check.
        fs::create_dir_all(root.join("proc")).unwrap();
        let sim = Arc::new(Sim::default());
        sim.on("id -un", ran(0, &format!("{USER}\n")));
        let table = Arc::new(Table {
            procs: SystemProcs::at(&root.join("proc")),
            held: Mutex::new(BTreeSet::new()),
        });
        let ctx = Ctx {
            paths,
            run: sim.clone(),
            procs: table.clone(),
            clock: Arc::new(SystemClock),
        };
        let host = Host::under(&root.join("host"));
        fs::create_dir_all(root.join("host")).unwrap();
        World {
            dir,
            sim,
            table,
            ctx,
            host,
        }
    }

    /// TCP port `port` is held by some program from now on.
    pub fn hold(&self, port: u16) {
        let port = Port {
            proto: Proto::Tcp,
            port,
        };
        self.table.held.lock().unwrap().insert(port);
    }

    /// TCP port `port` is free from now on.
    pub fn free(&self, port: u16) {
        let port = Port {
            proto: Proto::Tcp,
            port,
        };
        self.table.held.lock().unwrap().remove(&port);
    }

    pub fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    pub fn home(&self) -> PathBuf {
        self.ctx.paths.home.clone().unwrap()
    }

    /// A file of the system, `abs` an absolute path such as `/etc/ufw/ufw.conf`.
    pub fn system_file(&self, abs: &str, text: &str) {
        let path = self.host.path(abs);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// A file below the temp root, next to the config and data folders.
    pub fn root_file(&self, rel: &str, text: &str) {
        let path = self.root().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// A file below the user's home.
    pub fn home_file(&self, rel: &str, text: &str) {
        let path = self.home().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// A file below the data folder.
    pub fn data_file(&self, rel: &str, text: &str) {
        let path = self.ctx.paths.data_dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// `podstage.toml` as `cfg` says.
    pub fn config(&self, edit: impl FnOnce(&mut Config)) {
        config::update(&self.ctx, |cfg| {
            edit(cfg);
            Ok(())
        })
        .unwrap();
    }

    /// One sandbox per base, the head at the first of them.
    pub fn bases(&self, bases: &[u16]) {
        self.config(|cfg| {
            cfg.sandboxes = bases
                .iter()
                .enumerate()
                .map(|(i, base)| {
                    SandboxConfig::new(Sid::parse(&format!("stream-{}", letter(i))).unwrap(), *base)
                })
                .collect();
            if let Some(first) = bases.first() {
                cfg.host.port_base = *first;
            }
        });
    }

    pub fn run_all(&self) -> Report {
        let report = podstage_core::doctor::run_all_on(&self.ctx, &self.host, &Lines::default());
        report.rows.iter().for_each(no_crash);
        report
    }

    pub fn row(&self, id: &str) -> Row {
        let row = podstage_core::doctor::run_on(&self.ctx, &self.host, id).unwrap();
        no_crash(&row);
        row
    }
}

/// A check that panics is a failed row "check crashed"; a test that does
/// not look for it would read a bug as a verdict.
pub fn no_crash(row: &Row) {
    assert!(
        !row.detail.starts_with("check crashed"),
        "{} crashed",
        row.id
    );
}

fn letter(i: usize) -> char {
    char::from(b'a' + u8::try_from(i).unwrap())
}

/// `(relative path, kind, size, mtime nanoseconds)` of everything below
/// `root`, sorted: what a run must leave as it found it.
pub fn snapshot(root: &Path) -> Vec<(String, String, u64, i128)> {
    use std::os::unix::fs::MetadataExt;
    let mut out = Vec::new();
    // The root's own entry: its modification time changes when an entry
    // is created or removed directly below it.
    let own = fs::symlink_metadata(root).unwrap();
    out.push((
        String::new(),
        "root".to_owned(),
        0,
        i128::from(own.mtime()) * 1_000_000_000 + i128::from(own.mtime_nsec()),
    ));
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let kind = if meta.is_dir() {
                todo.push(path.clone());
                "dir"
            } else if meta.is_symlink() {
                "link"
            } else {
                "file"
            };
            let nanos = i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec());
            out.push((
                path.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                kind.to_owned(),
                meta.len(),
                nanos,
            ));
        }
    }
    out.sort();
    out
}
