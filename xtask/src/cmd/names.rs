//! `cargo xtask names`: no stream implementation in names.
//!
//! A tracked file outside [`ALLOW`] must not contain `moonshine` or
//! `sunshine` (any case), neither in its path nor in its bytes. A name
//! that spreads into the core, the service or a contract binds them to one
//! stream implementation; nothing fails until it is replaced.
//!
//! Files come from git (tracked, plus untracked files git does not
//! ignore), so `vendor/src` and `target` are out and a new file is seen
//! before `git add`.

use std::fs;
use std::path::{Path, PathBuf};

use super::{lines, tracked};

/// The names, lower case.
const NAMES: &[&str] = &["moonshine", "sunshine"];

struct Allow {
    /// A file, a folder (trailing `/`) or one `*` within one folder level.
    path: &'static str,
    /// Why the names are right here.
    reason: &'static str,
}

const fn allow(path: &'static str, reason: &'static str) -> Allow {
    Allow { path, reason }
}

const ALLOW: &[Allow] = &[
    allow("crates/host/", "the crate that binds the stream library"),
    allow("vendor/", "pins and patches of the vendored sources"),
    allow("Cargo.lock", "names the dependency graph"),
    allow("LICENSES/", "licence texts of bundled projects"),
    allow("NOTICE", "attribution of bundled projects"),
    allow(
        "deny.toml",
        "licence and advisory entries of the stream library",
    ),
    allow("README.md", "credits the stream library it builds on"),
    allow("CHANGELOG.md", "release history"),
    allow("tools/migrate/", "reads the files of earlier versions"),
    allow("tools/golden/", "records the behaviour of earlier versions"),
    allow(
        "docs/migrating-with-an-agent.md",
        "describes what earlier versions left behind",
    ),
    allow("xtask/src/cmd/names.rs", "this list"),
    allow(
        "xtask/src/gate.rs",
        "runs the tests of each vendor patch series by its pin name",
    ),
    allow(
        "crates/core/src/setup/udev.rs",
        "owner rules match the device names the streamer creates",
    ),
    allow("crates/core/tests/doctor/input.rs", "asserts absence"),
    allow("crates/core/tests/migrate_output.rs", "asserts absence"),
    allow("crates/core/tests/setup/udev.rs", "asserts absence"),
    allow("crates/service/tests/web_pages.rs", "asserts absence"),
    allow(
        "clients/android/app/src/main/assets/play/",
        "adapted from the stream library's browser page, with its licence",
    ),
];

/// `cargo xtask names [--root PATH]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let mut root = PathBuf::from(".");
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--root" => root = PathBuf::from(it.next().ok_or("--root needs a path")?),
            other => return Err(format!("unknown option {other}")),
        }
    }
    let files = tracked::files(&root, true)?;
    let mut findings = check(&root, &files)?;
    findings.extend(stale(&root, &files, ALLOW)?);
    for finding in &findings {
        eprintln!("{finding}");
    }
    match findings.len() {
        0 => Ok(()),
        n => Err(format!("names: {n} finding(s)")),
    }
}

/// The gate step: this check and [`lines`].
pub fn run_gate() -> Result<(), String> {
    run(&[])?;
    lines::run(&[])
}

fn covers(allow: &Allow, path: &str) -> bool {
    match allow.path.split_once('*') {
        Some((head, tail)) => path
            .strip_prefix(head)
            .and_then(|rest| rest.strip_suffix(tail))
            .is_some_and(|middle| !middle.contains('/')),
        None if allow.path.ends_with('/') => path.starts_with(allow.path),
        None => path == allow.path,
    }
}

fn allowed(path: &str) -> bool {
    ALLOW.iter().any(|a| covers(a, path))
}

fn has_name(bytes: &[u8]) -> Option<&'static str> {
    let lower = bytes.to_ascii_lowercase();
    NAMES
        .iter()
        .copied()
        .find(|name| lower.windows(name.len()).any(|w| w == name.as_bytes()))
}

