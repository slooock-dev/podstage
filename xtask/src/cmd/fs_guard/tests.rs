use super::*;
use crate::cmd::tree::Root;

/// A repository root in a temp dir, removed on drop.
struct Tree(Root);

impl Tree {
    fn new(name: &str) -> Tree {
        let root = Root::new(&format!("fs-guard-{name}"));
        fs::create_dir_all(root.join(SRC)).unwrap();
        Tree(root)
    }

    fn put(&self, rel: &str, text: &str) -> &Tree {
        self.0.put(rel, text);
        self
    }

    fn src(&self, rel: &str, text: &str) -> &Tree {
        self.put(&format!("{SRC}/{rel}"), text)
    }

    fn check(&self) -> Result<(), String> {
        check(&self.0)
    }
}

fn allow(file: &str, func: &str, call: &str) -> String {
    format!(
        "[[allow]]\nfile = \"{file}\"\nfn = \"{func}\"\ncall = \"{call}\"\nwhy = \"own data\"\n"
    )
}

#[test]
fn test_fs_guard_refuses_a_planted_call() {
    let t = Tree::new("planted");
    t.src(
        "sandbox/home.rs",
        "use std::fs;\nfn read_home(p: &Path) {\n    let _ = fs::read(p);\n}\n",
    );
    let err = t.check().unwrap_err();
    assert!(
        err.contains("crates/core/src/sandbox/home.rs:3: fs::read in fn read_home"),
        "{err}"
    );
    // A module outside the guarded ones is not looked at.
    let t = Tree::new("unguarded");
    t.src("ops/x.rs", "fn f() { let _ = std::fs::read(p); }\n");
    t.src("sandbox.rs", "fn f() {}\n");
    t.check().unwrap();
}

#[test]
fn test_fs_guard_finds_every_spelling() {
    let cases = [
        (
            "fn f() { std::fs::remove_dir_all(p); }",
            "fs::remove_dir_all",
        ),
        ("fn f() { let _ = File::open(p); }", "File::open"),
        (
            "fn f() { let _ = std::fs::File::create(p); }",
            "File::create",
        ),
        ("fn f() { File::options().read(true); }", "File::options"),
        ("fn f() { OpenOptions::new(); }", "OpenOptions"),
        ("fn f() { p.read_dir(); }", "Path::read_dir"),
        ("fn f() { p.read_link(); }", "Path::read_link"),
        (
            "use std::fs::{self, rename};\nfn f() { rename(a, b); }",
            "fs::rename",
        ),
        (
            "use std::os::unix::fs::symlink;\nfn f() { symlink(a, b); }",
            "fs::symlink",
        ),
        ("use std::fs::copy as cp;\nfn f() { cp(a, b); }", "fs::copy"),
        (
            "fn f() { x.map(fs::read_to_string); }",
            "fs::read_to_string",
        ),
        (
            "fn f() { crate::fsx::write_atomic(p, b); }",
            "fsx::write_atomic",
        ),
        (
            "use crate::fsx::{self, copy_file_atomic};\nfn f() { copy_file_atomic(a, b); }",
            "fsx::copy_file_atomic",
        ),
        (
            "fn f() { fs::set_permissions(p, m); }",
            "fs::set_permissions",
        ),
        ("fn f() { fs::create_dir_all(p); }", "fs::create_dir_all"),
    ];
    for (i, (code, call)) in cases.iter().enumerate() {
        let t = Tree::new(&format!("spelling-{i}"));
        t.src("games/x.rs", code);
        let err = t.check().unwrap_err();
        assert!(err.contains(&format!("{call} in fn f")), "{code}: {err}");
    }
    // Not flagged: rustix, queries, a folder's own methods, text.
    let t = Tree::new("clean");
    t.src(
        "prefix/x.rs",
        "use rustix::fs::{self as at, OFlags};\n\
         use std::os::unix::fs::PermissionsExt;\n\
         fn f() {\n\
             rustix::fs::access(p, m);\n\
             let _ = fs::metadata(p);\n\
             let _ = fs::symlink_metadata(p);\n\
             let _ = fs::canonicalize(p);\n\
             folder.read_link(&name);\n\
             folder.symlink(t, n);\n\
             let s = \"fs::read(p)\"; // fs::write(p)\n\
             fn read() {}\n\
         }\n",
    );
    t.check().unwrap();
}

/// Every folder below a guarded module is read, whatever its name.
#[test]
fn test_fs_guard_reads_every_folder_of_a_guarded_module() {
    for dir in ["target", "node_modules", ".hidden"] {
        let t = Tree::new("folders");
        t.src(
            &format!("saves/{dir}/x.rs"),
            "fn f() { let _ = std::fs::read(p); }\n",
        );
        let err = t.check().unwrap_err();
        assert!(
            err.contains(&format!("crates/core/src/saves/{dir}/x.rs:1")),
            "{err}"
        );
    }
}

