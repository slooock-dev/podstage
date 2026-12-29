//! The fixture of the game file tests: one world, two sandboxes, one game.

#![allow(dead_code)]

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;

use podstage_core::config::{self};
use podstage_core::error::Error;
use podstage_core::games::model::{Game, Roots};
use podstage_core::games::own::{self, Scope};
use podstage_core::run::Ctx;
use podstage_proto::{Code, Sid};
use podstage_testkit::{Chmod, World};
use sha2::{Digest, Sha256};

use crate::game_support::{native, sandbox, sid};

pub const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
pub const JPEG: &[u8] = b"\xff\xd8\xff";

/// One world with sandboxes `stream-a` and `stream-b`, and the game
/// `Example Game` whose folder is shared live and lists `settings.ini`
/// (`own_rel`) as an own file.
pub struct Fix {
    /// The folder a case closed, opened again by `clear` or on drop. First
    /// field, so it opens before the world's folder is removed.
    pub closed: RefCell<Option<Chmod>>,
    pub world: World,
    pub ctx: Ctx,
    pub folder: PathBuf,
    pub game: Game,
    pub scope: Scope,
    pub a: Sid,
    pub b: Sid,
}

pub fn fix() -> Fix {
    fix_with("settings.ini")
}

pub fn fix_with(own_rel: &str) -> Fix {
    let world = World::new();
    let ctx = world.ctx();
    let folder = world.root().join("home/games/example");
    fs::create_dir_all(&folder).unwrap();
    let mut raw = native(
        "example-game",
        "Example Game",
        &format!("{}/run.sh", folder.display()),
    );
    raw.mounts = vec![format!("{}:rw", folder.display())];
    raw.own_files = vec![format!("{}/{own_rel}", folder.display())];
    config::update(&ctx, |c| {
        c.sandboxes = vec![sandbox("stream-a", 52000), sandbox("stream-b", 52400)];
        c.games = vec![raw.clone()];
        Ok(())
    })
    .unwrap();
    let cfg = config::load(&ctx).unwrap();
    let game = Game::parse(&cfg.games[0], &Roots::resolve(&ctx.paths)).unwrap();
    let scope = Scope::new(&ctx, &cfg, &sid("stream-a")).unwrap();
    Fix {
        closed: RefCell::new(None),
        world,
        ctx,
        folder,
        game,
        scope,
        a: sid("stream-a"),
        b: sid("stream-b"),
    }
}

impl Fix {
    pub fn host(&self) -> PathBuf {
        self.game.own_files[0].clone()
    }

    pub fn copy(&self, sandbox: &Sid) -> PathBuf {
        own::copy_path(&self.ctx.paths, sandbox, &self.game.id, &self.host())
    }

    pub fn ensure(&self) -> Result<PathBuf, Error> {
        own::ensure_copy(&self.ctx, &self.scope, &self.game, &self.host())
    }

    pub fn read(&self) -> Result<own::OwnText, Error> {
        own::read(
            &self.ctx,
            &self.scope,
            &self.game,
            self.host().to_str().unwrap(),
        )
    }

    pub fn write(&self, text: &str, newline: Option<&str>) -> Result<(), Error> {
        own::write(
            &self.ctx,
            &self.scope,
            &self.game,
            self.host().to_str().unwrap(),
            text,
            newline,
        )
    }

    pub fn art_dir(&self) -> PathBuf {
        self.ctx.paths.art_dir()
    }

    /// A folder outside everything the program owns, with a file `secret`.
    pub fn outside(&self) -> PathBuf {
        let dir = self.world.root().join("elsewhere");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("secret"), "secret").unwrap();
        dir
    }

    /// No refusal text names a folder of this world.
    pub fn no_path(&self, e: &Error) {
        let root = self.world.root().to_str().unwrap();
        assert!(!e.detail.contains(root), "{e}");
        assert!(!e.detail.contains("elsewhere"), "{e}");
        assert!(!format!("{:?}", e.extra).contains(root), "{e:?}");
    }
}

pub fn png(extra: &[u8]) -> Vec<u8> {
    [PNG, extra].concat()
}

pub fn hash12(data: &[u8]) -> String {
    let hex: String = Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    hex[..12].to_owned()
}

pub fn field_keys(e: &Error) -> Vec<String> {
    assert_eq!(e.code, Code::Invalid, "{e}");
    e.extra
        .get("fields")
        .and_then(|f| f.as_object())
        .map(|f| f.keys().cloned().collect())
        .unwrap_or_default()
}

/// Sets `app.game_dirs` to `dirs`: a device lists and names paths inside
/// them only, the local caller below the home too.
pub fn game_dirs(f: &Fix, dirs: &[&std::path::Path]) {
    config::update(&f.ctx, |c| {
        c.app.game_dirs = dirs
            .iter()
            .map(|d| d.to_str().unwrap().to_owned())
            .collect();
        Ok(())
    })
    .unwrap();
}

/// A scope for `f`'s game after the config changed.
pub fn rescope(f: &Fix) -> Scope {
    let cfg = config::load(&f.ctx).unwrap();
    Scope::new(&f.ctx, &cfg, &f.a).unwrap()
}

/// Game 0 with `mounts` and `own_files` (absolute paths) and a scope of
/// `stream-a` made after that change.
pub fn with_game(f: &Fix, mounts: &[String], own_files: &[&str]) -> (Scope, Game) {
    config::update(&f.ctx, |c| {
        c.games[0].mounts = mounts.to_vec();
        c.games[0].own_files = own_files.iter().map(|p| (*p).to_owned()).collect();
        Ok(())
    })
    .unwrap();
    let cfg = config::load(&f.ctx).unwrap();
    let game = Game::parse(&cfg.games[0], &Roots::resolve(&f.ctx.paths)).unwrap();
    (Scope::new(&f.ctx, &cfg, &f.a).unwrap(), game)
}

/// The log lines this thread wrote since the last call.
pub fn thread_log() -> Vec<String> {
    podstage_testkit::logs::take_thread()
        .into_iter()
        .map(|(_, text)| text)
        .collect()
}