/// How `file` names a stream implementation: in its path or its bytes. A
/// file deleted but still in the index, and a link (its target is its own
/// entry if it is in the tree), has no bytes.
fn names_in(root: &Path, file: &str) -> Result<Option<String>, String> {
    if let Some(name) = has_name(file.as_bytes()) {
        return Ok(Some(format!("path names {name}")));
    }
    let path = root.join(file);
    if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
        return Ok(None);
    }
    let bytes = fs::read(&path).map_err(|e| format!("cannot read {file}: {e}"))?;
    Ok(has_name(&bytes).map(|name| format!("contains {name}")))
}

/// One line per file outside the list that carries a name.
fn check(root: &Path, files: &[String]) -> Result<Vec<String>, String> {
    let mut findings = Vec::new();
    for file in files {
        if allowed(file) {
            continue;
        }
        if let Some(how) = names_in(root, file)? {
            findings.push(format!("{file}: {how}"));
        }
    }
    Ok(findings)
}

/// One line per entry of `allow` that covers no file with a name: a name
/// added there later would pass unseen.
fn stale(root: &Path, files: &[String], allow: &[Allow]) -> Result<Vec<String>, String> {
    let mut findings = Vec::new();
    'entry: for entry in allow {
        for file in files.iter().filter(|f| covers(entry, f)) {
            if names_in(root, file)?.is_some() {
                continue 'entry;
            }
        }
        findings.push(format!(
            "{}: allowed ({}) and no file there names one: remove the entry",
            entry.path, entry.reason
        ));
    }
    Ok(findings)
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    fn tree(files: &[(&str, &str)]) -> (tempfile::TempDir, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let full = dir.path().join(path);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, text).unwrap();
        }
        let names = files.iter().map(|(p, _)| (*p).to_string()).collect();
        (dir, names)
    }

    #[test]
    fn test_names_flags_a_stream_name_outside_the_allow_list() {
        let (dir, files) = tree(&[
            ("crates/core/src/session/apps.rs", "// MoonShine here\n"),
            ("crates/service/src/a.rs", "let x = \"Sunshine\";\n"),
            ("crates/proto/src/moonshine.rs", "\n"),
            ("tools/golden.py", "moonshine\n"),
            ("crates/hostile/src/a.rs", "moonshine\n"),
            ("crates/core/src/ok.rs", "moon shine\n"),
        ]);
        let findings = check(dir.path(), &files).unwrap();
        assert_eq!(findings.len(), 5, "{findings:?}");
        assert!(findings[0].starts_with("crates/core/src/session/apps.rs:"));
        assert!(findings[2].contains("path names"), "{findings:?}");
    }

    #[test]
    fn test_names_refuses_an_entry_that_covers_no_name() {
        let (dir, files) = tree(&[("a/x", "moonshine\n"), ("b/x", "none\n")]);
        let list = [
            allow("a/", "used"),
            allow("b/x", "stale"),
            allow("c", "gone"),
        ];
        let findings = stale(dir.path(), &files, &list).unwrap();
        assert_eq!(findings.len(), 2, "{findings:?}");
        assert!(
            findings[0].starts_with("b/x: allowed (stale)"),
            "{findings:?}"
        );
        assert!(findings[1].starts_with("c: "), "{findings:?}");
    }

    #[test]
    fn test_names_ignores_the_allow_list() {
        let (dir, files) = tree(&[
            ("crates/host/src/main.rs", "moonshine\n"),
            ("vendor/patches/moonshine/0001-x.patch", "moonshine\n"),
            ("Cargo.lock", "moonshine\n"),
            ("LICENSES/x", "moonshine\n"),
            ("crates/core/src/setup/udev.rs", "Sunshine\n"),
            ("tools/golden/x.py", "sunshine\n"),
            ("docs/migrating-with-an-agent.md", "Sunshine\n"),
        ]);
        assert_eq!(check(dir.path(), &files).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn test_names_skips_deleted_files_and_reads_from_git() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let ok = Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q"]);
        fs::write(dir.path().join(".gitignore"), "ignored\n").unwrap();
        fs::write(dir.path().join("gone"), "moonshine\n").unwrap();
        git(&["add", "-A"]);
        fs::remove_file(dir.path().join("gone")).unwrap();
        fs::write(dir.path().join("new"), "sunshine\n").unwrap();
        fs::write(dir.path().join("ignored"), "sunshine\n").unwrap();
        let findings = check(dir.path(), &tracked::files(dir.path(), true).unwrap()).unwrap();
        assert_eq!(findings, ["new: contains sunshine"]);
    }
}
