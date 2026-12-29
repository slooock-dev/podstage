//! Helpers of the MO2 tests: an instance on disk and its reading.

#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use podstage_core::fsx::Place;
use podstage_core::games::mo2::{self, Mo2Info};

/// The judge that lets every path through.
pub const ALL: &dyn Fn(&Path, Place) -> bool = &|_, _| true;

/// An instance at `dir`: `ModOrganizer.exe` and `ini` beside it.
pub fn instance(dir: &Path, ini: impl AsRef<[u8]>) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let exe = dir.join("ModOrganizer.exe");
    fs::write(&exe, "MZ").unwrap();
    fs::write(dir.join(mo2::INI), ini).unwrap();
    exe
}

/// A profile `name` below `root` with `LocalSettings` set as `local` and
/// the files `files` (empty).
pub fn profile(root: &Path, name: &str, local: bool, files: &[&str]) -> PathBuf {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("settings.ini"),
        format!("[General]\r\nLocalSettings={local}\r\n"),
    )
    .unwrap();
    for f in files {
        fs::write(dir.join(f), "[Display]\n").unwrap();
    }
    dir
}

pub fn read(exe: &Path) -> Mo2Info {
    mo2::read(exe, ALL).unwrap().unwrap()
}
