//! `cargo xtask features`: ties the tests to the feature inventory.
//!
//! `contracts/features.toml` lists every id (`[[feature]]`: `id`, `status`,
//! `task`, `reason`, ...). The tests name the ids they cover with
//! `covers!("ID", ...)`, read from the source with the shared scanner (a
//! path-qualified call counts). Rules, one failure line each:
//!
//! - an id in a `covers!` that is not in the file fails;
//! - an id whose entry is `dropped` fails: a test never names one;
//! - `done` without a `covers!` hit fails;
//! - `planned` fails only with `--final` (for a finished
//!   inventory); the
//!   gate step runs without it, so planned ids pass until then;
//! - `surfaces` is a list (empty only for a dropped entry) of core, cli, service, web, tray, image;
//! - `task` is required for `planned` and `done` and absent for `dropped`;
//!   `reason` is required for `dropped` (never `0.11`) and absent
//!   otherwise; an id is listed once and its status is one of the three.
//!
//! A failure reads `file:line: message`; the entry's line is the line of
//! its `id =`. The count ends the output and the exit code is nonzero. The
//! scan covers every `.rs` file below `crates/` and `xtask/`. It reads
//! source text, not the build: a `covers!` in a module compiled out by
//! `cfg` or in an `#[ignore]`d test still counts as a hit.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::rustlex::{lex, macro_string_args};

const FEATURES: &str = "contracts/features.toml";
const SCANNED: &[&str] = &["crates", "xtask"];
/// The values of `surfaces`.
const SURFACES: &[&str] = &["core", "cli", "service", "web", "tray", "image"];

/// One id named by a `covers!` call.
pub struct Hit {
    pub file: String,
    pub line: usize,
    pub id: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    pub file: String,
    pub line: usize,
    pub message: String,
}

/// `cargo xtask features [--root PATH] [--final]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let mut root = PathBuf::from(".");
    let mut planned_fails = false;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--root" => root = PathBuf::from(it.next().ok_or("--root needs a path")?),
            "--final" => planned_fails = true,
            other => return Err(format!("unknown option {other}")),
        }
    }
    let features = fs::read_to_string(root.join(FEATURES))
        .map_err(|e| format!("cannot read {FEATURES}: {e}"))?;
    let hits = scan(&root)?;
    let failures = check(&features, &hits, planned_fails);
    for f in &failures {
        eprintln!("{}:{}: {}", f.file, f.line, f.message);
    }
    match failures.len() {
        0 => Ok(()),
        n => Err(format!("features: {n} failure(s)")),
    }
}

/// The gate step.
pub fn run_gate() -> Result<(), String> {
    run(&[])
}

