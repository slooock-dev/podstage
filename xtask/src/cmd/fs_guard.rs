//! `cargo xtask fs-guard`: no plain path access in the core modules that
//! reach places a session or a paired device can write.
//!
//! The guarded modules are `sandbox`, `steam`, `session`, `games`, `saves`,
//! `prefix`, `runner` and `sources` below `crates/core/src`. A call there
//! that opens, reads, lists, writes, copies, renames, links, removes, makes
//! or chmods by path follows every link on the way: a link a session
//! planted in its HOME or a writable game folder makes the host read,
//! write or remove a file outside, silently. Such access goes through the
//! doors of `fsx` (see its module doc). Flagged, outside `#[cfg(test)]`
//! items:
//!
//! - `std::fs` functions of [`FS_FNS`], called or named by path
//!   (`fs::read`, `std::fs::read`) or imported bare (`use std::fs::read`,
//!   `use std::os::unix::fs::symlink`) and then named;
//! - `File::open`, `File::create`, `File::create_new`, `File::options`,
//!   `OpenOptions::..`;
//! - the path methods `.read_dir()` and `.read_link()`;
//! - the path helpers of `fsx` in [`FSX_FNS`]: own-class doors that take
//!   a whole path;
//! - `DirBuilder::..`.
//!
//! Refused as imports, since the scan knows a call only by the names
//! above: `std::fs`, `std::os::unix::fs` or `fsx` under another name
//! (`use std::fs as f`, `use std::fs::{self as f}`) or as a glob; `File`
//! or `OpenOptions` under another name; `DirBuilder` under any. A file
//! the allowlist names is exempt from these.
//!
//! `rustix::fs` is not flagged: a caller of it names its flags itself.
//! Queries (`fs::metadata`, `symlink_metadata`, `canonicalize`) are not
//! flagged either: they change nothing, and what a caller does with the
//! answer is a call of the list above.
//!
//! An exception is an `[[allow]]` entry of `crates/core/FS_GUARD.toml`:
//! `file` (below `crates/core/src`), `fn` (the innermost named function
//! around the call, empty outside one), `call` (as the failure names it)
//! and `why` (one line: why the path is this program's own data). An entry
//! that matches no call fails too, so the list stays true.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::rustlex::lex;

mod scan;
#[cfg(test)]
mod tests;

use scan::scan;

const ALLOWLIST: &str = "crates/core/FS_GUARD.toml";
const SRC: &str = "crates/core/src";
/// The guarded modules: `<name>.rs` and everything below `<name>/`.
const GUARDED: &[&str] = &[
    "sandbox", "steam", "session", "games", "saves", "prefix", "runner", "sources",
];
/// `std::fs` (and `std::os::unix::fs`) functions that touch a path.
const FS_FNS: &[&str] = &[
    "read",
    "read_to_string",
    "read_dir",
    "read_link",
    "write",
    "copy",
    "rename",
    "hard_link",
    "soft_link",
    "symlink",
    "remove_file",
    "remove_dir",
    "remove_dir_all",
    "create_dir",
    "create_dir_all",
    "set_permissions",
    "chown",
    "lchown",
];
/// `File::` constructors that open a path.
const FILE_FNS: &[&str] = &["open", "create", "create_new", "options"];
/// `fsx` helpers that take a whole path and follow its links.
const FSX_FNS: &[&str] = &[
    "write_atomic",
    "write_private",
    "write_if_changed",
    "copy_file_atomic",
    "read_json_strict",
];

/// `cargo xtask fs-guard [--root PATH]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let mut root = PathBuf::from(".");
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--root" => root = PathBuf::from(it.next().ok_or("--root needs a path")?),
            other => return Err(format!("unknown option {other}")),
        }
    }
    check(&root)
}

/// The gate step.
pub fn run_gate() -> Result<(), String> {
    run(&[])
}

/// One flagged call.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hit {
    /// Below `crates/core/src`, `/`-separated.
    file: String,
    line: usize,
    /// The innermost named function around it; empty outside one.
    func: String,
    call: String,
    /// A refused import (`call` spells it), not a call.
    import: bool,
}

/// One `[[allow]]` entry and the line of its `file =`.
struct Allow {
    file: String,
    func: String,
    call: String,
    line: usize,
}