#[test]
fn test_fs_guard_skips_test_items() {
    let t = Tree::new("tests");
    t.src(
        "saves/x.rs",
        "fn f() {}\n\
         #[cfg(test)]\n\
         mod tests {\n    fn t() { std::fs::write(p, b); }\n}\n\
         #[cfg(test)]\n#[allow(dead_code)]\nfn helper() { std::fs::read(p); }\n\
         #[cfg(test)]\nmod more;\n\
         #[cfg(test)]\n#[path = \"x_tests.rs\"]\nmod other;\n\
         fn g() { std::fs::read(p); }\n",
    );
    t.src("saves/x/more.rs", "fn t() { std::fs::write(p, b); }\n");
    t.src("saves/x_tests.rs", "fn t() { std::fs::write(p, b); }\n");
    let err = t.check().unwrap_err();
    assert_eq!(err.matches("plain path access").count(), 1, "{err}");
    assert!(err.contains("fs::read in fn g"), "{err}");
}

#[test]
fn test_fs_guard_allowlist_entries_match_and_stay_true() {
    let t = Tree::new("allow");
    t.src(
        "steam/x.rs",
        "fn own() { std::fs::read(p); }\nfn other() { std::fs::read(p); }\n",
    );
    t.put(ALLOWLIST, &allow("steam/x.rs", "own", "fs::read"));
    // The entry names one function: the same call in another one fails.
    let err = t.check().unwrap_err();
    assert!(err.contains("fs::read in fn other"), "{err}");
    assert!(!err.contains("fn own"), "{err}");
    t.put(
        ALLOWLIST,
        &format!(
            "{}{}",
            allow("steam/x.rs", "own", "fs::read"),
            allow("steam/x.rs", "other", "fs::read")
        ),
    );
    t.check().unwrap();
    // An entry that matches nothing fails.
    t.src("steam/x.rs", "fn own() { std::fs::read(p); }\n");
    let err = t.check().unwrap_err();
    assert!(
        err.contains("entry steam/x.rs fn other fs::read matches no call"),
        "{err}"
    );
    // An entry without a reason fails.
    t.put(
        ALLOWLIST,
        "[[allow]]\nfile = \"steam/x.rs\"\nfn = \"own\"\ncall = \"fs::read\"\nwhy = \" \"\n",
    );
    let err = t.check().unwrap_err();
    assert!(err.contains("empty why"), "{err}");
}

#[test]
fn test_the_core_crate_passes_the_fs_guard() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    check(&root).unwrap();
}

#[test]
fn test_fs_guard_refuses_imports_that_hide_a_call() {
    let cases = [
        (
            "use std::fs as f;\nfn g() { f::read(p); }",
            "use std::fs as f",
        ),
        ("use std::fs::{self as f, File};", "use std::fs as f"),
        ("use std::{fs as f};", "use std::fs as f"),
        (
            "use std::os::unix::fs as ufs;\nfn g() { ufs::symlink(a, b); }",
            "use std::os::unix::fs as ufs",
        ),
        (
            "use std::os::unix::fs::{self as ufs};",
            "use std::os::unix::fs as ufs",
        ),
        (
            "use crate::fsx as x;\nfn g() { x::write_atomic(p, b); }",
            "use crate::fsx as x",
        ),
        (
            "use crate::fsx::{self as x, Folder};",
            "use crate::fsx as x",
        ),
        (
            "use super::super::{fsx as x};",
            "use super::super::fsx as x",
        ),
        (
            "use std::fs::File as F;\nfn g() { F::open(p); }",
            "use std::fs::File as F",
        ),
        (
            "use std::fs::{OpenOptions as O};",
            "use std::fs::OpenOptions as O",
        ),
        ("use std::fs::DirBuilder;", "use std::fs::DirBuilder"),
        (
            "use std::fs::DirBuilder as D;",
            "use std::fs::DirBuilder as D",
        ),
        ("use std::fs::*;", "use std::fs::*"),
        ("use std::os::unix::fs::*;", "use std::os::unix::fs::*"),
        ("use crate::fsx::*;", "use crate::fsx::*"),
        (
            "fn g() { std::fs::DirBuilder::new().create(p); }",
            "DirBuilder in fn g",
        ),
        (
            "fn g() { std::os::unix::fs::chown(p, None, None); }",
            "fs::chown in fn g",
        ),
        (
            "use std::os::unix::fs::lchown;\nfn g() { lchown(p, None, None); }",
            "fs::lchown in fn g",
        ),
    ];
    for (i, (code, hit)) in cases.iter().enumerate() {
        let t = Tree::new(&format!("import-{i}"));
        t.src("runner/x.rs", code);
        let err = t.check().unwrap_err();
        assert!(err.contains(hit), "{code}: {err}");
    }
    // Plain names, traits and other modules called `fs` pass.
    let t = Tree::new("import-clean");
    t.src(
        "runner/x.rs",
        "use std::fs::{self, File};\n\
         use std::fs::OpenOptions;\n\
         use std::os::unix::fs::{MetadataExt, PermissionsExt as _};\n\
         use crate::fsx::{self, Folder};\n\
         use crate::ops::fs as host_fs;\n\
         use rustix::fs::{self as at};\n\
         use std::io::Write as _;\n\
         fn g(f: File) {}\n",
    );
    t.check().unwrap();
    // A file the allowlist names is exempt from the import rules.
    let t = Tree::new("import-allowed");
    t.src(
        "steam/x.rs",
        "use std::fs as f;\nfn own() { std::fs::read(p); }\n",
    );
    t.put(ALLOWLIST, &allow("steam/x.rs", "own", "fs::read"));
    t.check().unwrap();
}
