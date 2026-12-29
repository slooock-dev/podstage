//! The source readers: Heroic, Lutris and the folder scan turn what a
//! program keeps on disk into rows, read only and bounded, and the Proton
//! of a start without Steam is found from folders. Everything runs on a
//! temporary world; nothing reads this machine's launchers.
//!
//! The Lutris database of every test is built here with `rusqlite` (no
//! checked-in binary): the test creates the file, closes it, and the
//! reader opens it read-only and immutable.

use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use podstage_core::config::{GameKind, PrefixMode, RawGame};
use podstage_core::games::model::{Game, Roots};
use podstage_core::run::Ctx;
use podstage_core::sources::{self, MAX_RECORDS};
use podstage_proto::Code;
use podstage_proto::api::PrefixMode as ApiMode;
use podstage_proto::api::{GameSource, SourceRef, SourceRow};
use podstage_testkit::{Chmod, World, covers};
use rusqlite::Connection;
use serde_json::json;

mod game_support;

pub(crate) fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

pub(crate) fn script(path: &Path) {
    podstage_testkit::script(path, "#!/bin/sh\nexit 0\n");
}

pub(crate) fn elf(path: &Path) {
    podstage_testkit::script(path, b"\x7fELF\x02\x01\x01 fixture");
}

pub(crate) fn key(k: &str) -> SourceRef {
    SourceRef {
        key: Some(k.to_owned()),
        folder: None,
        target: None,
    }
}

pub(crate) fn home(w: &World) -> PathBuf {
    w.paths().home.unwrap()
}

pub(crate) fn by_name<'a>(rows: &'a [SourceRow], name: &str) -> &'a SourceRow {
    rows.iter().find(|r| r.name == name).unwrap_or_else(|| {
        panic!(
            "no row {name}: {:?}",
            rows.iter().map(|r| &r.name).collect::<Vec<_>>()
        )
    })
}

/// The error of a source that cannot be read. No error text and no extra
/// of any reader holds the world's path: a device in the home network
/// reads them.
pub(crate) fn err_of(ctx: &Ctx, source: &str) -> podstage_core::error::Error {
    let e = sources::rows(ctx, source).expect_err("the source should be unreadable");
    no_host_path(ctx, &e);
    e
}

pub(crate) fn no_host_path(ctx: &Ctx, e: &podstage_core::error::Error) {
    let root = ctx.paths.config_dir.parent().unwrap().to_str().unwrap();
    assert!(!e.detail.contains(root), "a host path in {}", e.detail);
    assert!(
        !serde_json::to_string(&e.extra).unwrap().contains(root),
        "a host path in {:?}",
        e.extra
    );
}

use heroic::heroic_tree;
use lutris::{LutrisGame, lutris_db, lutris_tree};
use scan::scan_config;

#[path = "sources/heroic.rs"]
mod heroic;
#[path = "sources/lutris.rs"]
mod lutris;
#[path = "sources/rules.rs"]
mod rules;
#[path = "sources/scan.rs"]
mod scan;
#[path = "sources/unreadable.rs"]
mod unreadable;
