//! Fixtures of the gate tests: a case of the pure rules (config, running
//! sessions, facts with nothing in the way) and a machine (temp root,
//! scripted podman, scripted `/proc`) for the reads.

#![allow(dead_code)] // each test uses a part of it

use podstage_proto::host::CONTRACT;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use podstage_core::config::{Config, SandboxConfig, Surface};
use podstage_core::error::Result;
use podstage_core::paths::Paths;
use podstage_core::podman::calls::Inspect;
use podstage_core::run::{Caller, Ctx, Outcome};
use podstage_core::session::{
    Facts, GameFolders, GameWrites, HostLock, Image, Kind, Listing, Seat, SessionInfo, StartedWith,
    admission, gates,
};
use podstage_core::steam::Fact;
use podstage_core::sys::SystemClock;
use podstage_proto::api::{Origin, StartAnswer, StartRequest};
use podstage_proto::{Blocker, Code, Sid};
use tempfile::TempDir;

use crate::fake_procs::{FakeProcs, Proc};
use crate::fixtures::{IMAGE, PS};
use crate::steam_fixture::{ID_A, ID_B, loginusers, user, write};
use crate::support::{FakeRunner, ran};

pub const ID_C: &str = "76561190000000003";

pub fn sid(name: &str) -> Sid {
    Sid::parse(name).unwrap()
}

pub fn steam_id(id: &str) -> u64 {
    id.parse().unwrap()
}

/// The three sandboxes of every case, with port blocks apart.
pub fn config() -> Config {
    let mut cfg = Config::default();
    for (name, base) in [
        ("stream-a", 48000),
        ("stream-b", 49000),
        ("stream-c", 50000),
    ] {
        cfg.sandboxes.push(SandboxConfig::new(sid(name), base));
    }
    cfg
}

pub fn sandbox<'a>(cfg: &'a mut Config, name: &str) -> &'a mut SandboxConfig {
    cfg.sandboxes
        .iter_mut()
        .find(|s| s.name.as_str() == name)
        .unwrap()
}

/// A seat whose HOME is `/srv/homes/<name>` and whose Steam logs into `id`.
pub fn seat(name: &str, id: &str) -> Seat {
    Seat {
        accounts: Some(vec![steam_id(id)]),
        writes: Some(vec![PathBuf::from(format!("/srv/homes/{name}"))]),
        games: GameWrites::Read(GameFolders::default()),
    }
}

/// Facts with nothing in the way: set up, logged in, no Steam open
/// anywhere, the image and a GPU there, podman answered, nobody holds the
/// lock, a local caller without answers.
pub fn clear() -> Facts {
    let seats = BTreeMap::from([
        (sid("stream-a"), seat("stream-a", ID_A)),
        (sid("stream-b"), seat("stream-b", ID_B)),
        (sid("stream-c"), seat("stream-c", ID_C)),
    ]);
    Facts {
        device: false,
        answers: Vec::new(),
        surface: Surface::Bigpicture,
        bootstrapped: Fact::Yes,
        logged_in: Fact::Yes,
        sandbox_steam: Fact::No,
        lease_waiting: Fact::No,
        desktop_steam: Fact::No,
        desktop_account: Fact::No,
        taken_over: false,
        host_lock: HostLock::Read(Vec::new()),
        image: Image::Present {
            launcher: true,
            contract: CONTRACT.to_string(),
        },
        gpu_known: true,
        busy: false,
        listing: Listing::Answered { foreign: false },
        seats,
    }
}

/// A live Big Picture session of `name`.
pub fn live(name: &str) -> SessionInfo {
    SessionInfo {
        sid: sid(name),
        container: Some(format!("{name}-container-id")),
        running: Inspect::Running,
        owner: Some(format!("owner-{name}")),
        started: Some(1_765_000_000),
        origin: Some(Origin::Surface),
        kind: Some(Kind::Play),
        surface: Some(Surface::Bigpicture),
        reserved: false,
        started_with: Some(StartedWith {
            library_rw: false,
            writes: Some(vec![PathBuf::from(format!("/srv/homes/{name}"))]),
            prefixes: Vec::new(),
        }),
    }
}

