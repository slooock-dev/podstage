//! A host with the sandbox `stream-a` signed in to Steam, and a Steam
//! whose acts are timed from the moment the streamer says that it runs.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use podstage_core::error::Result;
use podstage_core::ops::steam::run::{self, Worked};
use podstage_core::ops::{play, steam};
use podstage_core::run::{Caller, Cmd, Ctx};
use podstage_core::session::Kind;
use podstage_core::steam::orders::{self, Order};
use podstage_core::sys::Clock;
use podstage_proto::api::{State, SteamAction, SteamOrderRequest, SteamWork};
use podstage_testkit::fake_run::ran;
use podstage_testkit::session_scene::{self as scene, Lines, Scene};
use podstage_testkit::{logs, sid};

use crate::steam_fixture::{ID_A, login_file, loginusers, user};
use podstage_testkit::steam_cache::{App, Cache, Depot, Package};

pub const RACER: u32 = 1001;
pub const TILES: u32 = 1002;
const STEAMAPPS: &str = ".local/share/Steam/steamapps";

type Act = Box<dyn FnMut() + Send>;

/// The clock that plays Steam: after every sleep, what is due.
struct Script {
    inner: Arc<dyn Clock>,
    share: PathBuf,
    runs: Arc<AtomicU32>,
    now: Mutex<Played>,
}

#[derive(Default)]
struct Played {
    /// The run that is up and since when.
    up: Option<(u32, Instant)>,
    acts: Vec<(u32, Duration, Act)>,
}

impl Script {
    fn tick(&self) {
        let n = self.runs.load(Ordering::SeqCst);
        let text = fs::read_to_string(self.share.join("stream.json")).unwrap_or_default();
        let starting = text.contains("\"starting\"");
        let now = self.inner.monotonic();
        let mut due = Vec::new();
        {
            let mut played = self.now.lock().unwrap();
            if starting && played.up.is_none_or(|(run, _)| run != n) {
                played.up = Some((n, now));
            }
            let Some((run, since)) = played.up.filter(|(run, _)| starting && *run == n) else {
                return;
            };
            let up = now - since;
            let acts = std::mem::take(&mut played.acts);
            for act in acts {
                match act.0 == run && up >= act.1 {
                    true => due.push(act.2),
                    false => played.acts.push(act),
                }
            }
        }
        for act in &mut due {
            act();
        }
    }
}

impl Clock for Script {
    fn now(&self) -> SystemTime {
        self.inner.now()
    }

    fn monotonic(&self) -> Instant {
        self.inner.monotonic()
    }

    fn sleep(&self, d: Duration) {
        self.inner.sleep(d);
        self.tick();
    }
}

pub struct Yard {
    pub s: Scene,
    script: Arc<Script>,
    /// Steam's own games folder in this test.
    pub steamapps: PathBuf,
}

/// A host without a desktop Steam: the games go into the shared folder.
pub fn shared(base: u16) -> Yard {
    let y = yard(base);
    let steamapps = y.s.ctx.paths.data_dir.join("steam-library/steamapps");
    Yard { steamapps, ..y }
}

/// A host with a desktop Steam that is closed: the games go into the HOME.
pub fn at_home(base: u16) -> Yard {
    let y = yard(base);
    let desktop = y.s.ctx.paths.home.clone().unwrap().join(STEAMAPPS);
    fs::create_dir_all(desktop.join("common")).unwrap();
    y
}

fn yard(base: u16) -> Yard {
    let mut s = scene::scene(base);
    s.runs();
    // The fake streamer is this process, and podman names it as the init.
    let me = std::process::id();
    s.init_pid.store(me, Ordering::SeqCst);
    s.procs.add_complete(me, "fake-streamer");
    s.config("steam = true", "steam = true");
    let home = s.home("stream-a");
    sign_in(&home);
    Cache::new()
        .package(Package::new(5, &[RACER, TILES]))
        .app(App::game(RACER, "Demo Racer", "Demo Racer").depot(Depot::new(6).size(50_000)))
        .app(App::game(TILES, "Tiles & Co", "Tiles").os("windows,linux"))
        .write(&home);
    let share = s.ctx.paths.share_dir(&sid("stream-a"));
    let idle = share.join("stream.json");
    s.w.run()
        .on("podman", ["exec"])
        .answer_with(move |cmd: &Cmd| {
            assert!(scene::args_of(cmd).contains(&"steam://exit".to_owned()));
            say(&idle, "idle");
            ran(0, "")
        });
    let script = Arc::new(Script {
        inner: s.ctx.clock.clone(),
        share,
        runs: s.runs.clone(),
        now: Mutex::default(),
    });
    s.ctx.clock = script.clone();
    Yard {
        steamapps: home.join(STEAMAPPS),
        script,
        s,
    }
}

