//! `cargo xtask embedded`: an embedded folder holds tracked files only.
//!
//! `include_dir!` embeds every file of its folder into the binary, hidden
//! and untracked ones included: an editor's swap file (it holds the user,
//! the host and the full path), a backup, a `.orig`/`.rej` of a patch run, a
//! notes file. The binary ships in the AppImage, and the session image's
//! build context holds the folders too. Nothing else notices: the pre-push
//! sweep reads git content only. So every folder an `include_dir!` of a
//! Rust file embeds may hold only files `git ls-files` lists; any other
//! file fails, named. `tools/build_appimage.sh` runs this before it builds.
//!
//! The web folder is embedded by the service's build script instead: a
//! file it would serve there must be tracked too.
//!
//! Rust files come from git (tracked, plus untracked files git does not
//! ignore), so a new module is seen before `git add`. An `include_dir!`
//! whose path is not one string literal below `$CARGO_MANIFEST_DIR` fails:
//! the check cannot see what it embeds.

use super::tracked;
use crate::rustlex::{Tok, lex, macro_string_args};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// The service's own choice of the web files it embeds.
#[path = "../../../crates/service/src/static_files/walk.rs"]
#[allow(dead_code)]
mod walk;

const WEB: &str = "web";

/// The macro this check follows.
const MACRO: &str = "include_dir";

/// The prefix every embedded path starts with.
const MANIFEST_DIR: &str = "$CARGO_MANIFEST_DIR/";

/// `cargo xtask embedded [--root PATH]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let mut root = PathBuf::from(".");
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--root" => root = PathBuf::from(it.next().ok_or("--root needs a path")?),
            other => return Err(format!("unknown option {other}")),
        }
    }
    let findings = check(&root)?;
    for finding in &findings {
        eprintln!("{finding}");
    }
    match findings.len() {
        0 => Ok(()),
        n => Err(format!("embedded: {n} file(s) would ship untracked")),
    }
}

/// The gate step.
pub fn run_gate() -> Result<(), String> {
    run(&[])
}

/// One line per file in an embedded folder that git does not track, and per
/// embedded folder that is missing. Err: a path the check cannot resolve.
fn check(root: &Path) -> Result<Vec<String>, String> {
    let listed: BTreeSet<String> = tracked::files(root, false)?.into_iter().collect();
    let mut folders: BTreeSet<(String, String)> = BTreeSet::new();
    for file in tracked::files(root, true)? {
        if !file.ends_with(".rs") {
            continue;
        }
        let Ok(text) = fs::read_to_string(root.join(&file)) else {
            // Listed but gone (a deletion not yet staged).
            continue;
        };
        for folder in embedded_folders(root, &file, &text)? {
            folders.insert((folder, file.clone()));
        }
    }
    let mut findings = Vec::new();
    for (folder, by) in folders {
        let dir = root.join(&folder);
        if !dir.is_dir() {
            findings.push(format!("{folder}: embedded by {by}, missing"));
            continue;
        }
        for path in files_below(&dir, &folder)? {
            if !listed.contains(&path) {
                findings.push(format!(
                    "{path}: in {folder}, which {by} embeds, and not tracked by git"
                ));
            }
        }
    }
    // The service embeds the web folder by its build script, not by an
    // `include_dir!`: the files it keeps there ship and are served to the
    // network.
    for path in web_files(root)? {
        if !listed.contains(&path) {
            findings.push(format!(
                "{path}: the service embeds and serves it, and git does not track it"
            ));
        }
    }
    Ok(findings)
}

/// The files of `web/` the service embeds, relative to `root`.
fn web_files(root: &Path) -> Result<Vec<String>, String> {
    let dir = root.join(WEB);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let files = walk::files(&dir).map_err(|e| format!("{WEB}: {e}"))?;
    Ok(files
        .into_iter()
        .map(|(name, _)| format!("{WEB}/{name}"))
        .collect())
}

/// The folders, relative to `root`, that the `include_dir!` calls of `file`
/// embed.
fn embedded_folders(root: &Path, file: &str, text: &str) -> Result<Vec<String>, String> {
    let tokens = lex(text);
    let calls: Vec<usize> = tokens
        .windows(3)
        .filter(|w| {
            matches!(
                [&w[0].tok, &w[1].tok, &w[2].tok],
                [Tok::Ident(n), Tok::Punct('!'), Tok::Punct('(' | '[' | '{')] if n == MACRO
            )
        })
        .map(|w| w[0].line)
        .collect();
    let args = macro_string_args(&tokens, MACRO);
    if args.len() != calls.len() {
        return Err(format!(
            "{file}: an {MACRO}! without one string literal as its path (lines {calls:?}): \
             the check cannot see what it embeds"
        ));
    }
    let crate_dir = crate_dir(root, file)?;
    let mut out = Vec::new();
    for (arg, line) in args {
        let rel = arg.strip_prefix(MANIFEST_DIR).ok_or_else(|| {
            format!("{file}:{line}: {MACRO}! path {arg:?} does not start with {MANIFEST_DIR}")
        })?;
        out.push(
            normalize(&crate_dir.join(rel))
                .ok_or_else(|| format!("{file}:{line}: {MACRO}! path {arg:?} leaves the tree"))?,
        );
    }
    Ok(out)
}

