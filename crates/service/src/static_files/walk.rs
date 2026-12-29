//! Which files of the web folder the service embeds and serves: regular
//! files with an extension a static route serves, at most two folders
//! deep, every path segment a name a route capture matches. A symlink is
//! skipped, file and folder alike: followed, a link planted in the folder
//! would put whatever it points at into the binary and onto the network.
//!
//! The build script includes this file to embed the list, so it uses the
//! standard library only.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Extensions the static routes serve.
pub const EXTENSIONS: &[&str] = &["html", "css", "mjs", "png", "svg", "ico", "json"];

/// Folders below the root a static route reaches:
/// `/static/{dir}/{sub}/{name}`.
const DEPTH: usize = 2;

/// Longest path segment a route captures.
const SEGMENT_MAX: usize = 64;

/// The files to serve below `root`: their names relative to it (`/` as
/// separator) and their paths, sorted by name.
pub fn files(root: &Path) -> io::Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    walk(root, "", 0, &mut out)?;
    out.sort();
    Ok(out)
}

fn walk(
    dir: &Path,
    prefix: &str,
    depth: usize,
    out: &mut Vec<(String, PathBuf)>,
) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !capturable(&name) || name.starts_with('.') {
            continue;
        }
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        // `file_type` of a directory entry does not follow a symlink.
        let kind = entry.file_type()?;
        if kind.is_dir() {
            if depth < DEPTH {
                walk(&entry.path(), &rel, depth + 1, out)?;
            }
        } else if kind.is_file() && served(&name) {
            out.push((rel, entry.path()));
        }
    }
    Ok(())
}

/// A value a route capture matches: `[A-Za-z0-9._-]{1,64}`, never `.` or
/// `..`. Such a value is no path: it holds no separator and names no
/// parent.
pub fn capturable(s: &str) -> bool {
    (1..=SEGMENT_MAX).contains(&s.len())
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

fn served(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(stem, ext)| !stem.is_empty() && EXTENSIONS.contains(&ext))
}
