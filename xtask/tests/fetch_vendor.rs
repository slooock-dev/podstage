//! `tools/fetch_vendor.sh` on a scratch tree: a git pin and a crate-file
//! pin served from local paths, one patch each.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Tree {
    dir: tempfile::TempDir,
}

fn ok(cmd: &mut Command) -> String {
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{cmd:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn git(dir: &Path, args: &[&str]) -> String {
    ok(Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@localhost"])
        .args(args))
}

fn sha256(path: &Path) -> String {
    let out = ok(Command::new("sha256sum").arg(path));
    out.split_whitespace().next().unwrap().to_string()
}

fn write(path: PathBuf, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

const PATCH: &str = "\
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1 +1,7 @@
 pub fn base() {}
+
+#[cfg(test)]
+mod tests {
+    #[test]
+    fn patched_test_runs() {}
+}
";

impl Tree {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/fetch_vendor.sh");
        fs::create_dir_all(root.join("tools")).unwrap();
        fs::copy(script, root.join("tools/fetch_vendor.sh")).unwrap();

        // The git pin: a repository with one commit.
        let up = root.join("up");
        write(up.join("src/lib.rs"), "pub fn base() {}\n");
        write(
            up.join("Cargo.toml"),
            "[package]\nname = \"gitpin\"\nversion = \"1.0.0\"\nedition = \"2024\"\n",
        );
        git(&up, &["init", "-q"]);
        git(&up, &["add", "-A"]);
        git(&up, &["commit", "-qm", "base"]);
        git(&up, &["tag", "v1"]);
        let commit = git(&up, &["rev-parse", "HEAD"]);
        let tar = root.join("up.tar");
        ok(Command::new("git")
            .arg("-C")
            .arg(&up)
            .args(["-c", "tar.umask=0002", "archive", "--format=tar"])
            .arg("-o")
            .arg(&tar)
            .arg("HEAD"));

        // The crate pin: a .crate file.
        let pkg = root.join("pkg/cratepin-1.0.0");
        write(pkg.join("src/lib.rs"), "pub fn base() {}\n");
        write(
            pkg.join("Cargo.toml"),
            "[package]\nname = \"cratepin\"\nversion = \"1.0.0\"\nedition = \"2024\"\n",
        );
        write(
            pkg.join(".cargo_vcs_info.json"),
            "{\n  \"git\": {\n    \"sha1\": \"0123456789012345678901234567890123456789\"\n  },\n  \"path_in_vcs\": \"\"\n}\n",
        );
        let krate = root.join("cratepin-1.0.0.crate");
        ok(Command::new("tar")
            .arg("-czf")
            .arg(&krate)
            .arg("-C")
            .arg(root.join("pkg"))
            .arg("cratepin-1.0.0"));

        write(
            root.join("vendor/pins.toml"),
            &format!(
                "# comment\n\n[[pin]]\nname = \"gitpin\"\nurl = \"file://{}\"\nrev = \"v1\"\ncommit = \"{commit}\"\nsha256 = \"{}\"\nimage = true\n\n\
                 [[pin]]\nname = \"cratepin\"\nurl = \"file://{}\"\nrev = \"1.0.0\"\ncommit = \"0123456789012345678901234567890123456789\"\nsha256 = \"{}\"\n",
                up.display(),
                sha256(&tar),
                krate.display(),
                sha256(&krate),
            ),
        );
        write(root.join("vendor/patches/gitpin/0001-test.patch"), PATCH);
        write(
            root.join("vendor/patches/cratepin/0001-change.patch"),
            "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-pub fn base() {}\n+pub fn changed() {}\n",
        );
        Tree { dir }
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new("sh");
        cmd.arg(self.dir.path().join("tools/fetch_vendor.sh"))
            .args(args)
            .env("CARGO_NET_OFFLINE", "true")
            // Each fixture builds in its own tree: in one shared target a
            // fixture would pass with another's build.
            .env_remove("CARGO_TARGET_DIR")
            // The gate's cache volume: a fixture would write into it.
            .env_remove("PODSTAGE_VENDOR_CACHE");
        cmd
    }

    /// A fetch of fresh trees with the cache folder `cache`.
    fn fetch_cached(&self) -> String {
        for name in ["gitpin", "cratepin"] {
            if self.src(name).exists() {
                fs::remove_dir_all(self.src(name)).unwrap();
            }
        }
        let out = self
            .command(&[])
            .env("PODSTAGE_VENDOR_CACHE", self.cache())
            .output()
            .unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{said}");
        said
    }

    fn cache(&self) -> PathBuf {
        self.dir.path().join("cache")
    }

    /// The cache's file names, sorted.
    fn entries(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.cache())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// The commit the pin of `name` names.
    fn pinned(&self, name: &str) -> String {
        let pins = fs::read_to_string(self.dir.path().join("vendor/pins.toml")).unwrap();
        let pin = pins.split(&format!("name = \"{name}\"")).nth(1).unwrap();
        let commit = pin.split("commit = \"").nth(1).unwrap();
        commit.split('"').next().unwrap().to_string()
    }

    /// Takes both upstreams away: only the cache can serve a fetch.
    fn cut_upstream(&self) {
        fs::remove_dir_all(self.dir.path().join("up")).unwrap();
        fs::remove_file(self.dir.path().join("cratepin-1.0.0.crate")).unwrap();
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{args:?}: {text}");
        text
    }

    fn src(&self, name: &str) -> PathBuf {
        self.dir.path().join("vendor/src").join(name)
    }

    fn read(&self, name: &str, file: &str) -> String {
        fs::read_to_string(self.src(name).join(file)).unwrap()
    }
}

#[test]
fn test_fetch_applies_patches_stamps_and_is_then_a_no_op() {
    let tree = Tree::new();
    assert!(!tree.run(&["--verify"]).status.success());
    tree.ok(&[]);
    assert!(
        tree.read("gitpin", "src/lib.rs")
            .contains("patched_test_runs")
    );
    assert_eq!(tree.read("cratepin", "src/lib.rs"), "pub fn changed() {}\n");
    assert!(tree.src("gitpin").join(".podstage-applied").is_file());
    write(tree.src("gitpin").join("marker"), "kept");
    tree.ok(&[]);
    assert_eq!(tree.read("gitpin", "marker"), "kept");
    fs::remove_file(tree.src("gitpin").join("marker")).unwrap();
    tree.ok(&["--verify"]);
}

#[test]
fn test_verify_fails_after_a_patch_edit_and_a_fetch_repairs_it() {
    let tree = Tree::new();
    tree.ok(&[]);
    let patch = tree
        .dir
        .path()
        .join("vendor/patches/cratepin/0001-change.patch");
    let text = fs::read_to_string(&patch).unwrap();
    write(patch, &text.replace("changed", "edited"));
    let out = tree.run(&["--verify"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("cratepin"));
    tree.ok(&[]);
    assert_eq!(tree.read("cratepin", "src/lib.rs"), "pub fn edited() {}\n");
    tree.ok(&["--verify"]);
}

#[test]
fn test_only_is_repeatable_and_image_selects_the_image_pins() {
    let tree = Tree::new();
    tree.ok(&["--image"]);
    assert!(tree.src("gitpin").is_dir());
    assert!(!tree.src("cratepin").exists());
    tree.ok(&["--verify", "--image"]);
    assert!(!tree.run(&["--verify"]).status.success());
    tree.ok(&["--only", "gitpin", "--only", "cratepin"]);
    tree.ok(&["--verify"]);
    assert!(!tree.run(&["--only", "nothing"]).status.success());
}

#[test]
fn test_wrong_checksum_or_commit_leaves_no_tree() {
    for (from, to) in [
        ("sha256 = \"", "sha256 = \"0"),
        ("commit = \"0123", "commit = \"9123"),
    ] {
        let tree = Tree::new();
        let pins = tree.dir.path().join("vendor/pins.toml");
        let text = fs::read_to_string(&pins).unwrap();
        write(pins, &text.replace(from, to));
        assert!(!tree.run(&["--only", "cratepin"]).status.success(), "{to}");
        assert!(!tree.src("cratepin").exists(), "{to}");
    }
}

#[test]
fn test_a_patch_that_does_not_apply_leaves_no_tree() {
    let tree = Tree::new();
    write(
        tree.dir.path().join("vendor/patches/gitpin/0002-bad.patch"),
        "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-pub fn absent() {}\n+pub fn x() {}\n",
    );
    assert!(!tree.run(&["--only", "gitpin"]).status.success());
    assert!(!tree.src("gitpin").exists());
}

#[test]
fn test_test_runs_the_tests_the_patches_add() {
    let tree = Tree::new();
    let out = tree.ok(&["--test", "gitpin"]);
    assert!(out.contains("patched_test_runs"), "{out}");
    let out = tree.ok(&["--test", "cratepin"]);
    assert!(out.contains("no tests"), "{out}");
}

fn refused(tree: &Tree, args: &[&str], name: &str) {
    let out = tree.run(args);
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success(), "{args:?} passed");
    assert!(said.contains(&format!("vendor/src/{name}")), "{said}");
}

#[test]
fn test_verify_sees_changes_made_in_a_tree() {
    for name in ["gitpin", "cratepin"] {
        let changes: [&dyn Fn(&Path); 4] = [
            &|dir| write(dir.join("src/lib.rs"), "pub fn edited() {}\n"),
            &|dir| write(dir.join("src/new.rs"), "pub fn new() {}\n"),
            &|dir| {
                write(dir.join("src/lib.rs"), "pub fn edited() {}\n");
                git(dir, &["commit", "-qam", "local"]);
            },
            &|dir| fs::remove_dir_all(dir.join(".git")).unwrap(),
        ];
        for change in changes {
            let tree = Tree::new();
            tree.ok(&[]);
            change(&tree.src(name));
            refused(&tree, &["--verify"], name);
        }
    }
}

#[test]
fn test_a_fetch_keeps_a_changed_tree_and_refuses_to_replace_it() {
    let tree = Tree::new();
    tree.ok(&[]);
    write(
        tree.src("cratepin").join("src/lib.rs"),
        "pub fn edited() {}\n",
    );
    // Nothing to replace: the tree stays as it is.
    tree.ok(&[]);
    assert_eq!(tree.read("cratepin", "src/lib.rs"), "pub fn edited() {}\n");
    let patch = tree
        .dir
        .path()
        .join("vendor/patches/cratepin/0001-change.patch");
    let text = fs::read_to_string(&patch).unwrap();
    write(patch, &text.replace("changed", "other"));
    refused(&tree, &[], "cratepin");
    assert_eq!(tree.read("cratepin", "src/lib.rs"), "pub fn edited() {}\n");
    fs::remove_dir_all(tree.src("cratepin")).unwrap();
    tree.ok(&[]);
    assert_eq!(tree.read("cratepin", "src/lib.rs"), "pub fn other() {}\n");
}

#[test]
fn test_each_patch_is_a_commit_and_a_diff_is_the_next_patch() {
    let tree = Tree::new();
    tree.ok(&[]);
    let log = git(&tree.src("cratepin"), &["log", "--format=%s"]);
    assert_eq!(log, "0001-change.patch\ncratepin 1.0.0");
    assert_eq!(git(&tree.src("cratepin"), &["status", "--porcelain"]), "");
}

/// A test a patch adds that does not report "ok" (ignored here; renamed,
/// behind a feature or lost after a rebase alike) fails `--test` and is
/// named: its filter alone would pass with "running 0 tests".
#[test]
fn test_test_fails_when_a_test_the_patches_add_did_not_run() {
    let tree = Tree::new();
    write(
        tree.dir
            .path()
            .join("vendor/patches/gitpin/0002-ignored.patch"),
        "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -5,3 +5,6 @@ mod tests {\n     #[test]\n     fn patched_test_runs() {}\n+    #[test]\n+    #[ignore]\n+    fn ignored_test() {}\n }\n",
    );
    let out = tree.run(&["--test", "gitpin"]);
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success(), "passed: {said}");
    assert!(said.contains("did not run: ignored_test"), "{said}");
}

/// `--test` builds against every vendored package, so it fetches a crate
/// pin no earlier fetch did: without it the build takes the unpatched
/// registry package, silently.
#[test]
fn test_test_fetches_every_crate_pin() {
    let tree = Tree::new();
    let out = tree.ok(&["--test", "gitpin"]);
    assert!(out.contains("1 tests of its patches passed"), "{out}");
    assert_eq!(tree.read("cratepin", "src/lib.rs"), "pub fn changed() {}\n");
    tree.ok(&["--verify"]);
}

#[test]
fn test_test_leaves_the_tree_verifiable() {
    let tree = Tree::new();
    tree.ok(&["--test", "gitpin"]);
    tree.ok(&["--verify", "--only", "gitpin"]);
}

/// One file under the crate's checksum, one repository under the git pin's
/// that holds the pinned commit.
fn assert_entries(tree: &Tree) {
    let entries = tree.entries();
    assert_eq!(entries.len(), 2, "{entries:?}");
    for name in &entries {
        let entry = tree.cache().join(name);
        if name.ends_with(".git") {
            git(&entry, &["fsck", "--full"]);
            let held = git(&entry, &["rev-parse", "refs/heads/pin"]);
            assert_eq!(held, tree.pinned("gitpin"));
        } else {
            assert_eq!(&sha256(&entry), name);
        }
    }
}

/// Overwrites a cached file, or every object of a cached repository.
fn corrupt(entry: &Path) {
    if !entry.is_dir() {
        return write(entry.to_path_buf(), "broken");
    }
    let mut folders = vec![entry.join("objects")];
    while let Some(folder) = folders.pop() {
        for found in fs::read_dir(folder).unwrap() {
            let path = found.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                // git writes its objects read-only.
                fs::remove_file(&path).unwrap();
                write(path, "broken");
            }
        }
    }
}

