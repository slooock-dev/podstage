//! `cargo xtask lines`: no source or test file over [`MAX`] lines, unless
//! [`ALLOW`] names it with a reason. A file that grows past what can be
//! read at once hides what it does; nothing else fails on it.
//!
//! Files come from git (tracked, plus untracked files git does not
//! ignore). The vendored sources and the recordings of `tests/golden/` are
//! other people's or generated text. The gate runs it with the `names` step.

use std::fs;
use std::path::{Path, PathBuf};

use super::tracked;

const MAX: usize = 600;

/// Extensions of source and test files.
const SOURCE: &[&str] = &[
    "rs", "mjs", "js", "py", "sh", "kt", "kts", "java", "c", "h", "css", "html",
];

/// Folders whose files are not this project's own text.
const SKIPPED: &[&str] = &["vendor/", "tests/golden/"];

/// A file over the limit, and why it stays.
const ALLOW: &[(&str, &str)] = &[
    (
        "clients/android/app/src/main/assets/play/stream.js",
        "adapted from the stream library's browser page: close to upstream keeps updates cheap",
    ),
    (
        "tools/migrate/podstage_migrate.py",
        "one file a person downloads and runs without this repository",
    ),
];

/// `cargo xtask lines [--root PATH]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let mut root = PathBuf::from(".");
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--root" => root = PathBuf::from(it.next().ok_or("--root needs a path")?),
            other => return Err(format!("unknown option {other}")),
        }
    }
    let findings = check(&root, &tracked::files(&root, true)?, ALLOW)?;
    for finding in &findings {
        eprintln!("{finding}");
    }
    match findings.len() {
        0 => Ok(()),
        n => Err(format!("lines: {n} finding(s)")),
    }
}

/// One line per file over the limit and per entry of `allow` that lets
/// nothing through.
fn check(root: &Path, files: &[String], allow: &[(&str, &str)]) -> Result<Vec<String>, String> {
    let mut findings = Vec::new();
    let mut used = vec![false; allow.len()];
    for file in files {
        if SKIPPED.iter().any(|s| file.starts_with(s)) {
            continue;
        }
        let ext = Path::new(file).extension().and_then(|e| e.to_str());
        if !ext.is_some_and(|e| SOURCE.contains(&e)) {
            continue;
        }
        let path = root.join(file);
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let bytes = fs::read(&path).map_err(|e| format!("cannot read {file}: {e}"))?;
        let lines = bytes.split_inclusive(|b| *b == b'\n').count();
        if lines <= MAX {
            continue;
        }
        match allow.iter().position(|(p, _)| p == file) {
            Some(i) => used[i] = true,
            None => findings.push(format!("{file}: {lines} lines, over {MAX}: split it")),
        }
    }
    for ((path, reason), used) in allow.iter().zip(used) {
        if !used {
            findings.push(format!(
                "{path}: allowed ({reason}) and not over {MAX} lines: remove the entry"
            ));
        }
    }
    Ok(findings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lines_refuses_a_source_file_over_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let mut files = Vec::new();
        for (path, lines) in [
            ("src/at.rs", MAX),
            ("src/over.rs", MAX + 1),
            ("web/over.mjs", MAX + 1),
            ("src/allowed.py", MAX + 1),
            ("vendor/x/over.rs", MAX + 1),
            ("contracts/over.json", MAX + 1),
        ] {
            let full = dir.path().join(path);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, "x\n".repeat(lines)).unwrap();
            files.push(path.to_string());
        }
        let allow = [("src/allowed.py", "why"), ("src/at.rs", "stale")];
        assert_eq!(
            check(dir.path(), &files, &allow).unwrap(),
            [
                "src/over.rs: 601 lines, over 600: split it",
                "web/over.mjs: 601 lines, over 600: split it",
                "src/at.rs: allowed (stale) and not over 600 lines: remove the entry",
            ]
        );
    }
}
