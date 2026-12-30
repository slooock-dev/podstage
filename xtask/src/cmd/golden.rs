//! The golden files under `tests/golden`. A Rust test rebuilds a case from
//! its `input/` and compares with its `expected/`, so a case without either
//! folder or `case.toml` tests nothing and passes silently. `MANIFEST` holds
//! the sha256 of every file: a file edited, dropped or added without it
//! fails here and nowhere else.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde_json::Value;
use sha2::{Digest, Sha256};

/// Names that never appear below `tests/golden`, in any letter case. Built
/// from parts so that a search of the repository for them finds nothing here.
const BANNED: [&str; 2] = [concat!("sun", "shine"), concat!("moon", "shine")];

/// Files at the top of `tests/golden` that `MANIFEST` does not list.
const UNLISTED: [&str; 2] = ["README.md", "MANIFEST"];

/// The path by which a `data_files` case without an `input/` of its own names
/// the shared world (`tests/golden/world.json`) in its `case.toml`.
const WORLD: &str = "tests/golden/world.json";

/// The fixture root as the recordings spell it.
const FIX: &str = "/fix/";

/// A recorded file: its bytes' length and sha256 (hex).
struct Seen {
    size: u64,
    sha256: String,
}

/// Checks `tests/golden` from the repository root.
pub fn run() -> Result<(), String> {
    check(Path::new("tests/golden"))
}

