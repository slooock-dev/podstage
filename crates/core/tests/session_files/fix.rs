//! The world of the session files tests: the argument builder's scene
//! (sandbox `stream-a` on port base 52000 with its HOME and share dirs, a
//! desktop Steam), the running program as a file below the root, and the
//! games a test names.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use podstage_core::config::{self, Config, GameKind, PrefixMode, RawGame, SavePair};
use podstage_core::games::model::{self, Game, Reason, Roots};
use podstage_core::run::Ctx;
use podstage_core::saves::plan;
use podstage_core::session::Kind;
use podstage_core::session::files::{self, App, SessionGames};
use podstage_proto::GameId;

use super::scene::{Scene, dir, put, scene};
use crate::game_support::{native, proton, raw};

pub use podstage_testkit::sid;

/// The start's one stamp.
pub const STARTED: u64 = 981_173_106;

pub fn gid(id: &str) -> GameId {
    GameId::parse(id).unwrap()
}

pub struct Fix {
    pub s: Scene,
}

/// The scene with the running program at `program/podstage`.
pub fn fix() -> Fix {
    let mut s = scene("amd");
    let exe = s.root().join("program/podstage");
    podstage_testkit::script(&exe, b"\x7fELF first build");
    s.w.ctx.paths.exe = Some(exe);
    // A host without a keyboard layout of its own.
    s.w.fake.on("localectl", [] as [&str; 0]).not_found();
    Fix { s }
}

impl Fix {
    pub fn ctx(&self) -> &Ctx {
        &self.s.w.ctx
    }

    pub fn root(&self) -> PathBuf {
        self.s.root().to_path_buf()
    }

    pub fn cfg(&self) -> Config {
        self.s.w.cfg()
    }

    pub fn data(&self) -> PathBuf {
        self.ctx().paths.data_dir.clone()
    }

    pub fn home(&self) -> PathBuf {
        self.s.w.homes().join("stream-a")
    }

    /// `HOME/.local/share/podstage`.
    pub fn own(&self) -> PathBuf {
        self.home().join(".local/share/podstage")
    }

    pub fn exe(&self) -> PathBuf {
        self.ctx().paths.exe.clone().unwrap()
    }

    /// The staged binary on the host: the runner's path below the HOME.
    pub fn staged(&self) -> PathBuf {
        self.home().join(podstage_core::runner::STAGED)
    }

    pub fn share(&self) -> PathBuf {
        self.ctx().paths.share_dir(&sid("stream-a"))
    }

    /// Stores the config with `games` and `edit` applied, through the
    /// store and its rules.
    pub fn set(&self, games: Vec<RawGame>, edit: impl FnOnce(&mut Config)) {
        config::update(self.ctx(), |cfg| {
            cfg.games = games;
            edit(cfg);
            Ok(())
        })
        .unwrap();
    }

    /// The games of a start of stream-a: every shown game kept except
    /// those of `left`, the save plan of the kept ones, the sandbox's
    /// autostart when it is kept.
    pub fn games(&self, left: &[(&str, Reason)]) -> SessionGames {
        let ctx = self.ctx();
        let cfg = self.cfg();
        let shown = model::shown(&cfg, &Roots::resolve(&ctx.paths), &sid("stream-a")).unwrap();
        let kept: Vec<Game> = shown
            .into_iter()
            .filter(|g| !left.iter().any(|(id, _)| g.id.as_str() == *id))
            .collect();
        let refs: Vec<&Game> = kept.iter().collect();
        let save_plan = plan::for_session(ctx, &cfg, &sid("stream-a"), &refs, &|g| {
            podstage_core::podman::argv::reach(
                ctx,
                &cfg,
                &sid("stream-a"),
                g,
                &podstage_core::games::places::KeptLibraries::for_call(),
            )
        })
        .unwrap();
        let autostart = cfg.sandboxes[0]
            .autostart_game
            .clone()
            .filter(|id| kept.iter().any(|g| &g.id == id));
        SessionGames {
            kept,
            left_out: left.iter().map(|(id, r)| (gid(id), r.clone())).collect(),
            save_plan,
            autostart,
            app: App::of(Kind::Play, cfg.sandboxes[0].surface),
        }
    }

    /// `files::write` for stream-a at [`STARTED`].
    pub fn write(&self, games: &SessionGames) -> Vec<String> {
        self.write_at(games, STARTED)
    }

    pub fn write_at(&self, games: &SessionGames, started: u64) -> Vec<String> {
        files::write(self.ctx(), &self.cfg(), &sid("stream-a"), games, started).unwrap()
    }

    /// A game folder below the root, made.
    pub fn folder(&self, rel: &str) -> PathBuf {
        dir(&self.root().join(rel))
    }

    /// Three games of every prefix family: Example Game on a shared
    /// prefix with a save pair, Demo Racer native with a save pair,
    /// Sample Quest (umu) on a desktop prefix folder. Their folders exist.
    pub fn three(&self) -> Vec<RawGame> {
        let example = self.folder("games/Example Game");
        let racer = self.folder("games/Demo Racer");
        let quest = self.folder("games/Sample Quest");
        let prefix = self.folder("prefixes/quest");
        let user = self.ctx().paths.home.clone().unwrap();
        put(
            user.join(".local/share/Steam/compatibilitytools.d/GE-Proton9-20/proton"),
            b"",
        );
        vec![
            RawGame {
                saves: vec![SavePair {
                    host: "~/Documents/Example Game".to_owned(),
                    sandbox: "${PREFIX}/drive_c/users/steamuser/Documents/Example Game".to_owned(),
                }],
                ..proton(
                    "example-game",
                    "Example Game",
                    &text(&example.join("game.exe")),
                    PrefixMode::Shared,
                )
            },
            RawGame {
                saves: vec![SavePair {
                    host: "~/.local/share/demo-racer".to_owned(),
                    sandbox: String::new(),
                }],
                ..native("demo-racer", "Demo Racer", &text(&racer.join("racer.sh")))
            },
            RawGame {
                compat_tool: "GE-Proton9-20".to_owned(),
                prefix_path: text(&prefix),
                ..raw(
                    "sample-quest",
                    "Sample Quest",
                    GameKind::Umu,
                    &text(&quest.join("quest.exe")),
                    PrefixMode::Desktop,
                )
            },
        ]
    }
}

pub fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

pub fn ino(path: &Path) -> u64 {
    fs::symlink_metadata(path).unwrap().ino()
}

pub fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

pub fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// The names in `dir`, sorted.
pub fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

pub fn json(path: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}
