//! A save bench: a temporary root with host and sandbox folders, a vault
//! with its pairs and its lock (made as the service makes them before a
//! start), a clock that stands still and a scripted process table.

#![allow(dead_code)] // each test crate uses a part of it

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use podstage_core::error::Result;
use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_core::saves::engine::{self, Ending, Outcome};
use podstage_core::saves::vault::Vault;
use podstage_core::sys::Clock;
use podstage_proto::api::Side;
use podstage_proto::session_files::{VaultPair, VaultStateFile};
use podstage_testkit::{FakeProcs, FakeRun, fake_pid};
use tempfile::TempDir;

/// The runner's pid, recorded in the marker.
pub const RUNNER: u32 = fake_pid(4242);
pub const GAME: &str = "example-game";
/// The pid namespace inode of the engine and the runner.
pub const NS: u64 = 4_026_531_836;

/// A clock that stands still at `secs`; `sleep` moves it.
pub struct FixClock {
    base: Instant,
    secs: u64,
    offset: Mutex<Duration>,
}

impl FixClock {
    pub fn at(secs: u64) -> FixClock {
        FixClock {
            base: Instant::now(),
            secs,
            offset: Mutex::new(Duration::ZERO),
        }
    }

    pub fn advance(&self, d: Duration) {
        *self.offset.lock().unwrap() += d;
    }
}

impl Clock for FixClock {
    fn now(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(self.secs) + *self.offset.lock().unwrap()
    }

    fn monotonic(&self) -> Instant {
        self.base + *self.offset.lock().unwrap()
    }

    fn sleep(&self, d: Duration) {
        self.advance(d);
    }
}

pub struct Bench {
    _dir: TempDir,
    pub root: PathBuf,
    pub procs: Arc<FakeProcs>,
    pub clock: Arc<FixClock>,
    pub ctx: Ctx,
}

impl Bench {
    /// `pairs` pairs `host/saves-N` and `sandbox/saves-N` (both made), host
    /// real folders `real/saves-N`; the engine itself is a process of the
    /// table, the runner is one, nothing carries the marker.
    pub fn new(pairs: usize) -> Bench {
        let dir = tempfile::Builder::new().prefix("saves-").tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let procs = Arc::new(FakeProcs::new());
        procs.add_complete(std::process::id(), "podstage").cmdline([
            "/run/podstage/bin/podstage",
            "saves",
            "pre",
        ]);
        procs
            .add_complete(RUNNER, "podstage")
            .cmdline(["podstage", "game-run"]);
        let clock = Arc::new(FixClock::at(1_800_000_000));
        let ctx = Ctx {
            paths: Paths::under(&root),
            run: Arc::new(FakeRun::new()),
            procs: procs.clone(),
            clock: clock.clone(),
        };
        let bench = Bench {
            _dir: dir,
            root,
            procs,
            clock,
            ctx,
        };
        fs::create_dir_all(bench.vault_dir()).unwrap();
        fs::write(bench.vault_dir().join("lock"), "").unwrap();
        let list: Vec<VaultPair> = (0..pairs).map(|i| bench.pair(i)).collect();
        bench.set_pairs(&list);
        for i in 0..pairs {
            fs::create_dir_all(bench.host(i)).unwrap();
            fs::create_dir_all(bench.sandbox(i)).unwrap();
        }
        bench
    }

    pub fn host(&self, i: usize) -> PathBuf {
        self.root.join(format!("host/saves-{i}"))
    }

    pub fn sandbox(&self, i: usize) -> PathBuf {
        self.root.join(format!("sandbox/saves-{i}"))
    }

    pub fn vault_dir(&self) -> PathBuf {
        self.root.join("data/saves/stream-a").join(GAME)
    }

    pub fn pair(&self, i: usize) -> VaultPair {
        VaultPair {
            host: self.host(i).to_string_lossy().into_owned(),
            sandbox: self.sandbox(i).to_string_lossy().into_owned(),
            host_real: Some(
                self.root
                    .join(format!("real/saves-{i}"))
                    .to_string_lossy()
                    .into_owned(),
            ),
            lock: None,
        }
    }

    pub fn set_pairs(&self, pairs: &[VaultPair]) {
        fs::write(
            self.vault_dir().join("pairs.json"),
            serde_json::to_vec(pairs).unwrap(),
        )
        .unwrap();
    }

    pub fn vault(&self) -> Vault {
        Vault::open(&self.vault_dir()).unwrap()
    }

    pub fn pre(&self) -> Outcome {
        self.try_pre().unwrap()
    }

    pub fn try_pre(&self) -> Result<Outcome> {
        engine::pre(&self.ctx, &self.vault(), GAME, RUNNER)
    }

    pub fn post(&self, ending: Ending) -> Outcome {
        self.try_post(ending).unwrap()
    }

    pub fn try_post(&self, ending: Ending) -> Result<Outcome> {
        engine::post(&self.ctx, &self.vault(), ending)
    }