/// Every `root/<area>/<case>` has `case.toml`, `input/` (or the shared world,
/// see [`WORLD`]) and `expected/`, and an area folder holds case folders only;
/// `MANIFEST` lists every file with its sha256 and nothing else; every
/// `tree.json` agrees with its `tree/` folder; no file or file name below
/// `root` names a stream implementation. Each problem names its file.
pub fn check(root: &Path) -> Result<(), String> {
    let mut files = BTreeMap::new();
    walk(root, root, &mut files)?;
    let mut problems = layout(root)?;
    problems.extend(manifest(root, &files));
    for rel in files.keys().filter(|r| r.ends_with("/tree.json")) {
        problems.extend(tree(root, rel, &files));
    }
    for rel in files.keys() {
        let body = fs::read(root.join(rel)).map_err(|e| format!("{rel}: {e}"))?;
        if names_banned(rel.as_bytes()) || names_banned(&body) {
            problems.push(format!("{rel}: names a stream implementation"));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

/// The sha256 of `data` as lower-case hex.
fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn names_banned(data: &[u8]) -> bool {
    let lower = data.to_ascii_lowercase();
    BANNED
        .iter()
        .any(|w| lower.windows(w.len()).any(|x| x == w.as_bytes()))
}

fn sorted_dir(dir: &Path) -> Result<Vec<std::path::PathBuf>, String> {
    let mut out = fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    out.sort();
    Ok(out)
}

/// Every file below `dir` by its `/`-joined path relative to `root`;
/// symlinks are not followed.
fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Seen>) -> Result<(), String> {
    for path in sorted_dir(dir)? {
        let meta = fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if meta.is_dir() {
            walk(root, &path, out)?;
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .ok()
            .and_then(|p| p.to_str())
            .ok_or_else(|| format!("{}: not a UTF-8 path below the root", path.display()))?
            .to_string();
        let body = fs::read(&path).map_err(|e| format!("{rel}: {e}"))?;
        let seen = Seen {
            size: body.len() as u64,
            sha256: sha256_hex(&body),
        };
        out.insert(rel, seen);
    }
    Ok(())
}

/// Case folders with `case.toml`, `input/` and `expected/`; nothing else
/// in an area folder. A `data_files` case may leave `input/` out for
/// [`WORLD`].
fn layout(root: &Path) -> Result<Vec<String>, String> {
    let rel = |p: &Path| p.strip_prefix(root).unwrap_or(p).display().to_string();
    let mut problems = Vec::new();
    for area in sorted_dir(root)? {
        if !area.is_dir() {
            continue;
        }
        for case in sorted_dir(&area)? {
            let name = rel(&case);
            if !case.is_dir() {
                problems.push(format!("{name}: not a case folder"));
                continue;
            }
            if !case.join("case.toml").is_file() {
                problems.push(format!("{name}: no case.toml"));
            }
            let shared = area.ends_with("data_files")
                && root.join("world.json").is_file()
                && fs::read_to_string(case.join("case.toml")).is_ok_and(|t| t.contains(WORLD));
            if !shared && !case.join("input").is_dir() {
                problems.push(format!("{name}: no input/"));
            }
            if !case.join("expected").is_dir() {
                problems.push(format!("{name}: no expected/"));
            }
        }
    }
    Ok(problems)
}

/// `MANIFEST` against the files: each line `<sha256>  <path>`.
fn manifest(root: &Path, files: &BTreeMap<String, Seen>) -> Vec<String> {
    let text = match fs::read_to_string(root.join("MANIFEST")) {
        Ok(text) => text,
        Err(e) => return vec![format!("MANIFEST: {e}")],
    };
    let mut problems = Vec::new();
    let mut listed = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        match line.split_once("  ") {
            Some((hash, path)) if hash.len() == 64 => {
                if listed.insert(path, hash).is_some() {
                    problems.push(format!("MANIFEST: {path} listed twice"));
                }
            }
            _ => problems.push(format!("MANIFEST: line {} malformed", n + 1)),
        }
    }
    for (rel, seen) in files {
        if UNLISTED.contains(&rel.as_str()) {
            continue;
        }
        match listed.get(rel.as_str()) {
            None => problems.push(format!("MANIFEST: {rel} not listed")),
            Some(hash) if *hash != seen.sha256 => problems.push(format!("MANIFEST: {rel} changed")),
            Some(_) => {}
        }
    }
    for path in listed.keys() {
        if !files.contains_key(*path) {
            problems.push(format!("MANIFEST: {path} missing"));
        }
    }
    problems
}

/// One `tree.json` against the `tree/` folder beside it: every file entry
/// has its file with that size and sha256, every file there is listed.
fn tree(root: &Path, rel: &str, files: &BTreeMap<String, Seen>) -> Vec<String> {
    let side = &rel[..rel.len() - "/tree.json".len()];
    let parsed = fs::read(root.join(rel))
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|e| e.to_string()));
    let rows = match parsed {
        Ok(Value::Array(rows)) => rows,
        Ok(_) => return vec![format!("{rel}: not a list")],
        Err(e) => return vec![format!("{rel}: {e}")],
    };
    let mut problems = Vec::new();
    let mut listed = BTreeSet::new();
    for row in &rows {
        if row.get("type").and_then(Value::as_str) != Some("file") {
            continue;
        }
        let Some(path) = row.get("path").and_then(Value::as_str) else {
            problems.push(format!("{rel}: a file entry without a path"));
            continue;
        };
        let Some(below) = path.strip_prefix(FIX) else {
            problems.push(format!("{rel}: {path} is not below {FIX}"));
            continue;
        };
        let file = format!("{side}/tree/{below}");
        listed.insert(file.clone());
        let Some(seen) = files.get(&file) else {
            problems.push(format!("{rel}: {path} has no file {file}"));
            continue;
        };
        if row.get("size").and_then(Value::as_u64) != Some(seen.size) {
            problems.push(format!("{rel}: {path} size disagrees with {file}"));
        }
        if row.get("sha256").and_then(Value::as_str) != Some(seen.sha256.as_str()) {
            problems.push(format!("{rel}: {path} sha256 disagrees with {file}"));
        }
    }
    let prefix = format!("{side}/tree/");
    for file in files.keys().filter(|f| f.starts_with(&prefix)) {
        if !listed.contains(file) {
            problems.push(format!("{file}: not in {rel}"));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);
    const BLOB: [u8; 4] = [0, 159, 146, 150];

    /// `MANIFEST` for the files below `root`, as the README's command writes it.
    fn seal(root: &Path) {
        let _ = fs::remove_file(root.join("MANIFEST"));
        let mut files = BTreeMap::new();
        walk(root, root, &mut files).unwrap();
        let text: String = files
            .iter()
            .filter(|(rel, _)| !UNLISTED.contains(&rel.as_str()))
            .map(|(rel, seen)| format!("{}  {rel}\n", seen.sha256))
            .collect();
        fs::write(root.join("MANIFEST"), text).unwrap();
    }

    fn tree_json(size: usize, sha256: &str) -> String {
        format!(
            "[\n  {{\n    \"mode\": \"0644\",\n    \"path\": \"/fix/data/x.bin\",\n    \
             \"sha256\": \"{sha256}\",\n    \"size\": {size},\n    \"type\": \"file\"\n  }}\n]\n"
        )
    }

    /// A fresh folder holding one valid, sealed recording.
    fn valid() -> PathBuf {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!("golden-check-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let case = root.join("slugs/table");
        fs::create_dir_all(case.join("input")).unwrap();
        fs::create_dir_all(case.join("expected/tree/data")).unwrap();
        fs::write(root.join("README.md"), "layout\n").unwrap();
        fs::write(case.join("case.toml"), "area = \"slugs\"\n").unwrap();
        fs::write(case.join("input/args.json"), "[]\n").unwrap();
        fs::write(case.join("expected/result.json"), "{}\n").unwrap();
        fs::write(
            case.join("expected/tree.json"),
            tree_json(BLOB.len(), &sha256_hex(&BLOB)),
        )
        .unwrap();
        fs::write(case.join("expected/tree/data/x.bin"), BLOB).unwrap();
        seal(&root);
        root
    }

    /// `check` fails on `root` and names `needle`.
    fn fails(root: &Path, needle: &str) {
        let err = check(root).expect_err("check passed");
        assert!(err.contains(needle), "{err} lacks {needle}");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn test_golden_check_rules() {
        let root = valid();
        assert_eq!(check(&root), Ok(()));
        fs::write(root.join("README.md"), "edited\n").unwrap();
        assert_eq!(check(&root), Ok(()), "README.md is not sealed");
        fs::remove_dir_all(&root).unwrap();

        // Layout, each sealed so that only the layout rule fires.
        let root = valid();
        fs::remove_file(root.join("slugs/table/case.toml")).unwrap();
        seal(&root);
        fails(&root, "slugs/table: no case.toml");

        let root = valid();
        fs::remove_dir_all(root.join("slugs/table/expected")).unwrap();
        seal(&root);
        fails(&root, "slugs/table: no expected/");

        let root = valid();
        fs::remove_dir_all(root.join("slugs/table/input")).unwrap();
        seal(&root);
        fails(&root, "slugs/table: no input/");

        let root = valid();
        fs::write(root.join("slugs/stray.json"), "{}\n").unwrap();
        seal(&root);
        fails(&root, "slugs/stray.json: not a case folder");

        // A data_files case may name the shared world instead of an input/.
        let root = valid();
        let case = root.join("data_files/sample");
        fs::create_dir_all(case.join("expected")).unwrap();
        fs::write(case.join("expected/played.json"), "{}\n").unwrap();
        fs::write(root.join("world.json"), "{}\n").unwrap();
        fs::write(case.join("case.toml"), format!("inputs = \"{WORLD}\"\n")).unwrap();
        seal(&root);
        assert_eq!(check(&root), Ok(()));
        fs::remove_file(root.join("world.json")).unwrap();
        seal(&root);
        fails(&root, "data_files/sample: no input/");

        let root = valid();
        let case = root.join("data_files/sample");
        fs::create_dir_all(case.join("expected")).unwrap();
        fs::write(case.join("expected/played.json"), "{}\n").unwrap();
        fs::write(root.join("world.json"), "{}\n").unwrap();
        fs::write(case.join("case.toml"), "area = \"data_files\"\n").unwrap();
        seal(&root);
        fails(&root, "data_files/sample: no input/");

        // Stream implementation names, in content and in a file name.
        let root = valid();
        let body = format!("[\"{}\"]\n", concat!("Moon", "Shine"));
        fs::write(root.join("slugs/table/input/args.json"), body).unwrap();
        seal(&root);
        fails(&root, "slugs/table/input/args.json: names a stream");

        let root = valid();
        let name = format!("slugs/table/expected/{}.conf", BANNED[0]);
        fs::write(root.join(&name), "x\n").unwrap();
        seal(&root);
        fails(&root, &format!("{name}: names a stream"));

        // MANIFEST: an edited byte, a deleted, an added file, a removed case.
        let root = valid();
        fs::write(root.join("slugs/table/input/args.json"), "[1]\n").unwrap();
        fails(&root, "MANIFEST: slugs/table/input/args.json changed");

        let root = valid();
        fs::remove_file(root.join("slugs/table/expected/result.json")).unwrap();
        fails(&root, "MANIFEST: slugs/table/expected/result.json missing");

        let root = valid();
        fs::write(root.join("slugs/table/expected/extra.json"), "{}\n").unwrap();
        fails(
            &root,
            "MANIFEST: slugs/table/expected/extra.json not listed",
        );

        let root = valid();
        fs::remove_dir_all(root.join("slugs/table")).unwrap();
        fails(&root, "MANIFEST: slugs/table/case.toml missing");

        let root = valid();
        fs::remove_file(root.join("MANIFEST")).unwrap();
        fails(&root, "MANIFEST: ");

        // tree.json against tree/, each sealed so that only this rule fires.
        let root = valid();
        let json = tree_json(BLOB.len() - 1, &sha256_hex(&BLOB));
        fs::write(root.join("slugs/table/expected/tree.json"), json).unwrap();
        seal(&root);
        fails(&root, "/fix/data/x.bin size disagrees");

        let root = valid();
        fs::write(root.join("slugs/table/expected/tree/data/x.bin"), [1u8; 4]).unwrap();
        seal(&root);
        fails(&root, "/fix/data/x.bin sha256 disagrees");

        let root = valid();
        fs::remove_file(root.join("slugs/table/expected/tree/data/x.bin")).unwrap();
        seal(&root);
        fails(&root, "/fix/data/x.bin has no file");

        let root = valid();
        fs::write(root.join("slugs/table/expected/tree/data/y.bin"), "y").unwrap();
        seal(&root);
        fails(
            &root,
            "slugs/table/expected/tree/data/y.bin: not in slugs/table/expected/tree.json",
        );

        assert!(check(Path::new("/nonexistent/golden")).is_err());
    }
}