pub fn check(root: &Path) -> Result<(), String> {
    let allows = load_allowlist(root)?;
    let src = root.join(SRC);
    let mut hits = Vec::new();
    let mut skipped: BTreeSet<PathBuf> = BTreeSet::new();
    let files = guarded_files(&src);
    for path in &files {
        let text =
            fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let rel = rel_name(path, &src);
        let (found, tests) = scan(&lex(&text), &rel);
        hits.extend(found);
        for name in tests {
            skipped.extend(test_files(path, &name));
        }
    }
    hits.retain(|h| !skipped.iter().any(|s| rel_name(s, &src) == h.file));
    let mut used = vec![false; allows.len()];
    let mut errors = Vec::new();
    for hit in &hits {
        if hit.import {
            if !allows.iter().any(|a| a.file == hit.file) {
                errors.push(format!(
                    "{SRC}/{}:{}: {}: the import hides plain path access from this check; \
                     import under the plain name, or use a door of fsx (its module doc)",
                    hit.file, hit.line, hit.call
                ));
            }
            continue;
        }
        match allows
            .iter()
            .position(|a| a.file == hit.file && a.func == hit.func && a.call == hit.call)
        {
            Some(i) => used[i] = true,
            None => errors.push(format!(
                "{SRC}/{}:{}: {} in fn {}: plain path access in a guarded module; use a door \
                 of fsx (its module doc) or add an [[allow]] entry to {ALLOWLIST}",
                hit.file,
                hit.line,
                hit.call,
                if hit.func.is_empty() { "-" } else { &hit.func }
            )),
        }
    }
    for (a, used) in allows.iter().zip(used) {
        if !used {
            errors.push(format!(
                "{ALLOWLIST}:{}: entry {} fn {} {} matches no call",
                a.line,
                a.file,
                if a.func.is_empty() { "-" } else { &a.func },
                a.call
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "fs-guard: {} problem(s):\n  {}",
            errors.len(),
            errors.join("\n  ")
        ))
    }
}

fn load_allowlist(root: &Path) -> Result<Vec<Allow>, String> {
    let text = match fs::read_to_string(root.join(ALLOWLIST)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("cannot read {ALLOWLIST}: {e}")),
    };
    let doc: toml::Table = text
        .parse()
        .map_err(|e| format!("{ALLOWLIST} does not parse: {e}"))?;
    let lines: Vec<usize> = text
        .lines()
        .enumerate()
        .filter(|(_, l)| l.trim_start().starts_with("file"))
        .map(|(i, _)| i + 1)
        .collect();
    let entries = match doc.get("allow") {
        None => return Ok(Vec::new()),
        Some(v) => v
            .as_array()
            .ok_or_else(|| format!("{ALLOWLIST}: allow is no list of tables"))?,
    };
    let mut out = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        let line = lines.get(i).copied().unwrap_or(0);
        let field = |key: &str| -> Result<String, String> {
            entry
                .get(key)
                .and_then(|v| v.as_str())
                .map(str::to_owned)
                .ok_or_else(|| format!("{ALLOWLIST}:{line}: entry {} has no {key}", i + 1))
        };
        let why = field("why")?;
        if why.trim().is_empty() {
            return Err(format!(
                "{ALLOWLIST}:{line}: entry {} has an empty why",
                i + 1
            ));
        }
        let keys: BTreeSet<&str> = entry
            .as_table()
            .map(|t| t.keys().map(String::as_str).collect())
            .unwrap_or_default();
        if let Some(extra) = keys
            .iter()
            .find(|k| !["file", "fn", "call", "why"].contains(k))
        {
            return Err(format!("{ALLOWLIST}:{line}: unknown key {extra}"));
        }
        out.push(Allow {
            file: field("file")?,
            func: field("fn")?,
            call: field("call")?,
            line,
        });
    }
    Ok(out)
}

/// `.rs` files of the guarded modules, sorted.
fn guarded_files(src: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for name in GUARDED {
        let file = src.join(format!("{name}.rs"));
        if file.is_file() {
            out.push(file);
        }
        let mut stack = vec![src.join(name)];
        while let Some(d) = stack.pop() {
            let Ok(entries) = fs::read_dir(&d) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
    }
    out.sort();
    out
}

fn rel_name(path: &Path, src: &Path) -> String {
    path.strip_prefix(src)
        .unwrap_or(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// The files an out-of-line test module `name` of `file` may live in:
/// `<dir>/<name>.rs` for a `mod.rs`, else `<dir>/<stem>/<name>.rs`, or the
/// `#[path]` given (relative to the file's folder).
fn test_files(file: &Path, name: &TestMod) -> Vec<PathBuf> {
    let dir = file.parent().unwrap_or(Path::new("."));
    match name {
        TestMod::Path(p) => vec![dir.join(p)],
        TestMod::Name(n) => {
            let stem = file.file_stem().unwrap_or_default();
            if stem == "mod" {
                vec![dir.join(format!("{n}.rs")), dir.join(n).join("mod.rs")]
            } else {
                vec![
                    dir.join(stem).join(format!("{n}.rs")),
                    dir.join(stem).join(n).join("mod.rs"),
                ]
            }
        }
    }
}

/// An out-of-line `#[cfg(test)] mod` of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TestMod {
    Name(String),
    Path(String),
}
