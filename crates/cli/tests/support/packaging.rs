//! What the packaging tests share. Each test file uses a part of it.

#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn read(path: &str) -> String {
    fs::read_to_string(root().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// An executable file ([`podstage_testkit::script`]).
pub fn script(path: &Path, body: &str) {
    podstage_testkit::script(path, body);
}

pub fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The builder's home of [`build`]: no binary holds it.
pub const BUILDER_HOME: &str = "/nonexistent/podstage-builder";

/// The build script, run with [`BUILDER_HOME`] as the builder's home (the
/// development container's own `HOME=/tmp` is a word of a debug binary).
pub fn build() -> Command {
    let mut cmd = Command::new("bash");
    cmd.arg(root().join("tools/build_appimage.sh"))
        .arg("--play")
        .arg(env!("CARGO_BIN_EXE_podstage"))
        .arg("--remote")
        .arg(env!("CARGO_BIN_EXE_podstage"))
        .env("HOME", BUILDER_HOME)
        .stdin(Stdio::null());
    cmd
}

/// A `PATH` below `dir` whose `id` answers `login`, the real tools after it.
pub fn path_as(dir: &Path, login: &str) -> String {
    let bin = dir.join(format!("id-{login}"));
    script(&bin.join("id"), &format!("#!/bin/sh\necho {login}\n"));
    format!("{}:{}", bin.display(), std::env::var("PATH").unwrap())
}

/// Generated notices of given binaries, below `dir`.
pub fn notices(dir: &Path) -> PathBuf {
    let notices = dir.join("notices");
    for part in ["podstage", "client"] {
        fs::create_dir_all(notices.join(part)).unwrap();
        for file in ["rust-crates.txt", "rust-std.html"] {
            fs::write(notices.join(part).join(file), part).unwrap();
        }
    }
    // The client's binaries link Debian's libraries statically.
    for file in ["debian-packages.txt", "build-manifest.txt"] {
        fs::write(notices.join("client").join(file), "client").unwrap();
    }
    notices
}

/// The license texts git tracks, the ones that ship.
pub fn licenses() -> Vec<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root())
        .args(["ls-files", "--", "LICENSES/*.txt"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let list = String::from_utf8(out.stdout).unwrap();
    let names = list.lines().map(|l| l.trim_start_matches("LICENSES/"));
    names.map(str::to_owned).collect()
}

/// Every file and link below `dir`, relative to it, sorted.
pub fn files(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                walk(base, &entry.path(), out);
            } else {
                let path = entry.path();
                let rel = path.strip_prefix(base).unwrap();
                out.push(rel.to_str().unwrap().to_owned());
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}
