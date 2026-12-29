//! Helpers of the game tests: neutral entries, folders and error keys.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use podstage_core::config::{GameKind, PrefixMode, RawGame, SandboxConfig};
use podstage_core::error::Error;
use podstage_core::games::model::{Facts, Game, GameFacts, Roots};
use podstage_core::games::mounts::{MountRow, Origin};
use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_proto::{Code, GameId, Sid};
use serde_json::{Value, json};

pub fn golden(rel: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden")
        .join(rel);
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap()
}

pub fn id(s: &str) -> GameId {
    GameId::parse(s).unwrap()
}

pub fn sid(s: &str) -> Sid {
    Sid::parse(s).unwrap()
}

/// The fixture roots of the recordings: host home `/fix/home/player1`,
/// data dir `/fix/data`.
pub fn fix_roots() -> Roots {
    Roots {
        home: Some(PathBuf::from("/fix/home/player1")),
        host_home: Some(PathBuf::from("/fix/home/player1")),
        games_dir: PathBuf::from("/fix/data/games"),
        locks_dir: PathBuf::from("/fix/data/locks"),
    }
}

/// Roots of the hand-made cases: the HOME `/srv/home/user1` resolves to
/// `/srv/real/user1`.
pub fn roots() -> Roots {
    Roots {
        home: Some(PathBuf::from("/srv/home/user1")),
        host_home: Some(PathBuf::from("/srv/real/user1")),
        games_dir: PathBuf::from("/srv/data/games"),
        locks_dir: PathBuf::from("/srv/data/locks"),
    }
}

/// An entry with every optional key at its default.
pub fn raw(id_: &str, name: &str, kind: GameKind, target: &str, mode: PrefixMode) -> RawGame {
    RawGame {
        prefix_base: Default::default(),
        id: id(id_),
        name: name.to_owned(),
        kind,
        target: target.to_owned(),
        args: String::new(),
        workdir: String::new(),
        env: BTreeMap::new(),
        compat_tool: String::new(),
        prefix_mode: mode,
        prefix_path: String::new(),
        mounts: Vec::new(),
        art: Default::default(),
        host_lock: String::new(),
        saves: Vec::new(),
        own_files: Vec::new(),
        desktop_appid: 0,
        source: String::new(),
        source_ref: String::new(),
        proton_drift_ok: false,
        save_sync: true,
    }
}

pub fn native(id_: &str, name: &str, target: &str) -> RawGame {
    raw(id_, name, GameKind::Native, target, PrefixMode::None)
}

pub fn proton(id_: &str, name: &str, target: &str, mode: PrefixMode) -> RawGame {
    RawGame {
        compat_tool: "GE-Proton9-20".to_owned(),
        ..raw(id_, name, GameKind::Proton, target, mode)
    }
}

/// The keys of an `Invalid` refusal's `fields`.
pub fn keys(e: &Error) -> Vec<String> {
    assert_eq!(e.code, Code::Invalid, "{e}");
    e.extra
        .get("fields")
        .and_then(Value::as_object)
        .map(|f| f.keys().cloned().collect())
        .unwrap_or_default()
}

pub fn refused(g: &RawGame) -> Vec<String> {
    keys(&Game::parse(g, &roots()).unwrap_err())
}

pub fn rows_json(rows: &[MountRow]) -> Value {
    Value::Array(
        rows.iter()
            .map(|r| {
                json!({
                    "origin": r.origin.as_str(),
                    "path": r.path.to_str().unwrap(),
                    "writable": r.writable,
                })
            })
            .collect(),
    )
}

pub fn paths_json(paths: &[PathBuf]) -> Value {
    Value::Array(paths.iter().map(|p| json!(p.to_str().unwrap())).collect())
}

pub fn ctx(root: &Path) -> Ctx {
    Ctx::system(Paths::under(root))
}

pub fn sandbox(name: &str, base: u16) -> SandboxConfig {
    SandboxConfig::new(sid(name), base)
}

pub fn facts() -> Facts {
    Facts::new(
        PathBuf::from("/srv/homes/stream-a"),
        PathBuf::from("/srv/homes"),
        PathBuf::from("/srv/data/games"),
    )
}

pub fn ids(games: &[Game]) -> Vec<&str> {
    games.iter().map(|g| g.id.as_str()).collect()
}

/// `PATH[:rw]` as `extra_mounts` writes it.
pub fn extra(entry: &str) -> MountRow {
    let (path, writable) = match entry.strip_suffix(":rw") {
        Some(p) => (p, true),
        None => (entry, false),
    };
    MountRow {
        path: Path::new(path).components().collect(),
        writable,
        origin: Origin::Added,
    }
}

/// [`facts`] with the resolved spelling of example-game's desktop prefix,
/// outside every HOME.
pub fn desktop_facts() -> Facts {
    let mut f = facts();
    f.games.insert(
        id("example-game"),
        GameFacts {
            prefix: Some(PathBuf::from("/srv/real/user1/desktop/compatdata/4242")),
            ..GameFacts::default()
        },
    );
    f
}
