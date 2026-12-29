//! Fixtures of the podman tests: a scene (temp root, scripted runner,
//! context), podman's listings as JSON, the names this layer uses.

// Each test binary uses a part of this module.
#![allow(dead_code)]

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use podstage_core::error::Error;
use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_proto::Code;
use serde_json::{Value, json};

use crate::support::{FakeRunner, ctx};

/// The one listing of `calls::ps_sessions` and `calls::running`.
pub const PS: &[&str] = &[
    "podman",
    "ps",
    "-a",
    "--filter",
    "name=^podstage-session-",
    "--filter",
    "name=^podstage-runtime$",
    "--format",
    "json",
];

pub const IMAGE: &str = "localhost/podstage-session:latest";
pub const IMAGE_DEV: &str = "localhost/podstage-session-dev:latest";

pub struct Scene {
    pub dir: tempfile::TempDir,
    pub fake: Arc<FakeRunner>,
    pub ctx: Ctx,
}

/// A scene of the default instance.
pub fn scene() -> Scene {
    scene_of("")
}

pub fn scene_of(instance: &str) -> Scene {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeRunner::new();
    let mut paths = Paths::under(dir.path());
    paths.instance = instance.to_owned();
    let ctx = ctx(paths, &fake);
    Scene { dir, fake, ctx }
}

impl Scene {
    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    pub fn data(&self) -> PathBuf {
        self.root().join("data")
    }
}

pub fn code(e: Error) -> Code {
    e.code
}

/// One row of `podman ps -a --format json` for a session container of
/// `instance`, with fields this layer does not read beside the ones it
/// does.
pub fn session_row(id: &str, name: &str, state: &str, sid: &str, instance: &str) -> Value {
    ps_row(
        id,
        name,
        state,
        json!({ "io.podstage.session": sid, "io.podstage.instance": instance }),
    )
}

pub fn ps_row(id: &str, name: &str, state: &str, labels: Value) -> Value {
    json!({
        "AutoRemove": true,
        "Command": ["podstage-entrypoint"],
        "Created": 981173106,
        "Id": id,
        "Image": IMAGE,
        "Labels": labels,
        "Names": [name],
        "Pid": 4242,
        "Ports": null,
        "State": state,
        "Status": "Up 5 minutes",
    })
}

pub fn ps_json(rows: &[Value]) -> String {
    serde_json::to_string_pretty(&Value::Array(rows.to_vec())).unwrap()
}

pub fn ino(path: &Path) -> u64 {
    fs::metadata(path).unwrap().ino()
}