fn assert_trees(tree: &Tree) {
    assert!(
        tree.read("gitpin", "src/lib.rs")
            .contains("patched_test_runs")
    );
    assert_eq!(tree.read("cratepin", "src/lib.rs"), "pub fn changed() {}\n");
    tree.ok(&["--verify"]);
}

/// A miss fills the cache under the pinned checksums, and a hit needs no
/// upstream.
#[test]
fn test_a_cached_archive_is_fetched_without_its_upstream() {
    let tree = Tree::new();
    tree.fetch_cached();
    assert_entries(&tree);
    assert_trees(&tree);

    tree.cut_upstream();
    let said = tree.fetch_cached();
    assert_eq!(said.matches("from the cache").count(), 2, "{said}");
    assert_trees(&tree);
}

/// Sources must carry the time of the fetch: cargo takes an output for
/// fresh when no source is newer, silently.
#[test]
fn test_fetched_sources_are_newer_than_what_was_built_before() {
    let tree = Tree::new();
    let before = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    for _ in 0..2 {
        tree.fetch_cached();
        for name in ["gitpin", "cratepin"] {
            let file = tree.src(name).join("Cargo.toml");
            assert!(fs::metadata(file).unwrap().modified().unwrap() > before);
        }
    }
}

#[test]
fn test_a_corrupt_cache_entry_is_deleted_and_fetched_again() {
    let tree = Tree::new();
    tree.fetch_cached();
    let entries = tree.entries();
    for name in &entries {
        corrupt(&tree.cache().join(name));
    }
    let said = tree.fetch_cached();
    assert_eq!(said.matches("corrupt, fetching again").count(), 2, "{said}");
    assert_eq!(tree.entries(), entries);
    assert_entries(&tree);
    assert_trees(&tree);

    // Without the upstream the broken entry is gone and no tree is made.
    for name in &entries {
        corrupt(&tree.cache().join(name));
    }
    tree.cut_upstream();
    fs::remove_dir_all(tree.src("gitpin")).unwrap();
    let out = tree
        .command(&["--only", "gitpin"])
        .env("PODSTAGE_VENDOR_CACHE", tree.cache())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(!tree.src("gitpin").exists());
    assert_eq!(tree.entries().len(), 1);
}

