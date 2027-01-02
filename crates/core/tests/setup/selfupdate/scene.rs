//! The PC of the update tests: an install that runs from its AppImage in its
//! own unit, a release server and a user manager. The manager is a stand-in
//! that reads the unit and the drop-in as systemd does, so "what runs" is
//! always what the files on the disk say.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use podstage_core::auth::invite;
use podstage_core::auth::rights::Grant;
use podstage_core::config;
use podstage_core::error::Result;
use podstage_core::fsx::failpoint;
use podstage_core::locks::{self, FileGuard};
use podstage_core::run::{Ctx, Outcome};
use podstage_core::setup::release::{DOWNLOADS, RELEASE_PAGES, asset_name};
use podstage_core::setup::selfupdate::Watcher;
use podstage_core::setup::update::{self, Checked};
use podstage_core::setup::{desktop, install_unit, selfupdate, unit};
use podstage_proto::api::{DeviceRight, UpdateHandoff, UpdateInfo};
use podstage_testkit::{Quiet, World, put};
use sha2::{Digest, Sha256};

use crate::setup::{ctx, read};

pub const OWN: &str = env!("CARGO_PKG_VERSION");
/// Newer than any version of this program.
pub const NEW: &str = "999.1.0";
pub const NEW_BYTES: &[u8] = b"the next version";
/// Older than any.
pub const OLD: &str = "0.0.9";

pub fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn ran(status: i32, out: &str) -> Outcome {
    Outcome::Ran {
        status,
        out: out.to_owned(),
        err: String::new(),
        truncated: false,
    }
}

/// What runs on the PC and what the world outside answers.
#[derive(Default)]
pub struct Pc {
    /// The file the service runs, None while it is stopped.
    pub runs: Option<PathBuf>,
    /// The version each file is, which its service answers with.
    pub versions: BTreeMap<PathBuf, String>,
    /// Files whose service starts and says nothing.
    pub silent: BTreeSet<PathBuf>,
    /// The starts of the service so far.
    pub starts: Vec<PathBuf>,
    /// What a file says to `--version` instead of its version.
    pub says: BTreeMap<PathBuf, Outcome>,
    /// The exit status of a file asked whether it reads the settings.
    pub reads: i32,
    /// The release server: the version of the latest release, and its files.
    pub latest: &'static str,
    pub files: BTreeMap<String, Vec<u8>>,
    /// The exit status of curl for a file, which is then half there.
    pub cut: Option<i32>,
    /// The mode of the folder each download went to.
    pub modes: Vec<u32>,
}

/// The watcher's lock, let go when the job is over, a cut one too.
#[derive(Default)]
struct Held(Arc<Mutex<Option<FileGuard>>>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.lock().unwrap().take();
    }
}

pub struct Scene {
    pub world: World,
    pub ctx: Ctx,
    pub now: Arc<Mutex<Pc>>,
    /// The AppImage that runs, whatever a test makes of `ctx`.
    file: PathBuf,
}

/// The file the unit starts as systemd reads it: the drop-in's `ExecStart=`
/// before the unit's own.
pub fn starts(ctx: &Ctx) -> Option<PathBuf> {
    let unit = unit::path(&ctx.paths).unwrap();
    let exec = |text: String| {
        text.lines()
            .filter_map(|l| l.strip_prefix("ExecStart="))
            .rfind(|l| !l.is_empty())
            .map(|l| PathBuf::from(l.split('"').nth(1).unwrap()))
    };
    fs::read_to_string(drop_in(ctx))
        .ok()
        .and_then(exec)
        .or_else(|| fs::read_to_string(unit).ok().and_then(exec))
}

pub fn drop_in(ctx: &Ctx) -> PathBuf {
    ctx.paths
        .runtime_dir
        .clone()
        .unwrap()
        .join("systemd/user")
        .join(format!("{}.d", ctx.paths.unit_name()))
        .join("podstage-update.conf")
}