    pub fn resolve(&self, keep: Side) -> Result<Outcome> {
        engine::resolve(&self.ctx, &self.vault(), keep)
    }

    pub fn restore(&self, name: &str) -> Result<Outcome> {
        engine::restore(&self.ctx, &self.vault(), name)
    }

    /// The runner's game ended: the runner is gone from the table.
    pub fn runner_gone(&self) {
        self.procs.remove(RUNNER);
    }

    /// `state.json` as written.
    pub fn state(&self) -> VaultStateFile {
        serde_json::from_slice(&fs::read(self.vault_dir().join("state.json")).unwrap()).unwrap()
    }

    pub fn status(&self, i: usize) -> Option<String> {
        self.state()
            .pairs
            .get(&i.to_string())
            .and_then(|e| e.status.clone())
    }

    pub fn snapshots(&self) -> Vec<String> {
        let mut out: Vec<String> = match fs::read_dir(self.vault_dir().join("snapshots")) {
            Ok(rd) => rd
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect(),
            Err(_) => Vec::new(),
        };
        out.sort();
        out
    }

    /// The paths the agreed state of pair `i` names, in order.
    pub fn agreed(&self, i: usize) -> Vec<String> {
        self.state()
            .pairs
            .get(&i.to_string())
            .and_then(|e| e.manifest.as_ref())
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// The bytes of every file below the vault folder, by relative path.
    pub fn vault_bytes(&self) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        collect(&self.vault_dir(), &self.vault_dir(), &mut out);
        out
    }
}

/// Agrees the contents of pair 0 through a first pre (host to sandbox)
/// and the runner's post, leaving no marker.
pub fn synced(b: &Bench, content: &[(&str, &str)]) {
    for (rel, text) in content {
        put(&b.host(0), rel, text);
    }
    b.pre();
    b.post(Ending::Returned);
    assert_eq!(files(&b.sandbox(0)), files(&b.host(0)));
}

/// Writes `content` to `rel` below `dir`, making folders.
pub fn put(dir: &Path, rel: &str, content: &str) {
    let path = dir.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// Sets the mtime of `rel` below `dir` to `secs`.
pub fn touch(dir: &Path, rel: &str, secs: u64) {
    let f = fs::File::options().write(true).open(dir.join(rel)).unwrap();
    f.set_modified(UNIX_EPOCH + Duration::from_secs(secs))
        .unwrap();
}

pub fn link(dir: &Path, rel: &str, target: &Path) {
    symlink(target, dir.join(rel)).unwrap();
}

/// A special file kind a save folder may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Special {
    Fifo,
    Socket,
}

/// Makes a special file of `kind` at `rel` below `dir`, with its folders.
pub fn special(dir: &Path, rel: &str, kind: Special) {
    let path = dir.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    match kind {
        Special::Fifo => {
            rustix::fs::mkfifoat(
                rustix::fs::CWD,
                &path,
                rustix::fs::Mode::from_raw_mode(0o600),
            )
            .unwrap();
        }
        Special::Socket => drop(std::os::unix::net::UnixListener::bind(&path).unwrap()),
    }
}

/// What `path` is, not following a link: `file`, `dir`, `link`, `fifo`,
/// `socket`, `other` or `absent`.
pub fn kind(path: &Path) -> &'static str {
    use std::os::unix::fs::FileTypeExt;
    match fs::symlink_metadata(path).map(|m| m.file_type()) {
        Err(_) => "absent",
        Ok(t) if t.is_symlink() => "link",
        Ok(t) if t.is_dir() => "dir",
        Ok(t) if t.is_file() => "file",
        Ok(t) if t.is_fifo() => "fifo",
        Ok(t) if t.is_socket() => "socket",
        Ok(_) => "other",
    }
}

/// Regular files below `dir` as text, by relative path; links are not
/// followed and not listed. None when `dir` is missing.
pub fn files(dir: &Path) -> Option<BTreeMap<String, String>> {
    if !dir.is_dir() {
        return None;
    }
    let mut bytes = BTreeMap::new();
    collect(dir, dir, &mut bytes);
    Some(
        bytes
            .into_iter()
            .map(|(k, v)| (k, String::from_utf8_lossy(&v).into_owned()))
            .collect(),
    )
}

fn collect(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let meta = fs::symlink_metadata(&path).unwrap();
        if meta.is_dir() {
            collect(root, &path, out);
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            out.insert(rel, fs::read(&path).unwrap());
        }
    }
}

/// A map of `(rel, content)` pairs.
pub fn tree(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
    entries
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// The message of a log line, without stamp and phase.
pub fn message(line: &str) -> &str {
    line.splitn(3, ' ').nth(2).unwrap_or("")
}

/// The messages of an outcome.
pub fn said(out: &Outcome) -> Vec<&str> {
    out.lines.iter().map(|l| message(l)).collect()
}