/// Every `covers!` id below `crates/` and `xtask/`.
fn scan(root: &Path) -> Result<Vec<Hit>, String> {
    let mut hits = Vec::new();
    for dir in SCANNED {
        let mut files = Vec::new();
        rs_files(&root.join(dir), &mut files);
        files.sort();
        for path in files {
            let text = fs::read_to_string(&path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            let rel = path.strip_prefix(root).unwrap_or(&path);
            for (id, line) in macro_string_args(&lex(&text), "covers") {
                hits.push(Hit {
                    file: rel.display().to_string(),
                    line,
                    id,
                });
            }
        }
    }
    Ok(hits)
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if path.is_dir() {
            if name != "target" && !name.to_string_lossy().starts_with('.') {
                rs_files(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Status {
    Planned,
    Done,
    Dropped,
}

/// Applies the rules to the text of `features.toml` and the `covers!` hits.
pub fn check(features: &str, hits: &[Hit], planned_fails: bool) -> Vec<Failure> {
    let mut out = Vec::new();
    let fail = |out: &mut Vec<Failure>, file: &str, line: usize, message: String| {
        out.push(Failure {
            file: file.to_owned(),
            line,
            message,
        });
    };
    let table: toml::Table = match features.parse() {
        Ok(t) => t,
        Err(e) => {
            fail(
                &mut out,
                FEATURES,
                1,
                format!("cannot parse: {e}").replace('\n', " "),
            );
            return out;
        }
    };
    let lines = id_lines(features);
    let entries = table
        .get("feature")
        .and_then(toml::Value::as_array)
        .map_or(&[][..], Vec::as_slice);

    let mut status_of: BTreeMap<&str, Status> = BTreeMap::new();
    let mut line_of: BTreeMap<&str, usize> = BTreeMap::new();
    for entry in entries {
        let Some(id) = entry.get("id").and_then(toml::Value::as_str) else {
            fail(
                &mut out,
                FEATURES,
                1,
                "a [[feature]] without an id".to_owned(),
            );
            continue;
        };
        let line = lines.get(id).copied().unwrap_or(1);
        let mut bad = |message: String| fail(&mut out, FEATURES, line, format!("{id}: {message}"));
        if line_of.insert(id, line).is_some() {
            bad("listed twice".to_owned());
            continue;
        }
        let has = |key: &str| entry.get(key).is_some();
        let dropped = entry.get("status").and_then(toml::Value::as_str) == Some("dropped");
        match entry.get("surfaces").and_then(toml::Value::as_array) {
            Some(list) if !list.is_empty() || dropped => {
                for s in list {
                    if !s.as_str().is_some_and(|s| SURFACES.contains(&s)) {
                        bad(format!("surface {s} is not one of {}", SURFACES.join(", ")));
                    }
                }
            }
            _ => bad("surfaces is missing or empty".to_owned()),
        }
        let status = match entry.get("status").and_then(toml::Value::as_str) {
            Some("planned") => Status::Planned,
            Some("done") => Status::Done,
            Some("dropped") => Status::Dropped,
            other => {
                bad(format!("status {other:?} is not planned, done or dropped"));
                continue;
            }
        };
        status_of.insert(id, status);
        if status == Status::Dropped {
            if has("task") {
                bad("a dropped entry has no task".to_owned());
            }
            match entry.get("reason").map(toml::Value::as_str) {
                None => bad("a dropped entry needs a reason".to_owned()),
                // A version as the reason parks an id until a release that
                // may ship without it.
                Some(Some("0.11")) => bad("the reason 0.11 names no decision".to_owned()),
                Some(_) => {}
            }
        } else {
            if !has("task") {
                bad("a planned or done entry needs a task".to_owned());
            }
            if has("reason") {
                bad("only a dropped entry has a reason".to_owned());
            }
        }
    }

    let mut covered: BTreeSet<&str> = BTreeSet::new();
    for hit in hits {
        match status_of.get(hit.id.as_str()) {
            None => fail(
                &mut out,
                &hit.file,
                hit.line,
                format!("{} is not in {FEATURES}", hit.id),
            ),
            Some(Status::Dropped) => fail(
                &mut out,
                &hit.file,
                hit.line,
                format!("{} is dropped; a test never names a dropped id", hit.id),
            ),
            Some(_) => {
                covered.insert(hit.id.as_str());
            }
        }
    }
    for (id, status) in &status_of {
        let line = line_of.get(id).copied().unwrap_or(1);
        let message = match status {
            Status::Done if !covered.contains(id) => "done without a covers! hit",
            Status::Planned if planned_fails => "still planned",
            _ => continue,
        };
        fail(&mut out, FEATURES, line, format!("{id}: {message}"));
    }
    out.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    out
}

/// The line of each `id = "..."` of the file.
fn id_lines(text: &str) -> BTreeMap<&str, usize> {
    text.lines()
        .enumerate()
        .filter_map(|(n, l)| {
            let id = l
                .trim()
                .strip_prefix("id")?
                .trim_start()
                .strip_prefix('=')?;
            Some((id.trim().trim_matches('"'), n + 1))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
[[feature]]
id = "F-AAA-01"
title = "covered"
area = "AAA"
surfaces = ["core"]
status = "done"
task = "C1"

[[feature]]
id = "F-AAA-02"
title = "done without a test"
area = "AAA"
surfaces = ["core"]
status = "done"
task = "C1"

[[feature]]
id = "F-AAA-03"
title = "still planned"
area = "AAA"
surfaces = ["core"]
status = "planned"
task = "C2"

[[feature]]
id = "F-AAA-04"
title = "gone"
area = "AAA"
surfaces = ["core"]
status = "dropped"
reason = "gone"
"#;

    fn hit(id: &str, line: usize) -> Hit {
        Hit {
            file: "crates/x/tests/t.rs".into(),
            line,
            id: id.into(),
        }
    }

    fn messages(features: &str, hits: &[Hit], planned_fails: bool) -> Vec<String> {
        check(features, hits, planned_fails)
            .into_iter()
            .map(|f| format!("{}:{}: {}", f.file, f.line, f.message))
            .collect()
    }

    fn only(got: &[String], needle: &str) -> bool {
        got.iter().filter(|m| m.contains(needle)).count() == 1
    }

    #[test]
    fn test_features_check_rules() {
        let ok = [hit("F-AAA-01", 3), hit("F-AAA-02", 9)];
        assert_eq!(messages(FILE, &ok, false), Vec::<String>::new());

        // A done id without a covers! hit fails, at its entry.
        let got = messages(FILE, &[hit("F-AAA-01", 3)], false);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(
            got[0].starts_with("contracts/features.toml:11: F-AAA-02"),
            "{got:?}"
        );
        assert!(got[0].contains("done without"), "{got:?}");

        // An id that is not in the file fails, at the macro call.
        let got = messages(
            FILE,
            &[hit("F-AAA-01", 3), hit("F-AAA-02", 9), hit("F-ZZZ-99", 21)],
            false,
        );
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].starts_with("crates/x/tests/t.rs:21: "), "{got:?}");
        assert!(
            got[0].contains("F-ZZZ-99") && got[0].contains("not in"),
            "{got:?}"
        );

        // A test never names a dropped id.
        let got = messages(
            FILE,
            &[hit("F-AAA-01", 3), hit("F-AAA-02", 9), hit("F-AAA-04", 30)],
            false,
        );
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(
            got[0].starts_with("crates/x/tests/t.rs:30: ") && got[0].contains("dropped"),
            "{got:?}"
        );

        // A planned id fails only after the switch, with or without a hit.
        let got = messages(FILE, &ok, true);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(
            got[0].starts_with("contracts/features.toml:19: F-AAA-03")
                && got[0].contains("planned"),
            "{got:?}"
        );
        let mut with_hit = ok.into_iter().collect::<Vec<_>>();
        with_hit.push(hit("F-AAA-03", 40));
        assert!(messages(FILE, &with_hit, false).is_empty());
        assert_eq!(messages(FILE, &with_hit, true).len(), 1);
    }

    #[test]
    fn test_feature_surfaces_are_from_the_list() {
        let entry = |surfaces: &str| {
            format!(
                "[[feature]]\nid = \"F-BBB-01\"\ntitle = \"t\"\narea = \"BBB\"\n{surfaces}\nstatus = \"planned\"\ntask = \"C1\"\n"
            )
        };
        let ok = entry("surfaces = [\"core\", \"cli\", \"service\", \"web\", \"tray\", \"image\"]");
        assert!(messages(&ok, &[], false).is_empty());
        let gone = "[[feature]]\nid = \"F-BBB-01\"\ntitle = \"t\"\narea = \"BBB\"\nsurfaces = []\nstatus = \"dropped\"\nreason = \"gone\"\n";
        assert!(messages(gone, &[], false).is_empty());
        for (surfaces, needle) in [
            ("surfaces = [\"app\"]", "surface"),
            ("surfaces = [\"web\", \"desktop\"]", "surface"),
            ("surfaces = []", "surfaces"),
            ("", "surfaces"),
        ] {
            let got = messages(&entry(surfaces), &[], false);
            assert!(only(&got, needle), "{surfaces:?}: {got:?}");
        }
    }

    #[test]
    fn test_features_check_entry_shape() {
        let entry = |extra: &str| {
            format!(
                "[[feature]]\nid = \"F-BBB-01\"\ntitle = \"t\"\narea = \"BBB\"\nsurfaces = [\"core\"]\n{extra}\n"
            )
        };
        let bad = |extra: &str, needle: &str| {
            let got = messages(&entry(extra), &[], false);
            assert!(only(&got, needle), "{extra:?}: {got:?}");
        };
        bad("status = \"planned\"", "task");
        bad("status = \"done\"", "task");
        bad(
            "status = \"dropped\"\nreason = \"gone\"\ntask = \"C1\"",
            "no task",
        );
        bad("status = \"dropped\"", "reason");
        bad(
            "status = \"dropped\"\nreason = \"0.11\"",
            "names no decision",
        );
        bad(
            "status = \"planned\"\ntask = \"C1\"\nreason = \"gone\"",
            "reason",
        );
        bad("status = \"wip\"\ntask = \"C1\"", "status");
        let twice = format!(
            "{}{}",
            entry("status = \"planned\"\ntask = \"C1\""),
            entry("status = \"planned\"\ntask = \"C1\"")
        );
        assert!(only(&messages(&twice, &[], false), "twice"));
        assert!(only(&messages("[[feature]\n", &[], false), "features.toml"));
    }
}