impl Scene {
    /// An install whose service runs from its AppImage in its own unit, a
    /// signed-in device, and a release NEW.
    pub fn new() -> Scene {
        let world = World::new();
        let ctx = ctx(&world);
        let now: Arc<Mutex<Pc>> = Arc::default();
        let file = ctx.paths.appimage.clone().unwrap();
        world.run().on("update-desktop-database", [""; 0]).ok("");
        world.run().podman();
        let scene = Scene {
            world,
            ctx,
            now,
            file,
        };
        scene.manager();
        scene.server();
        scene.release(NEW_BYTES, sha(NEW_BYTES));
        scene.file(scene.own(), OWN);
        scene.file(scene.new_file(), NEW);
        // Before the download the new file runs from the work folder.
        scene.file(scene.work().join(asset_name(NEW)), NEW);
        install_unit(&scene.ctx).unwrap();
        desktop::menu_entry(&scene.ctx, true).unwrap();
        scene.pc().runs = Some(scene.own());
        let invite = invite::create(&scene.ctx, None, Grant::of(DeviceRight::Play)).unwrap();
        invite::redeem(&scene.ctx, invite.code.as_str(), "tablet").unwrap();
        config::update(&scene.ctx, |c| {
            c.host.name = Some("a pc".to_owned());
            Ok(())
        })
        .unwrap();
        scene
    }

    /// [`Scene::new`] after an update from OLD, whose file is kept.
    pub fn updated() -> Scene {
        let scene = Scene::new();
        put(scene.older(), b"older");
        scene.file(scene.older(), OLD);
        scene.keep(&sha(b"older"));
        scene
    }

    pub fn own(&self) -> PathBuf {
        self.file.clone()
    }

    pub fn folder(&self) -> PathBuf {
        self.own().parent().unwrap().to_path_buf()
    }

    pub fn work(&self) -> PathBuf {
        self.folder().join(".podstage-update")
    }

    pub fn new_file(&self) -> PathBuf {
        self.folder().join(asset_name(NEW))
    }

    pub fn older(&self) -> PathBuf {
        self.folder().join(asset_name(OLD))
    }

    /// `file` says `version`, asked on the command line or as the service.
    pub fn file(&self, file: PathBuf, version: &str) {
        let said = format!("podstage {version}\n");
        let (now, path) = (self.now.clone(), file.clone());
        let run = self.world.run();
        run.on(file.as_os_str(), ["--version"])
            .answer_with(move |_| {
                let _ = failpoint::step("run --version");
                let now = now.lock().unwrap();
                now.says.get(&path).cloned().unwrap_or(ran(0, &said))
            });
        let now = self.now.clone();
        run.on(file.as_os_str(), [selfupdate::WATCH_ARG, "--reads"])
            .answer_with(move |_| ran(now.lock().unwrap().reads, ""));
        self.pc().versions.insert(file, version.to_owned());
    }

