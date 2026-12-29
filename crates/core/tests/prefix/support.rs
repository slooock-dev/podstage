//! A world of two sandboxes, `stream-a` and `stream-b`, each HOME with its
//! Steam folder, podman's table empty, no process on the host, and the
//! games a test names. Every path lies below the world's root.

#![allow(dead_code)] // each part uses some of it

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use podstage_core::config::{self, PrefixMode};
use podstage_core::error::Result;
use podstage_core::games::model::{self, Game, Roots};
use podstage_core::ops::games;
use podstage_core::run::{Caller, Ctx, Progress};
use podstage_proto::api::{self, PrefixChange, PrefixReport};
use podstage_proto::{GameId, Sid};
use podstage_testkit::World;

pub const EXAMPLE: &str = r#"
[[game]]
id = "example-game"
name = "Example Game"
kind = "proton"
target = "/srv/games/example/Example.exe"
compat_tool = "GE-Proton9-20"
prefix_mode = "parallel"
"#;

pub const QUEST: &str = r#"
[[game]]
id = "sample-quest"
name = "Sample Quest"
kind = "proton"
target = "/srv/games/quest/Quest.exe"
compat_tool = "proton_experimental"
prefix_mode = "parallel"
"#;

pub struct Fix {
    pub w: World,
}

/// The world with `games` (TOML of `[[game]]` tables).
pub fn fix(games: &str) -> Fix {
    let w = World::new();
    w.run().podman();
    let f = Fix { w };
    f.write_config(games);
    for sid in ["stream-a", "stream-b"] {
        fs::create_dir_all(f.home(sid).join(".local/share/Steam/steamapps/compatdata")).unwrap();
    }
    f
}

pub struct Quiet;

impl Progress for Quiet {
    fn step(&self, _line: &str) {}
}

pub fn sid(name: &str) -> Sid {
    Sid::parse(name).unwrap()
}

pub fn gid(id: &str) -> GameId {
    GameId::parse(id).unwrap()
}

/// A Wine prefix in `dir`: `pfx/system.reg` holding `marker`.
pub fn make_prefix(dir: &Path, marker: &str) {
    fs::create_dir_all(dir.join("pfx/drive_c")).unwrap();
    fs::write(dir.join("pfx/system.reg"), marker).unwrap();
    fs::write(dir.join("version"), "1700000000 proton-9.0-1\n").unwrap();
}

/// Every file of the prefix in `dir` an hour older: another prefix is the
/// newest one.
pub fn age(dir: &Path) {
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    for sub in [dir.to_path_buf(), dir.join("pfx")] {
        for e in fs::read_dir(&sub).unwrap().flatten() {
            if e.file_type().unwrap().is_file() {
                fs::File::options()
                    .write(true)
                    .open(e.path())
                    .unwrap()
                    .set_modified(old)
                    .unwrap();
            }
        }
    }
}

pub fn marker(dir: &Path) -> Option<String> {
    fs::read_to_string(dir.join("pfx/system.reg")).ok()
}

pub fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

pub fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

pub fn private(dir: &Path) {
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
}

impl Fix {
    pub fn write_config(&self, games: &str) {
        self.w.config(&format!(
            "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\n\
             [[sandbox]]\nname = \"stream-b\"\nport_base = 48289\n{games}"
        ));
    }

    pub fn ctx(&self) -> Ctx {
        self.w.ctx()
    }

    pub fn root(&self) -> PathBuf {
        self.w.root().to_path_buf()
    }

    pub fn data(&self) -> PathBuf {
        self.w.paths().data_dir
    }

    pub fn home(&self, sid: &str) -> PathBuf {
        self.data().join("homes").join(sid)
    }

    pub fn game(&self, id: &str) -> Game {
        let ctx = self.ctx();
        let cfg = config::load(&ctx).unwrap();
        model::all(&cfg, &Roots::resolve(&ctx.paths))
            .unwrap()
            .into_iter()
            .find(|g| g.id.as_str() == id)
            .unwrap()
    }

    pub fn mode(&self, id: &str) -> PrefixMode {
        let ctx = self.ctx();
        config::load(&ctx)
            .unwrap()
            .games
            .into_iter()
            .find(|g| g.id.as_str() == id)
            .unwrap()
            .prefix_mode
    }