/// [`live`] started with the folders `facts` reads for its seat (HOME,
/// writable mounts, game mounts), as its start records them.
pub fn live_as_read(name: &str, facts: &Facts) -> SessionInfo {
    let seat = &facts.seats[&sid(name)];
    let games = match &seat.games {
        GameWrites::Read(games) => games.clone(),
        GameWrites::NotRead => GameFolders::default(),
    };
    let writes = seat.writes.clone().map(|mut w| {
        w.extend(games.mounts);
        w
    });
    SessionInfo {
        started_with: Some(StartedWith {
            library_rw: false,
            writes,
            prefixes: games.prefixes,
        }),
        ..live(name)
    }
}

/// A start of `name` that was admitted and has no container yet.
pub fn reserved(name: &str) -> SessionInfo {
    SessionInfo {
        container: None,
        running: Inspect::Absent,
        reserved: true,
        ..live(name)
    }
}

/// One start of `sid` against the rules.
#[derive(Clone)]
pub struct Case {
    pub cfg: Config,
    pub sid: Sid,
    pub running: Vec<SessionInfo>,
    pub facts: Facts,
}

impl Case {
    /// A start of `stream-a` with nothing in the way.
    pub fn new() -> Case {
        Case {
            cfg: config(),
            sid: sid("stream-a"),
            running: Vec::new(),
            facts: clear(),
        }
    }

    pub fn blockers(&self, kind: Kind) -> Vec<Blocker> {
        admission::blockers(&self.cfg, &self.sid, kind, &self.running, &self.facts)
    }

    pub fn codes(&self, kind: Kind) -> Vec<Code> {
        self.blockers(kind).iter().map(|b| b.code).collect()
    }

    /// The one blocker of `code`; fails when there is none.
    pub fn one(&self, kind: Kind, code: Code) -> Blocker {
        let all = self.blockers(kind);
        let mut of: Vec<&Blocker> = all.iter().filter(|b| b.code == code).collect();
        assert_eq!(of.len(), 1, "{code:?} once in {all:?}");
        of.remove(0).clone()
    }
}

/// Every answer a request can send.
pub fn every_answer() -> Vec<StartAnswer> {
    StartAnswer::ALL.to_vec()
}

/// A request for `name` without answers.
pub fn request(name: &str) -> StartRequest {
    StartRequest {
        sandbox: sid(name),
        resolution: None,
        surface: None,
        force: false,
        close_sandbox_steam: false,
        confirm_desktop_steam: false,
        always_close_desktop_steam: false,
        leave_out_taken_over: false,
    }
}

/// What the lifecycle task reads from the game model, for a machine whose
/// config has no game that a desktop process holds or that mounts a folder
/// writable: nothing held, no game mounts.
pub fn nothing_held(_cfg: &Config, facts: &mut Facts) -> Result<()> {
    facts.host_lock = HostLock::Read(Vec::new());
    for seat in facts.seats.values_mut() {
        seat.games = GameWrites::Read(GameFolders::default());
    }
    Ok(())
}

/// A temp root for the reads: `config/podstage.toml` with the three
/// sandboxes, their HOMEs under `data/homes`, the desktop user's HOME at
/// `home`, the GPU vendor set, and a scripted podman.
pub struct Machine {
    pub dir: TempDir,
    pub paths: Paths,
    pub fake: Arc<FakeRunner>,
}

impl Machine {
    pub fn new() -> Machine {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut paths = Paths::under(&root);
        paths.gpu_vendor_override = Some("nvidia".into());
        fs::create_dir_all(paths.home.as_ref().unwrap()).unwrap();
        let machine = Machine {
            dir,
            paths,
            fake: FakeRunner::new(),
        };
        machine.write_config("");
        for (name, id) in [("stream-a", ID_A), ("stream-b", ID_B)] {
            machine.set_up(name, id);
        }
        machine
    }

