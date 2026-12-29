use std::path::{Path, PathBuf};

use include_dir::{Dir, DirEntry, File};

use super::{BUNDLE_DIR, Steps, hash_of, inputs, recipe, recipe_inputs, source_hash, walk};

fn progress(out: &str) -> Vec<String> {
    let mut steps = Steps::default();
    out.lines().filter_map(|line| steps.feed(line)).collect()
}

/// podman's output of a two-stage build whose RUN commands print
/// lines that look like step lines.
#[test]
fn test_progress_of_a_multi_stage_build() {
    podstage_testkit::covers!("F-RUN-05", "F-SET-09");
    let out = "\
[1/2] STEP 1/2: FROM 10ce2859f6a2 AS first
[1/2] STEP 2/2: RUN echo \"STEP 1/1: inside a RUN\" > /f && cat /f
STEP 1/1: inside a RUN
--> Using cache a20419f974aa99ce9457bd7a4654d6f8791bfe8d869ef62b049e5f89efc4dda3
--> a20419f974aa
[2/2] STEP 1/3: FROM 10ce2859f6a2
[2/2] STEP 2/3: COPY --from=first /f /f
--> ebf0723952df
[2/2] STEP 3/3: RUN echo STEP 9/9: output
STEP 9/9: output
[2/2] COMMIT localhost/bp-lines-probe
--> 82c26b6e02ef
Successfully tagged localhost/bp-lines-probe:latest
82c26b6e02ef3356d69c83b5e1c81e13a6f2874aad3ab7bf1830c726e200f7d8
";
    assert_eq!(
        progress(out),
        [
            "[1/2] STEP 1/2: FROM 10ce2859f6a2 AS first",
            "[1/2] STEP 2/2: RUN echo \"STEP 1/1: inside a RUN\" > /f && cat /f",
            "--> Using cache a20419f974aa99ce9457bd7a4654d6f8791bfe8d869ef62b049e5f89efc4dda3",
            "[2/2] STEP 1/3: FROM 10ce2859f6a2",
            "[2/2] STEP 2/3: COPY --from=first /f /f",
            "[2/2] STEP 3/3: RUN echo STEP 9/9: output",
            "[2/2] COMMIT localhost/bp-lines-probe",
        ]
    );
    // A stage prefix alone makes no progress line.
    let none = "\
[1/2] Trying to pull docker.io/library/archlinux:latest...
[x/2] STEP 1/2: FROM x
[1/2]STEP 1/2: FROM x
[1/] STEP 1/2: FROM x
[1/2] COMMIT before any step
";
    assert_eq!(progress(none), Vec::<String>::new());
}

fn hash(files: &[(&str, &[u8])]) -> String {
    let files: Vec<(PathBuf, &[u8])> = files.iter().map(|(p, b)| (PathBuf::from(p), *b)).collect();
    let mut kept = recipe_inputs(files);
    kept.sort_by(|a, b| a.0.cmp(&b.0));
    hash_of(&kept)
}

#[test]
fn test_source_hash_ignores_docs_and_the_dev_recipe() {
    podstage_testkit::covers!("T-RUN-21");
    let base: &[(&str, &[u8])] = &[
        ("Containerfile", b"FROM x\n"),
        ("entrypoint.sh", b"exec a\n"),
    ];
    let before = hash(base);
    let with_doc = [
        base,
        &[("README.md", b"# how this image works\n".as_slice())],
    ]
    .concat();
    assert_eq!(hash(&with_doc), before);
    let fixed_doc = [base, &[("README.md", b"# corrected\n".as_slice())]].concat();
    assert_eq!(hash(&fixed_doc), before);
    // Anything the build reads counts, a comment in it too.
    let commented: &[(&str, &[u8])] = &[
        ("Containerfile", b"FROM x\n# a comment\n"),
        ("entrypoint.sh", b"exec a\n"),
    ];
    assert_ne!(hash(commented), before);
    // Order of the listing does not matter; a renamed file does.
    let reversed: Vec<_> = base.iter().rev().copied().collect();
    assert_eq!(hash(&reversed), before);
    let renamed: &[(&str, &[u8])] = &[("Containerfile", b"FROM x\n"), ("entry.sh", b"exec a\n")];
    assert_ne!(hash(renamed), before);
    // The development recipe is no input.
    let with_fake = [base, &[("Containerfile.fake", b"FROM y\n".as_slice())]].concat();
    assert_eq!(hash(&with_fake), before);
    let fake_changed = [base, &[("Containerfile.fake", b"FROM z\n".as_slice())]].concat();
    assert_eq!(hash(&fake_changed), before);
    // Bytes cannot move between name and content unnoticed.
    assert_ne!(hash(&[("ab", b"c")]), hash(&[("a", b"bc")]));
    // The embedded recipe holds the image's own files.
    let names: Vec<String> = recipe()
        .iter()
        .map(|(p, _)| p.to_string_lossy().into_owned())
        .collect();
    assert!(names.iter().any(|n| n == "Containerfile"), "{names:?}");
}

