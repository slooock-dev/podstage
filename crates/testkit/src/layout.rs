//! A crate whose integration tests are one binary: each file of `tests/`
//! is a module of `tests/all.rs`, and the manifest sets `autotests =
//! false`. Cargo then never compiles a file of `tests/` or a folder's
//! `tests/<dir>/main.rs` that neither `all.rs` nor a `[[test]]` names,
//! and says nothing.

use std::fs;
use std::path::Path;

use crate::must;

/// Fails unless every file directly in `<manifest_dir>/tests` and every
/// `main.rs` of a folder there is declared in `tests/all.rs` (`mod
/// <name>;`) or is the path of a `[[test]]` in the crate's `Cargo.toml`.
/// The failure names each lost file, relative to `tests/`.
pub fn assert_test_files_run(manifest_dir: &str) {
    let dir = Path::new(manifest_dir);
    let root = must(
        fs::read_to_string(dir.join("tests/all.rs")),
        "read tests/all.rs",
    );
    let manifest = must(
        fs::read_to_string(dir.join("Cargo.toml")),
        "read Cargo.toml",
    );
    let entries = must(fs::read_dir(dir.join("tests")), "list tests/");
    let mut lost = Vec::new();
    for entry in entries {
        let path = must(entry, "list tests/").path();
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        // The two targets cargo discovers without `autotests = false`.
        let (module, file) = if path.is_dir() {
            if !path.join("main.rs").is_file() {
                continue;
            }
            (name, format!("{name}/main.rs"))
        } else if let Some(stem) = name.strip_suffix(".rs") {
            (stem, name.to_owned())
        } else {
            continue;
        };
        let declared = root.lines().any(|l| l.trim() == format!("mod {module};"));
        let own = manifest.contains(&format!("path = \"tests/{file}\""));
        if !declared && !own {
            lost.push(file);
        }
    }
    lost.sort();
    assert!(
        lost.is_empty(),
        "never compiled, declare them in tests/all.rs or as a [[test]]: {lost:?}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_only_the_undeclared_files_are_named() {
        let dir = tempfile::tempdir().unwrap();
        let put = |rel: &str, text: &str| crate::put(dir.path().join(rel), text);
        put(
            "Cargo.toml",
            "[package]\nname = \"x\"\nautotests = false\n\n\
             [[test]]\nname = \"all\"\npath = \"tests/all.rs\"\n\n\
             [[test]]\nname = \"own\"\npath = \"tests/own.rs\"\n",
        );
        put("tests/all.rs", "mod shared;\n\nmod declared;\n");
        put("tests/declared.rs", "");
        put("tests/own.rs", "");
        put("tests/shared/mod.rs", "");
        put("tests/data/case.json", "{}");
        put("tests/lost.rs", "");
        put("tests/folder/main.rs", "");
        let manifest = dir.path().to_str().unwrap().to_owned();
        let failed = std::panic::catch_unwind(|| assert_test_files_run(&manifest)).unwrap_err();
        let said = failed.downcast_ref::<String>().cloned().unwrap_or_default();
        assert!(
            said.ends_with(r#": ["folder/main.rs", "lost.rs"]"#),
            "{said}"
        );

        // Declared, the same tree passes.
        put("tests/all.rs", "mod shared;\n\nmod declared;\nmod lost;\n");
        put(
            "Cargo.toml",
            "[package]\nname = \"x\"\nautotests = false\n\n\
             [[test]]\nname = \"all\"\npath = \"tests/all.rs\"\n\n\
             [[test]]\nname = \"own\"\npath = \"tests/own.rs\"\n\n\
             [[test]]\nname = \"folder\"\npath = \"tests/folder/main.rs\"\n",
        );
        assert_test_files_run(&manifest);
    }
}