/// The folder of the manifest nearest to `file`, relative to `root`.
fn crate_dir(root: &Path, file: &str) -> Result<PathBuf, String> {
    let mut dir = Path::new(file).parent();
    while let Some(d) = dir {
        if root.join(d).join("Cargo.toml").is_file() {
            return Ok(d.to_path_buf());
        }
        dir = d.parent();
    }
    Err(format!("{file}: no Cargo.toml above it"))
}

/// `path` with `.` and `..` resolved, `/`-separated; None when it leaves
/// the tree.
pub fn normalize(path: &Path) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::CurDir => {}
            Component::Normal(p) => parts.push(p.to_string_lossy().into_owned()),
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(parts.join("/"))
}

/// Every entry below `dir` that is not a folder, hidden ones included, as
/// `prefix/<relative path>`. A link counts as a file.
fn files_below(dir: &Path, prefix: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut pending = vec![(dir.to_path_buf(), prefix.to_owned())];
    while let Some((folder, rel)) = pending.pop() {
        let entries = fs::read_dir(&folder).map_err(|e| format!("{rel}: {e}"))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("{rel}: {e}"))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = format!("{rel}/{name}");
            let kind = entry.file_type().map_err(|e| format!("{path}: {e}"))?;
            if kind.is_dir() {
                pending.push((entry.path(), path));
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use super::check;

    #[test]
    fn test_untracked_web_file_that_would_be_served_fails() {
        let dir = scratch();
        let root = dir.path();
        write(root, "web/js/kept.mjs", "kept");
        git(root, &["add", "-A"]);
        // A draft that is served, and a note and a dotfile that are not.
        write(root, "web/js/draft.mjs", "draft");
        write(root, "web/notes.txt", "notes");
        write(root, "web/.draft.mjs", "swap");
        let findings = check(root).unwrap();
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(
            findings[0].starts_with("web/js/draft.mjs: "),
            "{findings:?}"
        );
    }

    fn git(root: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn write(root: &Path, rel: &str, text: &str) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// A scratch repository: a crate that embeds `assets/`, all tracked.
    fn scratch() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]);
        write(root, "crates/a/Cargo.toml", "[package]\nname = \"a\"\n");
        write(
            root,
            "crates/a/src/lib.rs",
            "// include_dir!(\"$CARGO_MANIFEST_DIR/../../comment\") is no call\n\
             static D: Dir = include_dir!(\"$CARGO_MANIFEST_DIR/../../assets\");\n",
        );
        write(root, "assets/kept.txt", "kept");
        write(root, "assets/sub/also.txt", "also");
        write(root, ".gitignore", "notes.txt\n");
        git(root, &["add", "-A"]);
        dir
    }

    #[test]
    fn test_untracked_file_in_an_embedded_folder_fails_naming_it() {
        let dir = scratch();
        let root = dir.path();
        assert_eq!(check(root).unwrap(), Vec::<String>::new());

        // A swap file (untracked) and a notes file (ignored).
        write(root, "assets/sub/.also.txt.swp", "user host path");
        write(root, "assets/notes.txt", "notes");
        let findings = check(root).unwrap();
        assert_eq!(findings.len(), 2, "{findings:?}");
        assert!(
            findings[0].starts_with("assets/notes.txt: "),
            "{findings:?}"
        );
        assert!(
            findings[1].starts_with("assets/sub/.also.txt.swp: "),
            "{findings:?}"
        );
        for finding in &findings {
            assert!(finding.contains("crates/a/src/lib.rs"), "{finding}");
            assert!(finding.contains("not tracked by git"), "{finding}");
        }

        // `git add` makes it a tracked file.
        git(root, &["add", "assets/sub/.also.txt.swp"]);
        assert_eq!(check(root).unwrap().len(), 1);
    }

    #[test]
    fn test_embedded_path_the_check_cannot_resolve_fails() {
        let dir = scratch();
        let root = dir.path();
        // A new module, not yet added, is read too.
        for (text, says) in [
            ("include_dir!(\"assets\");", "does not start with"),
            (
                "include_dir!(concat!(\"$CARGO_MANIFEST_DIR\", \"/x\"));",
                "one string literal",
            ),
            (
                "include_dir!(\"$CARGO_MANIFEST_DIR/../../../x\");",
                "leaves the tree",
            ),
        ] {
            write(root, "crates/a/src/new.rs", text);
            let err = check(root).unwrap_err();
            assert!(err.contains("crates/a/src/new.rs"), "{err}");
            assert!(err.contains(says), "{err}");
        }
        write(
            root,
            "crates/a/src/new.rs",
            "include_dir!(\"$CARGO_MANIFEST_DIR/gone\");",
        );
        assert_eq!(
            check(root).unwrap(),
            ["crates/a/gone: embedded by crates/a/src/new.rs, missing"]
        );
    }
}
