//! A session for the game runner: a temporary root with a sandbox HOME, a
//! share folder and a data folder (locks, saves, games), the runner run as
//! a process of this test binary, and a save engine at the staged path:
//! a script that records its calls and does what the scene's files say,
//! or this test binary running the real engine.

#![allow(dead_code)] // each test file uses a part of it

use std::cell::RefCell;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use podstage_core::runner::STAGED;
use podstage_proto::Sid;
use podstage_proto::api::{GameKind, PrefixMode};
use podstage_proto::session_files::{
    BuildRecordRef, GamesFile, ManifestGame, Ordered, ReasonCode, VaultPair,
};
use tempfile::TempDir;

/// The session stamp of every games list here.
pub const STARTED: u64 = 1_800_000_000;
/// Names the runner process's inputs: root, HOME, share folder, game id
/// and the arguments, one per line.
pub const RUNNER_ENV: &str = "PODSTAGE_TEST_RUNNER";
/// Names the real engine's arguments, one per line.
pub const ENGINE_ENV: &str = "PODSTAGE_TEST_ENGINE";
/// Names the file the descriptor helper writes.
pub const FDS_ENV: &str = "PODSTAGE_TEST_FDS";
/// Names a file the runner process opens without close-on-exec before it
/// runs, as a parent's descriptor it inherited.
pub const STRAY_ENV: &str = "PODSTAGE_TEST_STRAY";
/// A prefix lock's name: 16 hex digits.
pub const PREFIX_LOCK: &str = "0123456789abcdef.lock";

/// How long a test waits for a process or a file before it fails.
const PATIENCE: Duration = podstage_testkit::wait::LIVENESS;

pub struct Scene {
    _dir: Arc<TempDir>,
    pub root: PathBuf,
    pub data: PathBuf,
    pub sandbox: String,
    /// `root/<sandbox>`: the session's own files.
    pub seat: PathBuf,
    pub home: PathBuf,
    pub share: PathBuf,
    /// The host's anchors the runner gets (`Inside`): the session's sid,
    /// the bound vaults, the data folder (`PS_DATA_DIR`, empty for none).
    pub anchors: RefCell<Anchors>,
}

/// What the host tells the runner of its session.
#[derive(Debug, Clone)]
pub struct Anchors {
    pub session: String,
    pub vaults: Vec<PathBuf>,
    pub data: String,
}

/// A finished runner process.
#[derive(Debug)]
pub struct Ran {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Ran {
    /// The runner's own lines (`podstage: ...`) on stderr.
    pub fn said(&self) -> Vec<String> {
        self.stderr
            .lines()
            .filter_map(|l| l.strip_prefix("podstage: "))
            .map(str::to_owned)
            .collect()
    }
}

impl Scene {
    /// Session `stream-a` with the recording engine.
    pub fn new() -> Scene {
        let dir = tempfile::Builder::new()
            .prefix("runner-")
            .tempdir()
            .unwrap();
        let root = dir.path().canonicalize().unwrap();
        Scene::at(Arc::new(dir), root, "stream-a")
    }

