//! A folder as data: paths, link targets, sizes, modes and content hashes
//! in a stable order, for whole-tree assertions.

use std::fmt;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::{fail, must};

/// What one entry is. Links are never followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Dir,
    File {
        size: u64,
        hash: u64,
    },
    Link {
        target: PathBuf,
    },
    /// A socket, fifo or device.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Relative to the listed root, `/`-separated.
    pub path: String,
    /// Permission bits (`0o7777`); 0 for a link, whose own mode means
    /// nothing.
    pub mode: u32,
    pub node: Node,
}

/// The entries below a root, sorted by path. Times and owners are left out:
/// they differ between runs. `missing` is a root that does not exist, which
/// differs from an empty folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    pub missing: bool,
    pub entries: Vec<Entry>,
}

impl Tree {
    /// Lists `root` recursively. Fails the test on an unreadable entry.
    pub fn of(root: &Path) -> Tree {
        if fs::symlink_metadata(root).is_err() {
            return Tree {
                missing: true,
                entries: Vec::new(),
            };
        }
        let mut entries = Vec::new();
        walk(root, "", &mut entries);
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Tree {
            missing: false,
            entries,
        }
    }

    /// One line per entry, the form [`Tree::assert_same`] diffs.
    pub fn lines(&self) -> Vec<String> {
        if self.missing {
            return vec!["(missing)".to_owned()];
        }
        self.entries.iter().map(Entry::line).collect()
    }

    pub fn paths(&self) -> Vec<&str> {
        self.entries.iter().map(|e| e.path.as_str()).collect()
    }

    pub fn get(&self, path: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.path == path)
    }

    /// Fails the test with the lines only one side has, `-` for `self`
    /// (the expected tree) and `+` for `other`, when the trees differ.
    pub fn assert_same(&self, other: &Tree) {
        if self == other {
            return;
        }
        let (a, b) = (self.lines(), other.lines());
        let mut out = String::new();
        for line in a.iter().filter(|l| !b.contains(l)) {
            out.push_str(&format!("\n- {line}"));
        }
        for line in b.iter().filter(|l| !a.contains(l)) {
            out.push_str(&format!("\n+ {line}"));
        }
        fail(format!("trees differ:{out}"));
    }
}

impl Entry {
    fn line(&self) -> String {
        match &self.node {
            Node::Dir => format!("{}/  dir {:04o}", self.path, self.mode),
            Node::File { size, hash } => format!(
                "{}  file {:04o} {size} bytes {hash:016x}",
                self.path, self.mode
            ),
            Node::Link { target } => format!("{}  link -> {}", self.path, target.display()),
            Node::Other => format!("{}  other {:04o}", self.path, self.mode),
        }
    }
}

impl fmt::Display for Tree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.lines().join("\n"))
    }
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<Entry>) {
    let listing = must(fs::read_dir(dir), format!("list {}", dir.display()));
    for item in listing {
        let item = must(item, format!("list {}", dir.display()));
        let name = item.file_name().to_string_lossy().into_owned();
        let path = format!("{prefix}{name}");
        let full = item.path();
        let meta = must(
            fs::symlink_metadata(&full),
            format!("stat {}", full.display()),
        );
        let kind = meta.file_type();
        let mode = meta.mode() & 0o7777;
        let node = if kind.is_symlink() {
            let target = must(fs::read_link(&full), format!("readlink {}", full.display()));
            out.push(Entry {
                path,
                mode: 0,
                node: Node::Link { target },
            });
            continue;
        } else if kind.is_dir() {
            out.push(Entry {
                path: path.clone(),
                mode,
                node: Node::Dir,
            });
            walk(&full, &format!("{path}/"), out);
            continue;
        } else if kind.is_file() {
            let bytes = must(fs::read(&full), format!("read {}", full.display()));
            Node::File {
                size: bytes.len() as u64,
                hash: fnv1a(&bytes),
            }
        } else {
            Node::Other
        };
        out.push(Entry { path, mode, node });
    }
}

/// FNV-1a, 64 bit: fixed by definition, so a recorded tree stays comparable
/// across toolchains (the standard hasher promises no stable output).
pub(crate) fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}
