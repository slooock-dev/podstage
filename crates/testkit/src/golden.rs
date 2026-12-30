//! The recordings of the 0.10 reference under `tests/golden`, and the
//! replay of a recorded tree: [`plant`] builds a case's `input/tree` as
//! its `tree.json` lists it, [`walk`] reads a tree back for the listing a
//! test compares with `expected/tree.json`. Both go through the spelling
//! of the replay, `/fix` in the recording and a temp root here.

use std::fs::{self, File, Metadata, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use serde_json::Value;

use crate::{fail, must};

/// `tests/golden` at the workspace root.
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden")
}

/// `tests/golden/<rel>`.
pub fn path(rel: impl AsRef<Path>) -> PathBuf {
    root().join(rel)
}

/// The folders of `tests/golden/<area>`, sorted: one case each.
pub fn cases(area: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = must(fs::read_dir(path(area)), area)
        .map(|e| must(e, area).path())
        .filter(|p| p.is_dir())
        .collect();
    out.sort();
    out
}

/// The JSON file at `path`.
pub fn json(path: impl AsRef<Path>) -> Value {
    let path = path.as_ref();
    let bytes = fs::read(path).unwrap_or_else(|e| fail(format!("{}: {e}", path.display())));
    serde_json::from_slice(&bytes).unwrap_or_else(|e| fail(format!("{}: {e}", path.display())))
}

/// `bytes` with every `from` replaced by `to`.
pub fn replace(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

/// How a replay spells a recorded tree here.
pub trait Spelling {
    /// Where the recorded path `fix` (`/fix/...`) lies here.
    fn path(&self, fix: &str) -> PathBuf;
    /// A recorded file's contents as planted.
    fn content(&self, bytes: Vec<u8>) -> Vec<u8>;
    /// A recorded link target as planted.
    fn target(&self, fix: &str) -> PathBuf;
    /// Whether every file entry carries `mtime_ns`: a replay that compares
    /// times fails at the plant on one without.
    fn timed(&self) -> bool {
        false
    }
}

/// Builds the tree of a case's `input` folder as its `tree.json` lists
/// it: folders and files with their mode, files with their mtime when the
/// entry has one (required for a [`Spelling::timed`] replay), then the
/// links, each below its folder.
pub fn plant(input: &Path, spell: &impl Spelling) {
    let tree = json(input.join("tree.json"));
    let Some(entries) = tree.as_array() else {
        fail(format!("{}: tree.json is no list", input.display()));
    };
    let mut links = Vec::new();
    for entry in entries {
        let fix = text(entry, "path");
        let path = spell.path(fix);
        match text(entry, "type") {
            "dir" => {
                must(fs::create_dir_all(&path), fix);
                set_mode(&path, entry);
            }
            "file" => {
                let Some(rel) = fix.strip_prefix("/fix/") else {
                    fail(format!("{fix}: not below /fix"));
                };
                let bytes = must(fs::read(input.join("tree").join(rel)), fix);
                crate::put(&path, spell.content(bytes));
                set_mode(&path, entry);
                // The splice recordings carry no times.
                let ns = entry["mtime_ns"].as_u64();
                if ns.is_none() && spell.timed() {
                    fail(format!("tree entry without mtime_ns: {entry}"));
                }
                if let Some(ns) = ns {
                    let file = must(File::options().write(true).open(&path), fix);
                    must(
                        file.set_modified(UNIX_EPOCH + Duration::from_nanos(ns)),
                        fix,
                    );
                }
            }
            "link" => links.push((path, spell.target(text(entry, "target")))),
            other => fail(format!("{fix}: unknown entry type {other}")),
        }
    }
    for (path, target) in links {
        if let Some(parent) = path.parent() {
            must(fs::create_dir_all(parent), "the folder of a link");
        }
        must(symlink(&target, &path), "a recorded link");
    }
}

/// One entry [`walk`] meets.
pub enum Found {
    /// A folder and its mode (`0755`).
    Dir(String),
    /// A file, its mode and its metadata.
    File(String, Metadata),
    /// A symlink and its target.
    Link(PathBuf),
}

/// Calls `visit` for `path` and everything below it, a folder before its
/// entries and those sorted by name; a path that is not there is skipped.
pub fn walk(path: &Path, visit: &mut impl FnMut(&Path, Found)) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    let mode = format!("{:04o}", meta.permissions().mode() & 0o7777);
    if meta.file_type().is_symlink() {
        visit(path, Found::Link(must(fs::read_link(path), "a link")));
    } else if meta.is_dir() {
        visit(path, Found::Dir(mode));
        let mut children: Vec<PathBuf> = must(fs::read_dir(path), "a folder")
            .map(|e| must(e, "a folder entry").path())
            .collect();
        children.sort();
        for child in children {
            walk(&child, visit);
        }
    } else {
        visit(path, Found::File(mode, meta));
    }
}

fn text<'a>(entry: &'a Value, key: &str) -> &'a str {
    entry[key]
        .as_str()
        .unwrap_or_else(|| fail(format!("tree entry without {key}: {entry}")))
}

fn set_mode(path: &Path, entry: &Value) {
    let mode = text(entry, "mode");
    let Ok(mode) = u32::from_str_radix(mode, 8) else {
        fail(format!("{}: mode {mode}", path.display()));
    };
    must(
        fs::set_permissions(path, Permissions::from_mode(mode)),
        "set a recorded mode",
    );
}