#[test]
fn test_source_hash_changes_with_a_patch_file() {
    podstage_testkit::covers!("F-RUN-05");
    let files = inputs();
    assert_eq!(hash_of(&files), source_hash());
    let patches = Path::new(BUNDLE_DIR).join("vendor/patches");
    let at = files
        .iter()
        .position(|(p, _)| p.starts_with(&patches) && p.extension().is_some_and(|e| e == "patch"))
        .expect("a patch file among the image inputs");
    let mut owned: Vec<(PathBuf, Vec<u8>)> =
        files.iter().map(|(p, b)| (p.clone(), b.to_vec())).collect();
    owned[at].1.push(b'\n');
    assert_ne!(hash_of(&owned), source_hash(), "a changed patch");
    owned[at].1.pop();
    assert_eq!(hash_of(&owned), source_hash());
    owned.remove(at);
    assert_ne!(hash_of(&owned), source_hash(), "a removed patch");
    // What else the Rust stage reads counts the same way.
    for input in [
        "Cargo.lock",
        "rust-toolchain.toml",
        "tools/fetch_vendor.sh",
        "vendor/pins.toml",
        "crates/host/src/main.rs",
    ] {
        let path = Path::new(BUNDLE_DIR).join(input);
        assert!(files.iter().any(|(p, _)| *p == path), "{input}");
    }
    // The development recipe stays out; the bundle holds no recipe file,
    // so an edit of one never reruns the image's cargo build.
    assert!(
        !files
            .iter()
            .any(|(p, _)| p == Path::new("Containerfile.fake"))
    );
    let recipes = Path::new(BUNDLE_DIR).join("containers");
    assert!(!files.iter().any(|(p, _)| p.starts_with(&recipes)));
}

static TREE: Dir<'static> = Dir::new(
    "",
    &[
        DirEntry::File(File::new("kept.rs", b"code")),
        DirEntry::File(File::new(".notes", b"notes")),
        DirEntry::File(File::new("kept.rs~", b"backup")),
        DirEntry::File(File::new("kept.rs.swo", b"swap")),
        DirEntry::File(File::new("fix.patch.orig", b"orig")),
        DirEntry::File(File::new("fix.patch.rej", b"rej")),
        DirEntry::File(File::new("0001-fix.patch", b"patch")),
        DirEntry::Dir(Dir::new(
            "sub",
            &[DirEntry::File(File::new("sub/.kept.rs.swp", b"swap"))],
        )),
        DirEntry::Dir(Dir::new(
            ".git",
            &[DirEntry::File(File::new(".git/config", b"[core]"))],
        )),
    ],
);

#[test]
fn test_embedded_leftovers_are_never_staged() {
    podstage_testkit::covers!("F-CFG-12");
    let mut got: Vec<String> = walk(&TREE)
        .iter()
        .map(|(p, _)| p.to_string_lossy().into_owned())
        .collect();
    got.sort();
    assert_eq!(got, ["0001-fix.patch", "kept.rs"]);
    // Nothing of the checkout's embedded folders is a leftover.
    for (path, _) in inputs() {
        assert!(super::shipped(&path), "{path:?}");
    }
}