pub fn sign_in(home: &Path) {
    let file = login_file(home);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, loginusers(&[user(ID_A, "player-a", true)])).unwrap();
}

/// The streamer's word on its stream.
pub fn say(file: &Path, phase: &str) {
    let text = format!("{{\"state\":\"{phase}\",\"device\":null,\"app_id\":null,\"since\":1}}");
    fs::write(file, text).unwrap();
}

/// Steam's manifest of an app in `steamapps`.
pub fn manifest(steamapps: &Path, appid: u32, dir: &str, flags: u32, more: &str) {
    fs::create_dir_all(steamapps).unwrap();
    let text = format!(
        "\"AppState\"\n{{\n\t\"appid\"\t\t\"{appid}\"\n\t\"name\"\t\t\"{dir}\"\n\
         \t\"StateFlags\"\t\t\"{flags}\"\n\t\"installdir\"\t\t\"{dir}\"\n{more}}}\n"
    );
    fs::write(steamapps.join(format!("appmanifest_{appid}.acf")), text).unwrap();
}

pub fn read_manifest(steamapps: &Path, appid: u32) -> Option<String> {
    fs::read_to_string(steamapps.join(format!("appmanifest_{appid}.acf"))).ok()
}

/// An installed app, as Steam leaves it.
pub fn install(steamapps: &Path, appid: u32, dir: &str) {
    let folder = steamapps.join("common").join(dir);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("game.bin"), vec![1; 8192]).unwrap();
    manifest(steamapps, appid, dir, 4, "\t\"SizeOnDisk\"\t\t\"8192\"\n");
}

pub fn ask(action: SteamAction, appid: u32) -> SteamOrderRequest {
    SteamOrderRequest {
        action,
        appid: Some(appid),
        sandbox: None,
        prefix: false,
    }
}

impl Yard {
    pub fn ctx(&self) -> &Ctx {
        &self.s.ctx
    }

    pub fn home(&self) -> PathBuf {
        self.s.home("stream-a")
    }

    pub fn order(&self, action: SteamAction, appid: u32) -> SteamWork {
        let ask = SteamOrderRequest {
            sandbox: Some(sid("stream-a")),
            ..ask(action, appid)
        };
        steam::order(self.ctx(), &ask).unwrap()
    }

    /// Steam does `act` once the `run`-th run is up for `after` seconds.
    pub fn steam(&self, run: u32, after: u64, act: impl FnMut() + Send + 'static) {
        let act = (run, Duration::from_secs(after), Box::new(act) as Act);
        self.script.now.lock().unwrap().acts.push(act);
    }

    /// Steam has the game whole after `after` seconds of the `run`-th run.
    pub fn loads(&self, run: u32, after: u64, appid: u32, dir: &'static str) {
        let to = self.steamapps.clone();
        self.steam(run, after, move || {
            let asked = read_manifest(&to, appid).expect("Steam was asked for the game");
            assert!(!asked.contains("\"StateFlags\"\t\t\"4\""), "{asked}");
            install(&to, appid, dir);
        });
    }

    pub fn work(&self) -> Result<Worked> {
        logs::take_thread();
        let came = run::work(self.ctx(), &self.s.host, &Lines::default());
        for (level, line) in logs::take_thread() {
            if level <= log::Level::Warn {
                println!("{level}: {line}");
            }
        }
        came
    }

    pub fn orders(&self) -> Vec<Order> {
        orders::load(self.ctx()).unwrap()
    }

    /// The runs of the work so far.
    pub fn runs(&self) -> u32 {
        self.s.runs.load(Ordering::SeqCst)
    }

    /// Nothing of a run is left.
    pub fn assert_ended(&self) {
        assert!(self.s.record("stream-a").is_none(), "the run's state stays");
        let (sessions, _) = podstage_core::session::lifecycle::listing(self.ctx());
        assert_eq!(sessions, []);
    }

    pub fn state(&self) -> State {
        play::state(self.ctx(), Caller::Local, Vec::new()).unwrap()
    }

    /// The state of a run is there: its kind and container.
    pub fn is_run(&self) -> bool {
        self.s
            .record("stream-a")
            .is_some_and(|r| r.kind == Kind::Orders && r.container.is_some())
    }
}