    /// The config with the three sandboxes and `extra` (TOML) before them.
    pub fn write_config(&self, extra: &str) {
        self.write_config_with(extra, &[]);
    }

    /// [`Machine::write_config`], with the keys `(sandbox, TOML lines)` in
    /// the table of that sandbox.
    pub fn write_config_with(&self, extra: &str, keys: &[(&str, &str)]) {
        let mut text = String::from("schema = 1\n");
        text.push_str(extra);
        for (name, base) in [
            ("stream-a", 48000),
            ("stream-b", 49000),
            ("stream-c", 50000),
        ] {
            text.push_str(&format!(
                "\n[[sandbox]]\nname = \"{name}\"\nport_base = {base}\n"
            ));
            for (_, lines) in keys.iter().filter(|(n, _)| *n == name) {
                text.push_str(lines);
                text.push('\n');
            }
        }
        write(&self.paths.config_file(), text.as_bytes());
    }

    pub fn config_bytes(&self) -> Vec<u8> {
        fs::read(self.paths.config_file()).unwrap()
    }

    pub fn home(&self, name: &str) -> PathBuf {
        self.paths.data_dir.join("homes").join(name)
    }

    /// Steam ran in the HOME of `name` and logged into `id`.
    pub fn set_up(&self, name: &str, id: &str) {
        let steam = self.home(name).join(".local/share/Steam");
        fs::create_dir_all(steam.join("steamapps")).unwrap();
        write(
            &steam.join("config/loginusers.vdf"),
            &loginusers(&[user(id, &format!("player-{name}"), true)]),
        );
    }

    pub fn ctx(&self, procs: Vec<Proc>) -> Ctx {
        Ctx {
            paths: self.paths.clone(),
            run: self.fake.clone(),
            procs: Arc::new(FakeProcs {
                procs,
                listing_fails: false,
            }),
            clock: Arc::new(SystemClock),
        }
    }

    /// The image questions of `gates::facts`: the image is there, with the
    /// launcher label and the contract label of this build.
    pub fn expect_image(&self) {
        self.fake
            .expect(&["podman", "image", "exists", IMAGE], ran(0, ""));
        self.fake.expect(
            &["podman", "image", "inspect", "--format", "json", IMAGE],
            ran(
                0,
                &format!(
                    r#"[{{"Config": {{"Labels": {{"io.podstage.launcher": "1", "io.podstage.host-contract": "{CONTRACT}"}}}}}}]"#
                ),
            ),
        );
    }

    /// The one listing of `gates::listing`, answered with `ps`.
    pub fn expect_listing(&self, ps: Outcome) {
        self.fake.expect(PS, ps);
    }

    /// One whole `gates::check` with nothing of this instance running and
    /// no old container.
    pub fn expect_check(&self) {
        self.expect_image();
        self.expect_listing(ran(0, "[]"));
    }

    /// `gates::check_with` of a play start with `req` by `caller` while
    /// `procs` run, nothing held and no game mounts, nothing of this
    /// instance running.
    pub fn check(&self, procs: Vec<Proc>, caller: Caller, req: &StartRequest) -> Vec<Blocker> {
        self.expect_check();
        let ctx = self.ctx(procs);
        let blockers = gates::check_with(&ctx, caller, req, nothing_held).unwrap();
        self.fake.finish();
        blockers
    }

    /// The facts of a play start of `name` by a local caller, with nothing
    /// held, no game mounts, and a listing in which nothing foreign runs.
    pub fn facts(&self, name: &str) -> Facts {
        self.expect_image();
        let ctx = self.ctx(Vec::new());
        let cfg = podstage_core::config::load(&ctx).unwrap();
        let mut facts =
            gates::facts(&ctx, &cfg, &sid(name), &request(name), Caller::Local).unwrap();
        self.fake.finish();
        nothing_held(&cfg, &mut facts).unwrap();
        facts.listing = Listing::Answered { foreign: false };
        facts
    }
}

pub fn bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_encoded_bytes()
}
