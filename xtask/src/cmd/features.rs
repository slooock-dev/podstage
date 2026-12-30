//! `cargo xtask features`: ties the tests to the feature inventory.
//!
//! `contracts/features.toml` lists every id (`[[feature]]`: `id`, `title`,
//! `area`, `surfaces`). The tests name the ids they cover with
//! `covers!("ID", ...)`, read from the source with the shared scanner (a
//! path-qualified call counts). Rules, one failure line each:
//!
//! - an id in a `covers!` that is not in the file fails;
//! - an id without a `covers!` hit fails;
//! - `surfaces` is a non-empty list of core, cli, service, web, tray, image;
//! - an entry holds no key besides `id`, `title`, `area` and `surfaces`;
//! - an id is listed once.
//!
//! A failure reads `file:line: message`; the entry's line is the line of
//! its `id =`. The count ends the output and the exit code is nonzero. The
//! scan covers every `.rs` file below `crates/` and `xtask/`. It reads
//! source text, not the build: a `covers!` in a module compiled out by
//! `cfg` or in an `#[ignore]`d test still counts as a hit.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use super::walk::{self, Skip};
use crate::rustlex::{lex, macro_string_args};

const FEATURES: &str = "contracts/features.toml";
const SCANNED: &[&str] = &["crates", "xtask"];
/// The values of `surfaces`.
const SURFACES: &[&str] = &["core", "cli", "service", "web", "tray", "image"];
/// Build output and hidden folders hold no test of the tree.
const SKIP: Skip = Skip {
    names: &["target"],
    hidden: true,
    ..Skip::NOTHING
};
/// The keys of an entry.
const KEYS: &[&str] = &["id", "title", "area", "surfaces"];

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

/// `cargo xtask features [--root PATH]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let root = super::root_arg(args)?;
    let features = fs::read_to_string(root.join(FEATURES))
        .map_err(|e| format!("cannot read {FEATURES}: {e}"))?;
    let hits = scan(&root)?;
    let failures = check(&features, &hits);
    for f in &failures {
        eprintln!("{}:{}: {}", f.file, f.line, f.message);
    }
    match failures.len() {
        0 => Ok(()),
        n => Err(format!("features: {n} failure(s)")),
    }
}

/// Every `covers!` id below `crates/` and `xtask/`.
fn scan(root: &Path) -> Result<Vec<Hit>, String> {
    let mut hits = Vec::new();
    for dir in SCANNED {
        for path in walk::files(&root.join(dir), &["rs"], SKIP)? {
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

/// Applies the rules to the text of `features.toml` and the `covers!` hits.
pub fn check(features: &str, hits: &[Hit]) -> Vec<Failure> {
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
        let extra: Vec<&str> = entry
            .as_table()
            .into_iter()
            .flat_map(|t| t.keys())
            .map(String::as_str)
            .filter(|k| !KEYS.contains(k))
            .collect();
        if !extra.is_empty() {
            bad(format!(
                "unknown keys {}; an entry holds {}",
                extra.join(", "),
                KEYS.join(", ")
            ));
        }
        match entry.get("surfaces").and_then(toml::Value::as_array) {
            Some(list) if !list.is_empty() => {
                for s in list {
                    if !s.as_str().is_some_and(|s| SURFACES.contains(&s)) {
                        bad(format!("surface {s} is not one of {}", SURFACES.join(", ")));
                    }
                }
            }
            _ => bad("surfaces is missing or empty".to_owned()),
        }
    }

    let mut covered: BTreeSet<&str> = BTreeSet::new();
    for hit in hits {
        if line_of.contains_key(hit.id.as_str()) {
            covered.insert(hit.id.as_str());
        } else {
            fail(
                &mut out,
                &hit.file,
                hit.line,
                format!("{} is not in {FEATURES}", hit.id),
            );
        }
    }
    for (id, line) in &line_of {
        if !covered.contains(id) {
            fail(
                &mut out,
                FEATURES,
                *line,
                format!("{id}: no covers! names it"),
            );
        }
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

[[feature]]
id = "F-AAA-02"
title = "covered too"
area = "AAA"
surfaces = ["core"]
"#;

    fn hit(id: &str, line: usize) -> Hit {
        Hit {
            file: "crates/x/tests/t.rs".into(),
            line,
            id: id.into(),
        }
    }

    fn messages(features: &str, hits: &[Hit]) -> Vec<String> {
        check(features, hits)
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
        assert_eq!(messages(FILE, &ok), Vec::<String>::new());

        // An id without a covers! hit fails, at its entry.
        let got = messages(FILE, &[hit("F-AAA-01", 3)]);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(
            got[0].starts_with("contracts/features.toml:9: F-AAA-02"),
            "{got:?}"
        );
        assert!(got[0].contains("no covers!"), "{got:?}");

        // An id that is not in the file fails, at the macro call.
        let got = messages(
            FILE,
            &[hit("F-AAA-01", 3), hit("F-AAA-02", 9), hit("F-ZZZ-99", 21)],
        );
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].starts_with("crates/x/tests/t.rs:21: "), "{got:?}");
        assert!(
            got[0].contains("F-ZZZ-99") && got[0].contains("not in"),
            "{got:?}"
        );
    }

    #[test]
    fn test_feature_surfaces_are_from_the_list() {
        let entry = |surfaces: &str| {
            format!("[[feature]]\nid = \"F-BBB-01\"\ntitle = \"t\"\narea = \"BBB\"\n{surfaces}\n")
        };
        let covered = [hit("F-BBB-01", 1)];
        let ok = entry("surfaces = [\"core\", \"cli\", \"service\", \"web\", \"tray\", \"image\"]");
        assert!(messages(&ok, &covered).is_empty());
        for (surfaces, needle) in [
            ("surfaces = [\"app\"]", "surface"),
            ("surfaces = [\"web\", \"desktop\"]", "surface"),
            ("surfaces = []", "surfaces"),
            ("", "surfaces"),
        ] {
            let got = messages(&entry(surfaces), &covered);
            assert!(only(&got, needle), "{surfaces:?}: {got:?}");
        }
    }

    #[test]
    fn test_features_check_entry_shape() {
        let entry = "[[feature]]\nid = \"F-BBB-01\"\ntitle = \"t\"\narea = \"BBB\"\nsurfaces = [\"core\"]\n";
        let covered = [hit("F-BBB-01", 1)];
        let twice = format!("{entry}{entry}");
        assert!(only(&messages(&twice, &covered), "twice"));
        assert!(only(&messages("[[feature]\n", &[]), "features.toml"));
        // A key outside the four fails once, at the entry, naming each.
        let extra = format!("{entry}status = \"done\"\ntask = \"T1\"\n");
        let got = messages(&extra, &covered);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(
            got[0],
            "contracts/features.toml:2: F-BBB-01: unknown keys status, task; \
             an entry holds id, title, area, surfaces"
        );
    }
}