    /// P(n) of a proton game: `compatdata/<appid>` below the HOME.
    pub fn p(&self, sid: &str, id: &str) -> PathBuf {
        self.home(sid)
            .join(".local/share/Steam/steamapps/compatdata")
            .join(self.game(id).appid().to_string())
    }

    pub fn game_dir(&self, id: &str) -> PathBuf {
        self.data().join("games").join(id)
    }

    /// S: the shared prefix.
    pub fn s(&self, id: &str) -> PathBuf {
        self.game_dir(id).join("prefix")
    }

    pub fn switch_json(&self, id: &str) -> serde_json::Value {
        let text = fs::read_to_string(self.game_dir(id).join("switch.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    pub fn backups(&self, id: &str) -> Vec<serde_json::Value> {
        match fs::read_to_string(self.game_dir(id).join("backups.json")) {
            Ok(text) => serde_json::from_str(&text).unwrap(),
            Err(_) => Vec::new(),
        }
    }

    pub fn journals(&self, id: &str) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.game_dir(id).join("journals"))
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// Writes `value` as `switch.json` of the game.
    pub fn plant(&self, id: &str, value: &serde_json::Value) {
        put(
            &self.game_dir(id).join("switch.json"),
            &format!("{}\n", serde_json::to_string_pretty(value).unwrap()),
        );
    }

    /// A session container of `sid`, running.
    pub fn session_runs(&self, sid: &str) {
        let pm = self.w.run().podman();
        pm.image("sha256:1111111111111111111111111111111111111111111111111111111111111111")
            .name("localhost/podstage-session:latest")
            .add();
        pm.container(&format!("podstage-session-{sid}"))
            .id("aaaaaaaaaaaa")
            .image("sha256:1111111111111111111111111111111111111111111111111111111111111111")
            .state("running")
            .session(sid)
            .add();
    }

    /// The container of 0.10, running.
    pub fn old_session_runs(&self) {
        let pm = self.w.run().podman();
        pm.image("sha256:2222222222222222222222222222222222222222222222222222222222222222")
            .name("localhost/podstage-runtime:latest")
            .add();
        pm.container("podstage-runtime")
            .id("bbbbbbbbbbbb")
            .image("sha256:2222222222222222222222222222222222222222222222222222222222222222")
            .state("running")
            .add();
    }
}

/// The switch of `game` to one prefix for every sandbox as every surface
/// runs it (`ops::games::set_prefix`, with the appid carry); run again,
/// it finishes a switch that stopped half way.
pub fn to_shared_of(f: &Fix, game: &str) -> Result<PrefixReport> {
    let change = PrefixChange {
        mode: api::PrefixMode::Shared,
        from_sandbox: None,
        keep_sync: None,
    };
    games::set_prefix(&f.ctx(), Caller::Local, &gid(game), change, &Quiet)
}

/// The switch of `game` to a prefix per sandbox, as [`to_shared_of`].
pub fn to_parallel_of(f: &Fix, game: &str, keep_sync: bool) -> Result<PrefixReport> {
    let change = PrefixChange {
        mode: api::PrefixMode::Parallel,
        from_sandbox: None,
        keep_sync: Some(keep_sync),
    };
    games::set_prefix(&f.ctx(), Caller::Local, &gid(game), change, &Quiet)
}

/// The detach of `game` from the desktop's prefix, as [`to_shared_of`].
pub fn detach_of(f: &Fix, game: &str) -> Result<PrefixReport> {
    games::detach(&f.ctx(), Caller::Local, &gid(game), &Quiet)
}

/// The prefix lock of `prefix` held as a running game holds it: by another
/// thread, until dropped. Taken on the test's own thread, a product path
/// that waits for the global lock afterwards breaks the lock order there.
pub struct GameHolds {
    done: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

pub fn game_holds(ctx: &Ctx, prefix: &Path) -> GameHolds {
    let (ctx, prefix) = (ctx.clone(), prefix.to_path_buf());
    let (taken_tx, taken) = std::sync::mpsc::channel();
    let (done, done_rx) = std::sync::mpsc::channel::<()>();
    let thread = std::thread::spawn(move || {
        let held = podstage_core::prefix::lock::take(&ctx, &prefix).unwrap();
        taken_tx.send(()).unwrap();
        let _ = done_rx.recv();
        drop(held);
    });
    taken.recv().unwrap();
    GameHolds {
        done: Some(done),
        thread: Some(thread),
    }
}

impl Drop for GameHolds {
    fn drop(&mut self) {
        drop(self.done.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