    fn at(dir: Arc<TempDir>, root: PathBuf, sandbox: &str) -> Scene {
        let seat = root.join(sandbox);
        let data = root.join("data");
        let anchors = RefCell::new(Anchors {
            session: sandbox.to_owned(),
            vaults: vec![data.join("saves").join(sandbox)],
            data: data.display().to_string(),
        });
        let scene = Scene {
            anchors,
            _dir: dir,
            data: root.join("data"),
            home: seat.join("home"),
            share: seat.join("share"),
            seat,
            root,
            sandbox: sandbox.to_owned(),
        };
        for dir in [
            &scene.home,
            &scene.share,
            &scene.data.join("locks"),
            &scene.data.join("games"),
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        scene.recording_engine();
        scene
    }

    /// Another session on the same data folder.
    pub fn other(&self, sandbox: &str) -> Scene {
        Scene::at(self._dir.clone(), self.root.clone(), sandbox)
    }

    fn staged(&self) -> PathBuf {
        self.home.join(STAGED)
    }

    /// The engine at the staged path records each call in `engine.log`:
    /// its `$0`, its arguments and its save marker (`unset` when it has
    /// none). `pre` sleeps for the seconds in `pre.sleep`, then logs
    /// `pre-done`; `pre` and `post` exit with the code in `pre.exit` and
    /// `post.exit` (0 without).
    fn recording_engine(&self) {
        let s = self.seat.display();
        script(
            &self.staged(),
            &format!(
                r#"#!/bin/sh
log='{s}/engine.log'
{{ printf 'argv0=%s\n' "$0"; printf 'args=%s\n' "$*"; printf 'marker=%s\n' "${{PODSTAGE_SAVES_GAME-unset}}"; }} >> "$log"
[ "$2" = pre ] && [ -f '{s}/pre.sleep' ] && sleep "$(cat '{s}/pre.sleep')"
[ "$2" = pre ] && echo pre-done >> "$log"
[ -f '{s}/'"$2".exit ] && exit "$(cat '{s}/'"$2".exit)"
exit 0
"#
            ),
        );
    }

    /// The real engine at the staged path: this test binary, given the
    /// arguments through [`ENGINE_ENV`].
    pub fn real_engine(&self) {
        script(
            &self.staged(),
            &format!(
                r#"#!/bin/sh
PODSTAGE_TEST_ENGINE=$(printf '%s\n' "$@")
export PODSTAGE_TEST_ENGINE
exec '{}' --exact engine_helper --include-ignored --nocapture --test-threads 1 -q
"#,
                std::env::current_exe().unwrap().display()
            ),
        );
    }

    /// The recording engine's log, empty when it never ran.
    pub fn engine_log(&self) -> String {
        fs::read_to_string(self.seat.join("engine.log")).unwrap_or_default()
    }

    /// The `args=` lines of the recording engine's log.
    pub fn engine_calls(&self) -> Vec<String> {
        self.engine_log()
            .lines()
            .filter_map(|l| l.strip_prefix("args=saves "))
            .map(str::to_owned)
            .collect()
    }

    /// Writes `text` to `<seat>/<name>`: the recording engine's controls.
    pub fn control(&self, name: &str, text: &str) {
        fs::write(self.seat.join(name), text).unwrap();
    }

    /// A native game started by `sh -c script` in the sandbox HOME,
    /// startable everywhere.
    pub fn native(&self, id: &str, script: &str) -> ManifestGame {
        ManifestGame {
            id: id.to_owned(),
            name: title(id),
            kind: GameKind::Native,
            source: String::new(),
            prefix_kind: PrefixMode::None,
            argv: vec!["/bin/sh".into(), "-c".into(), script.to_owned()],
            cwd: self.home.display().to_string(),
            env: Ordered(Vec::new()),
            pv_rw: Vec::new(),
            pv_ro: Vec::new(),
            compat_dir: String::new(),
            compat_external: false,
            proton: String::new(),
            proton_name: String::new(),
            proton_pinned: false,
            gameid: String::new(),
            lock: String::new(),
            vault: String::new(),
            build_record: None,
            art: Ordered(Vec::new()),
            startable: true,
            startable_nosteam: true,
            reason: String::new(),
            reason_code: ReasonCode::None,
            reason_args: Ordered(Vec::new()),
        }
    }

    /// The games list of this session.
    pub fn games(&self, games: &[ManifestGame]) {
        self.games_of(&self.sandbox, games);
    }

    /// A games list that names `sandbox`.
    pub fn games_of(&self, sandbox: &str, games: &[ManifestGame]) {
        let list = GamesFile {
            version: 1,
            sandbox: Sid::parse(sandbox).unwrap(),
            started: STARTED,
            language: "en".into(),
            guide_hold_ms: 1500,
            autostart: String::new(),
            games: games.to_vec(),
        };
        let path = self.home.join(".local/share/podstage/games.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, serde_json::to_vec(&list).unwrap()).unwrap();
    }

    /// `data/locks/<name>`, made empty as the service makes it.
    pub fn lock_file(&self, name: &str) -> PathBuf {
        let path = self.data.join("locks").join(name);
        fs::write(&path, "").unwrap();
        path
    }

    /// The vault of game `id` in this session, made as the service makes
    /// it before a start (folder, `lock`, `pairs.json`, the save lock),
    /// with one pair: host folder `host`, sandbox folder `sandbox`.
    pub fn vault(&self, id: &str, host: &Path, sandbox: &Path) -> PathBuf {
        let vault = self.data.join("saves").join(&self.sandbox).join(id);
        fs::create_dir_all(&vault).unwrap();
        fs::write(vault.join("lock"), "").unwrap();
        let pair = VaultPair {
            host: host.to_string_lossy().into_owned(),
            sandbox: sandbox.to_string_lossy().into_owned(),
            host_real: Some(host.to_string_lossy().into_owned()),
            lock: None,
        };
        fs::write(
            vault.join("pairs.json"),
            serde_json::to_vec(&[pair]).unwrap(),
        )
        .unwrap();
        self.lock_file(&format!("save-{id}.lock"));
        fs::create_dir_all(host).unwrap();
        fs::create_dir_all(sandbox).unwrap();
        vault
    }

    /// The shared vault `data/saves/_shared/<id>`, made as [`Scene::vault`]
    /// makes one; `bound` lists it in the host's vaults of this session.
    pub fn shared_vault(&self, id: &str, bound: bool) -> PathBuf {
        let vault = self.data.join("saves/_shared").join(id);
        fs::create_dir_all(&vault).unwrap();
        fs::write(vault.join("lock"), "").unwrap();
        fs::write(vault.join("pairs.json"), "[]").unwrap();
        self.lock_file(&format!("save-{id}.lock"));
        if bound {
            self.anchors.borrow_mut().vaults.push(vault.clone());
        }
        vault
    }

    /// A vault the recording engine is given: folders only matter to the
    /// real engine.
    pub fn plain_vault(&self, id: &str) -> PathBuf {
        let host = self.root.join("host-saves").join(id);
        let sandbox = self.home.join("saves").join(id);
        self.vault(id, &host, &sandbox)
    }

    /// The build record reference of game `id`: its folder in `data/games`.
    pub fn build_record(&self, id: &str, tool: &str) -> BuildRecordRef {
        let dir = self.data.join("games").join(id);
        fs::create_dir_all(&dir).unwrap();
        BuildRecordRef {
            path: dir.join("proton-build").to_string_lossy().into_owned(),
            sandbox: Sid::parse(&self.sandbox).unwrap(),
            tool: tool.to_owned(),
        }
    }

    /// A Proton folder `root/tools/<name>` whose `version` holds `version`.
    pub fn tool(&self, name: &str, version: &[u8]) -> PathBuf {
        let dir = self.root.join("tools").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("version"), version).unwrap();
        fs::write(dir.join("proton"), "").unwrap();
        dir
    }

    /// The runner process for `id` with `args`, not started.
    pub fn runner(&self, id: &str, args: &[&str]) -> Command {
        let anchors = self.anchors.borrow();
        let vaults: Vec<String> = anchors
            .vaults
            .iter()
            .map(|v| v.display().to_string())
            .collect();
        let mut spec = vec![
            self.root.display().to_string(),
            self.home.display().to_string(),
            self.share.display().to_string(),
            anchors.session.clone(),
            vaults.join(":"),
            anchors.data.clone(),
            id.to_owned(),
        ];
        spec.extend(args.iter().map(|a| (*a).to_owned()));
        let mut cmd = helper("runner_helper");
        cmd.env(RUNNER_ENV, spec.join("\n"))
            .env_remove("PODSTAGE_SAVES_GAME")
            .env_remove("PRESSURE_VESSEL_FILESYSTEMS_RW")
            .env_remove("PRESSURE_VESSEL_FILESYSTEMS_RO")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    /// Runs the runner for `id` with `args` to its end.
    pub fn run(&self, id: &str, args: &[&str]) -> Ran {
        finish(self.runner(id, args).spawn().unwrap())
    }

    pub fn home_file(&self, rel: &str) -> PathBuf {
        self.home.join(rel)
    }

    pub fn read_home(&self, rel: &str) -> Option<String> {
        fs::read_to_string(self.home.join(rel)).ok()
    }

    pub fn json(&self, path: &Path) -> serde_json::Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }
}

/// This test binary as a process that runs only test `name`.
pub fn helper(name: &str) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        name,
        "--include-ignored",
        "--nocapture",
        "--test-threads",
        "1",
        "-q",
    ]);
    cmd
}

