//! A machine for the monitor: sandboxes `stream-a` and `stream-b`, their
//! HOMEs, planted session states, podman's table and a fake host tree.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use podstage_core::config::{self, Surface};
use podstage_core::monitor::{Monitor, SessionSnapshot, Snapshot};
use podstage_core::run::Ctx;
use podstage_core::session::Kind;
use podstage_core::session::state::{self, Record};
use podstage_proto::Sid;
use podstage_proto::api::Origin;
use podstage_testkit::{PodmanFake, World};

/// The stamp of a planted session: 100 s before the world's clock.
pub const STARTED: u64 = 1_799_999_900;
/// The world's clock.
pub const NOW: u64 = 1_800_000_000;
/// The session image's id.
pub const IMAGE: &str = "1111111111111111111111111111111111111111111111111111111111111111";

pub fn sid(name: &str) -> Sid {
    Sid::parse(name).unwrap()
}

pub fn container_id(n: u32) -> String {
    format!("{n:064x}")
}

pub fn put(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// Writes `bytes` with the modification time `secs`.
pub fn put_at(path: &Path, bytes: &[u8], secs: u64) {
    put(path, bytes);
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(secs))
        .unwrap();
}

pub struct Scene {
    pub w: World,
    pub ctx: Ctx,
    pub pod: PodmanFake,
}

pub fn scene() -> Scene {
    scene_with("")
}

pub fn scene_with(tail: &str) -> Scene {
    let w = World::new();
    let pod = w.run().podman();
    let ctx = w.ctx();
    w.config(&format!(
        "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 57000\n\n\
         [[sandbox]]\nname = \"stream-b\"\nport_base = 57300\n{tail}"
    ));
    w.sandbox("stream-a");
    w.sandbox("stream-b");
    pod.image(IMAGE).add();
    let s = Scene { w, ctx, pod };
    s.host_tree();
    s
}

impl Scene {
    pub fn home(&self, name: &str) -> PathBuf {
        self.w.paths().data_dir.join("homes").join(name)
    }

    pub fn root(&self) -> PathBuf {
        self.w.root().join("host")
    }

    /// An idle CPU, 16 GiB of which 4 GiB are free, no GPU.
    pub fn host_tree(&self) {
        put(&self.root().join("proc/stat"), b"cpu 100 0 0 900 0 0 0\n");
        put(
            &self.root().join("proc/meminfo"),
            b"MemTotal:       16777216 kB\nMemFree: 1 kB\nMemAvailable:    4194304 kB\n",
        );
    }

    pub fn config(&self) -> config::Config {
        config::load(&self.ctx).unwrap()
    }

    /// The state of a session of `name`, without a container.
    pub fn plant(&self, name: &str, kind: Kind, surface: Surface, id: u32) {
        let record = Record {
            owner: format!("owner-{name}"),
            started: STARTED,
            origin: Origin::Surface,
            kind,
            surface,
            resolution: "1920x1080@60".to_owned(),
            container: Some(container_id(id)),
            home: self.home(name),
            library_rw: false,
            writes: None,
            prefixes: Vec::new(),
            kept: Vec::new(),
            app: None,
            mouse_keyboard: true,
        };
        state::save(&self.ctx, &sid(name), &record).unwrap();
    }

    /// [`Scene::plant`] and a running container in podman's table.
    pub fn running(&self, name: &str, surface: Surface, id: u32) {
        self.plant(name, Kind::Play, surface, id);
        self.pod
            .container(&format!("podstage-session-{name}"))
            .id(&container_id(id))
            .state("running")
            .image(IMAGE)
            .session(name)
            .add();
    }

    pub fn snap(&self, monitor: &mut Monitor) -> Snapshot {
        monitor.snapshot(&self.ctx, &self.config())
    }

    pub fn one(&self, name: &str) -> SessionSnapshot {
        let mut m = Monitor::at(&self.root());
        let snap = self.snap(&mut m);
        session(&snap, name).clone()
    }

    pub fn playing(&self, name: &str, json: &str) {
        put(
            &self.home(name).join(".cache/podstage/playing.json"),
            json.as_bytes(),
        );
    }

    /// A `perf.json` written `ago` seconds before the clock's time.
    pub fn perf(&self, name: &str, json: &str, ago: u64) {
        let dir = self.w.paths().share_dir(&sid(name)).join("app");
        let now = self.ctx.clock.now();
        let path = dir.join("perf.json");
        put(&path, json.as_bytes());
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(now - Duration::from_secs(ago))
            .unwrap();
    }

    pub fn thumb(&self, name: &str, bytes: &[u8], mtime: u64) {
        put_at(
            &self.home(name).join(".cache/podstage/thumb.png"),
            bytes,
            mtime,
        );
    }
}

pub fn session<'a>(snap: &'a Snapshot, name: &str) -> &'a SessionSnapshot {
    snap.sessions
        .iter()
        .find(|s| s.sandbox.as_str() == name)
        .unwrap_or_else(|| panic!("no session {name}: {snap:?}"))
}

/// A `playing.json` of the session's stamp, the runner at container pid 7
/// with start time 500.
pub fn playing_json() -> String {
    format!(
        r#"{{"id":"0123456789abcdef","name":"Demo Racer","since":"x","pid":7,"pid_start":500,"started":{STARTED}}}"#
    )
}
