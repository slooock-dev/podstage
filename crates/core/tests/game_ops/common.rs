//! Requests and reads the game operation tests share.

#![allow(dead_code)] // each test module uses a part of it

use std::fs;
use std::path::Path;

use podstage_core::config::{self, Config, RawGame};
use podstage_core::error::Error;
use podstage_core::run::Caller;
use podstage_proto::api::{GameMembership, GameNew, GamePatch};
use podstage_proto::{Code, DeviceId};
use serde_json::{Value, json};

pub use crate::pfx::*;

/// `~/Games` as the one game folder (`app.game_dirs`), appended to the
/// games of [`fix`]: a device names host paths inside it only.
pub const GAME_DIRS: &str = "\n[app]\ngame_dirs = [\"~/Games\"]\n";

/// A device's refusal of a folder a session would mount: `LocalOnly`.
pub fn local_only(e: &Error) {
    assert_eq!(e.code, Code::LocalOnly, "{e:?}");
}

/// A take-over: proton in the desktop's prefix on one of Steam's own
/// Proton builds.
pub const TAKEOVER: &str = r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "proton"
target = "/srv/games/racer/Racer.exe"
compat_tool = "proton_experimental"
prefix_mode = "desktop"
prefix_path = "/srv/steam/steamapps/compatdata/4000"
desktop_appid = 4000
"#;

pub fn local() -> Caller {
    Caller::Local
}

pub fn device() -> Caller {
    Caller::Device(DeviceId::parse("0a1b2c3d").unwrap())
}

pub fn new(v: Value) -> GameNew {
    serde_json::from_value(v).unwrap()
}

pub fn patch(v: Value) -> GamePatch {
    serde_json::from_value(v).unwrap()
}

pub fn member(v: Value) -> GameMembership {
    serde_json::from_value(v).unwrap()
}

/// A new proton game named `name`.
pub fn proton(name: &str) -> GameNew {
    new(json!({"name": name, "target": "/srv/games/demo/Demo.exe", "compat_tool": "GE-Proton9-20"}))
}

pub fn cfg(f: &Fix) -> Config {
    config::load(&f.ctx()).unwrap()
}

pub fn raw(f: &Fix, id: &str) -> RawGame {
    cfg(f)
        .games
        .into_iter()
        .find(|g| g.id.as_str() == id)
        .unwrap()
}

pub fn config_text(f: &Fix) -> String {
    fs::read_to_string(f.w.paths().config_file()).unwrap()
}

/// The `fields` of an `Invalid` error, as JSON.
pub fn fields(e: &Error) -> Value {
    assert_eq!(e.code, Code::Invalid, "{e:?}");
    e.extra.get("fields").cloned().unwrap_or(Value::Null)
}

/// Every file below `dir`, relative, sorted; empty for a missing `dir`.
pub fn files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().unwrap().is_dir() {
                stack.push(p);
            } else {
                out.push(p.strip_prefix(dir).unwrap().display().to_string());
            }
        }
    }
    out.sort();
    out
}