/// The checksum alone does not name the commit: a hit checks it too.
#[test]
fn test_a_cache_hit_still_checks_the_commit() {
    let tree = Tree::new();
    tree.fetch_cached();
    let pins = tree.dir.path().join("vendor/pins.toml");
    let text = fs::read_to_string(&pins).unwrap();
    write(pins, &text.replace("commit = \"", "commit = \"9"));
    for name in ["gitpin", "cratepin"] {
        fs::remove_dir_all(tree.src(name)).unwrap();
        let out = tree
            .command(&["--only", name])
            .env("PODSTAGE_VENDOR_CACHE", tree.cache())
            .output()
            .unwrap();
        assert!(!out.status.success(), "{name}");
        assert!(!tree.src(name).exists(), "{name}");
    }
}

/// FFmpeg, SDL3 and dav1d build their version string from the tree's commit:
/// another one ships a binary that names no source, silently.
#[test]
fn test_a_git_tree_is_at_the_pinned_commit_on_a_miss_and_a_hit() {
    let tree = Tree::new();
    fs::remove_file(
        tree.dir
            .path()
            .join("vendor/patches/gitpin/0001-test.patch"),
    )
    .unwrap();
    let pinned = tree.pinned("gitpin");
    tree.fetch_cached();
    assert_eq!(git(&tree.src("gitpin"), &["rev-parse", "HEAD"]), pinned);
    tree.cut_upstream();
    let said = tree.fetch_cached();
    assert!(said.contains("gitpin from the cache"), "{said}");
    assert_eq!(git(&tree.src("gitpin"), &["rev-parse", "HEAD"]), pinned);
}

/// A copy that fails says nothing about the entry.
#[test]
fn test_an_entry_that_cannot_be_read_is_kept() {
    use std::os::unix::fs::PermissionsExt;
    let tree = Tree::new();
    tree.fetch_cached();
    let entry = tree.entries().into_iter().find(|n| !n.ends_with(".git"));
    let entry = tree.cache().join(entry.unwrap());
    fs::set_permissions(&entry, fs::Permissions::from_mode(0o000)).unwrap();
    let said = tree.fetch_cached();
    assert!(!said.contains("is corrupt"), "{said}");
    assert!(entry.exists(), "{said}");
    assert_trees(&tree);
}

/// A killed run leaves its temporary entry; a young one may be another
/// run's.
#[test]
fn test_old_temporary_entries_are_removed() {
    let tree = Tree::new();
    let (old, young) = (
        tree.cache().join(".part.old"),
        tree.cache().join(".part.new"),
    );
    write(old.join("file"), "x");
    write(young.clone(), "x");
    ok(Command::new("touch").args(["-d", "2 hours ago"]).arg(&old));
    tree.fetch_cached();
    assert!(!old.exists());
    assert!(young.exists());
}