/// The argv of a game that is this test binary writing its descriptors to
/// the file in [`FDS_ENV`].
pub fn fds_game() -> Vec<String> {
    let mut argv = vec![std::env::current_exe().unwrap().display().to_string()];
    argv.extend(
        [
            "--exact",
            "fds_helper",
            "--include-ignored",
            "--nocapture",
            "--test-threads",
            "1",
            "-q",
        ]
        .map(str::to_owned),
    );
    argv
}

/// Waits for `child` and collects its output.
pub fn finish(mut child: Child) -> Ran {
    let status = wait(&mut child);
    let mut stdout = String::new();
    let mut stderr = String::new();
    if let Some(mut out) = child.stdout.take() {
        out.read_to_string(&mut stdout).unwrap();
    }
    if let Some(mut err) = child.stderr.take() {
        err.read_to_string(&mut stderr).unwrap();
    }
    Ran {
        code: status.code(),
        stdout,
        stderr,
    }
}

/// Waits for `child` to end; kills it and fails after the patience.
pub fn wait(child: &mut Child) -> ExitStatus {
    let until = Instant::now() + PATIENCE;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() > until {
            let _ = child.kill();
            panic!("process {} did not end", child.id());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether `child` still runs after `d`.
pub fn alive_after(child: &mut Child, d: Duration) -> bool {
    std::thread::sleep(d);
    child.try_wait().unwrap().is_none()
}

/// Waits until `check` holds; fails after the patience.
pub fn until(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !check() {
        assert!(Instant::now() < deadline, "waited in vain for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// An executable script at `path` ([`podstage_testkit::script`]).
pub fn script(path: &Path, text: &str) {
    podstage_testkit::script(path, text);
}

/// `Example Game` for `example-game`, the words of the id capitalised.
pub fn title(id: &str) -> String {
    id.split('-')
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether someone holds the flock on `path`: a probe as the host's.
pub fn held(path: &Path) -> bool {
    let file = fs::File::open(path).unwrap();
    match file.try_lock() {
        Ok(()) => {
            file.unlock().unwrap();
            false
        }
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(std::fs::TryLockError::Error(e)) => panic!("probe of {}: {e}", path.display()),
    }
}

/// Signals `pid`.
pub fn signal(pid: u32, sig: rustix::process::Signal) {
    let pid = rustix::process::Pid::from_raw(pid as i32).unwrap();
    rustix::process::kill_process(pid, sig).unwrap();
}