    pub fn pc(&self) -> MutexGuard<'_, Pc> {
        self.now.lock().unwrap()
    }

    fn manager(&self) {
        let run = self.world.run();
        let (ctx, now) = (self.ctx.clone(), self.now.clone());
        run.on("systemctl", ["--user"]).answer_with(move |cmd| {
            let _ = failpoint::step("systemctl");
            let args: Vec<&str> = cmd.args.iter().filter_map(|a| a.to_str()).collect();
            let mut now = now.lock().unwrap();
            let unit = ctx.paths.unit_name();
            match args[1] {
                "show" => {
                    let pid = now.runs.as_ref().map_or(0, |_| std::process::id());
                    let exec = now.runs.clone().or_else(|| starts(&ctx)).unwrap();
                    return ran(
                        0,
                        &format!("MainPID={pid}\nExecStart={{ path={} ; }}\n", exec.display()),
                    );
                }
                "stop" if args[2] == unit => now.runs = None,
                "restart" if args[2] == unit => {
                    let file = starts(&ctx).unwrap();
                    now.starts.push(file.clone());
                    now.runs = Some(file);
                }
                _ => {}
            }
            ran(0, "")
        });
    }

    /// The release server has NEW: its AppImage's `bytes` and the checksum
    /// `sum`.
    pub fn release(&self, bytes: &[u8], sum: String) {
        self.release_of(NEW, bytes, sum);
    }

    pub fn release_of(&self, version: &'static str, bytes: &[u8], sum: String) {
        let asset = asset_name(version);
        let mut pc = self.pc();
        pc.latest = version;
        pc.files = BTreeMap::from([
            (format!("{asset}.sha256"), sum.into_bytes()),
            (asset, bytes.to_vec()),
        ]);
    }

    fn server(&self) {
        let now = self.now.clone();
        let curl = self.world.run().on("curl", [""; 0]);
        curl.answer_with(move |cmd| {
            let _ = failpoint::step("curl");
            let mut pc = now.lock().unwrap();
            let url = cmd.args.last().unwrap().to_str().unwrap();
            let Some(at) = cmd.args.iter().position(|a| a == "--output") else {
                let named = |n: &String| serde_json::json!({"name": n});
                let assets: Vec<_> = pc.files.keys().map(named).collect();
                let latest = pc.latest;
                let answer = serde_json::json!({
                    "tag_name": format!("v{latest}"),
                    "html_url": format!("{RELEASE_PAGES}tag/v{latest}"),
                    "assets": assets,
                });
                return ran(0, &answer.to_string());
            };
            let to = PathBuf::from(&cmd.args[at + 1]);
            let folder = fs::metadata(to.parent().unwrap()).unwrap();
            pc.modes.push(folder.permissions().mode() & 0o777);
            let base = format!("{DOWNLOADS}v{}/", pc.latest);
            let Some(body) = url.strip_prefix(&base).and_then(|n| pc.files.get(n)) else {
                return ran(22, "");
            };
            if let Some(status) = pc.cut {
                fs::write(&to, &body[..body.len() / 2]).unwrap();
                return ran(status, "");
            }
            fs::write(&to, body).unwrap();
            ran(0, "")
        });
    }

    pub fn check(&self) -> UpdateInfo {
        match update::check(&self.ctx) {
            Checked::Info(info) => info,
            Checked::NotChecked(why) => panic!("{why}"),
        }
    }

    /// The job, with a watcher that answers as soon as it was started.
    pub fn install(&self) -> Result<String> {
        self.install_of(NEW)
    }

    pub fn install_of(&self, version: &str) -> Result<String> {
        self.handed_over(|| selfupdate::install(&self.ctx, version, &Quiet))
    }

    /// The job alone: what `systemd-run` does is the test's.
    pub fn install_alone(&self) -> Result<String> {
        selfupdate::install(&self.ctx, NEW, &Quiet).map(|h| h.version)
    }

    /// The press on *Back to*.
    pub fn back(&self) -> Result<String> {
        self.handed_over(|| selfupdate::back(&self.ctx, &Quiet))
    }

    /// Runs `job`; the watcher's process holds its lock from the moment
    /// `systemd-run` is called until the job is over.
    fn handed_over(&self, job: impl FnOnce() -> Result<UpdateHandoff>) -> Result<String> {
        let lock = self.ctx.paths.data_dir.join("runtime/update.lock");
        let held = Held::default();
        let keep = held.0.clone();
        self.world
            .run()
            .on("systemd-run", ["--user"])
            .once()
            .answer_with(move |_| {
                let _ = failpoint::step("systemd-run");
                *keep.lock().unwrap() = locks::file_lock(&lock, Duration::ZERO).ok();
                ran(0, "")
            });
        job().map(|h| h.version)
    }

    pub fn hand_over_answers(&self, answer: Outcome) {
        self.world
            .run()
            .on("systemd-run", ["--user"])
            .answer(answer);
    }

    /// The watcher, as its unit runs it.
    pub fn watch(&self) -> Result<()> {
        selfupdate::watch(&self.ctx, &|| self.asked())
    }

    /// The watcher, one try at a time ([`Watcher::go`]).
    pub fn watcher(&self) -> Watcher<'_> {
        Watcher::new(&self.ctx).unwrap()
    }

    /// What the service answers on its socket: its version.
    pub fn asked(&self) -> Option<String> {
        let now = self.pc();
        let file = now.runs.as_ref().filter(|f| !now.silent.contains(*f))?;
        now.versions.get(file).cloned()
    }

    /// The PC lost its power and starts again: nothing runs, the runtime
    /// folder is empty, and the unit starts what it names. Its service looks
    /// at the record first, as the version it is. Returns that version.
    pub fn power_back(&self) -> String {
        let runtime = self.ctx.paths.runtime_dir.clone().unwrap();
        if runtime.exists() {
            fs::remove_dir_all(&runtime).unwrap();
        }
        fs::create_dir_all(&runtime).unwrap();
        let file = starts(&self.ctx).expect("the unit names a file");
        assert!(file.is_file(), "the unit names {}", file.display());
        let mut now = self.pc();
        now.runs = Some(file.clone());
        let version = now.versions.get(&file).cloned().unwrap();
        drop(now);
        selfupdate::settle(&self.ctx_of(&file));
        version
    }

    /// The context of the program in `file`.
    pub fn ctx_of(&self, file: &Path) -> Ctx {
        let mut ctx = self.ctx.clone();
        ctx.paths.appimage = Some(file.to_path_buf());
        ctx
    }

    /// A session of sandbox `stream-a` runs.
    pub fn session(&self) {
        let podman = self.world.run().podman();
        podman.image("aaaaaaaaaaaa0001").add();
        podman
            .container("podstage-session-stream-a")
            .id("bbbbbbbbbbbb0001")
            .image("aaaaaaaaaaaa0001")
            .state("running")
            .session("stream-a")
            .add();
    }

    /// The older file is the kept one, recorded with `sha256`.
    pub fn keep(&self, sha256: &str) {
        let record = serde_json::json!({
            "previous": {"version": OLD, "file": self.older(), "sha256": sha256},
        });
        put(self.record_file(), record.to_string().as_bytes());
    }

    pub fn record_file(&self) -> PathBuf {
        self.ctx.paths.state_dir().join("update.json")
    }

    /// What is recorded, as it lies on the disk.
    pub fn record(&self) -> serde_json::Value {
        fs::read(self.record_file()).map_or(serde_json::Value::Null, |bytes| {
            serde_json::from_slice(&bytes).unwrap()
        })
    }

    /// Every file of this PC with its content.
    pub fn everything(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut found = BTreeMap::new();
        let mut folders = vec![self.world.root().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if let Ok(bytes) = fs::read(&path) {
                    found.insert(path, bytes);
                }
            }
        }
        found
    }

    pub fn runs(&self) -> Option<PathBuf> {
        self.pc().runs.clone()
    }

    pub fn named(&self) -> PathBuf {
        unit::read(&self.ctx.paths)
            .unwrap()
            .unwrap()
            .launcher
            .unwrap()
    }

    pub fn menu(&self) -> String {
        read(&desktop::menu_path(&self.ctx.paths).unwrap())
    }

    /// Config and device store as text.
    pub fn stores(&self) -> (String, String) {
        (
            read(&self.ctx.paths.config_file()),
            read(&self.ctx.paths.state_dir().join("web/devices.json")),
        )
    }

    /// As before anything was pressed, whatever was tried.
    pub fn untouched(&self, what: &str) {
        assert_eq!(self.named(), self.own(), "{what}");
        assert!(self.menu().contains(&self.own().display().to_string()));
        assert!(!self.new_file().exists(), "{what}: a new file stays");
        self.tidy(what);
    }

    /// Nothing of a change lies around.
    pub fn tidy(&self, what: &str) {
        assert!(!self.work().exists(), "{what}: the work folder stays");
        assert!(!drop_in(&self.ctx).exists(), "{what}: the drop-in stays");
        for name in ["update-copies", "update-copies.new"] {
            let path = self.ctx.paths.state_dir().join(name);
            assert!(!path.exists(), "{what}: {name} stays");
        }
        let running = selfupdate::state(&self.ctx.paths).and_then(|s| s.running);
        assert_eq!(running, None, "{what}");
    }
}

pub fn failed(scene: &Scene) -> Option<(String, String)> {
    selfupdate::state(&scene.ctx.paths)?
        .failed
        .map(|f| (f.version, f.why))
}

/// The kept version as recorded. The next one shows it; this one, which the
/// tests let stand for it, leaves itself out.
pub fn previous(scene: &Scene) -> Option<String> {
    let record = scene.record();
    record["previous"]["version"].as_str().map(str::to_owned)
}
