//! The session image: labels, the stale check, the staged build, its
//! source bundle and the prune of superseded builds.
//!
//! podman never runs here: a scripted runner (`support`) answers in its
//! place.

#[path = "podman_image/bundle.rs"]
mod bundle;
#[path = "podman_image/prebuilt.rs"]
mod prebuilt;
#[path = "podman_image/switch.rs"]
mod switch;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use podstage_core::locks;
use podstage_core::podman::{image, renew};
use podstage_core::run::{Cmd, Outcome, Progress};
use podstage_proto::Code;
use podstage_testkit::fake_podman::SOUND_REPORT;
use podstage_testkit::fake_run::{FakeRun, failed, ran};
use podstage_testkit::{Lines, covers};
use serde_json::{Value, json};

use crate::fixtures::{IMAGE, IMAGE_DEV, code, ino, scene, scene_of};

/// The tag of a build until its check passed.
const IMAGE_NEXT: &str = "localhost/podstage-session:next";

// ---- image -------------------------------------------------------------------

fn inspect_image(labels: Value) -> String {
    json!([{
        "Id": "f00d",
        "RepoTags": [IMAGE],
        "Labels": labels,
        "Config": { "Labels": labels, "User": "player" },
        "Size": 1234,
    }])
    .to_string()
}

fn expect_labels(fake: &FakeRun, image: &str, labels: Value) {
    fake.expect(&["podman", "image", "exists", image], ran(0, ""));
    fake.expect(
        &["podman", "image", "inspect", "--format", "json", image],
        ran(0, &inspect_image(labels)),
    );
}

#[test]
fn test_stale_when_the_source_hash_differs() {
    covers!("F-RUN-05");
    let s = scene();
    let hash = image::source_hash();
    assert_eq!(hash.len(), 64);
    assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()));

    expect_labels(&s.fake, IMAGE, json!({ "io.podstage.src-hash": hash }));
    assert!(!image::is_stale(&s.ctx).unwrap());
    let stale = [
        json!({ "io.podstage.src-hash": "0".repeat(64) }),
        json!({ "io.podstage.src-hash": "" }),
        json!({ "podstage.umu-version": "1.4.4" }),
        json!(null),
        // A development variant is never current.
        json!({ "io.podstage.src-hash": hash, "io.podstage.dev-variant": "1" }),
    ];
    for labels in stale {
        expect_labels(&s.fake, IMAGE, labels.clone());
        assert!(image::is_stale(&s.ctx).unwrap(), "{labels}");
    }
    // A missing image is stale.
    s.fake
        .expect(&["podman", "image", "exists", IMAGE], failed(1, ""));
    assert!(image::is_stale(&s.ctx).unwrap());
    // A podman that fails or answers garbage is an error.
    s.fake.expect(
        &["podman", "image", "exists", IMAGE],
        failed(125, "Error: database is locked"),
    );
    assert!(image::is_stale(&s.ctx).is_err());
    s.fake
        .expect(&["podman", "image", "exists", IMAGE], ran(0, ""));
    s.fake.expect(
        &["podman", "image", "inspect", "--format", "json", IMAGE],
        ran(0, "{not json"),
    );
    assert!(image::is_stale(&s.ctx).is_err());
    s.fake.finish();

    // label: None for a missing image, "" for a label it lacks.
    s.fake
        .expect(&["podman", "image", "exists", IMAGE], failed(1, ""));
    assert_eq!(image::label(&s.ctx, IMAGE, "x").unwrap(), None);
    expect_labels(&s.fake, IMAGE, json!({ "podstage.umu-version": "1.4.4" }));
    let v = image::label(&s.ctx, IMAGE, "podstage.umu-version").unwrap();
    assert_eq!(v.as_deref(), Some("1.4.4"));
    expect_labels(&s.fake, IMAGE, json!({ "podstage.umu-version": "1.4.4" }));
    let v = image::label(&s.ctx, IMAGE, "io.podstage.host-contract").unwrap();
    assert_eq!(v.as_deref(), Some(""));
    s.fake.finish();

    // The image of an instance carries its name.
    let s = scene_of("dev");
    expect_labels(&s.fake, IMAGE_DEV, json!({ "io.podstage.src-hash": hash }));
    assert!(!image::is_stale(&s.ctx).unwrap());
    s.fake.finish();
}

/// A reader keeps the session image's facts: one look serves every
/// read until a job's start or end (`note` of another generation), a
/// forget, or their age; a failed look is never kept; `peek` never asks.
#[test]
fn test_image_facts_are_kept_between_looks() {
    covers!("F-HST-30", "F-RUN-05");
    let s = scene();
    let cache = image::Cache::new(Duration::from_secs(60));
    assert_eq!(cache.peek(), None);
    expect_labels(&s.fake, IMAGE, json!({ "io.podstage.host-contract": "2" }));
    let first = cache.get(&s.ctx).unwrap().unwrap();
    assert_eq!(first.id, "f00d");
    assert_eq!(first.labels["io.podstage.host-contract"], "2");
    // Kept: no podman call (the fake refuses one it does not expect).
    cache.note(7);
    assert_eq!(cache.get(&s.ctx).unwrap().as_ref(), Some(&first));
    cache.note(7);
    assert_eq!(cache.get(&s.ctx).unwrap().as_ref(), Some(&first));
    assert_eq!(cache.peek(), Some(Some(first.clone())));
    s.fake.finish();
    // Another generation: one look anew; the image is gone.
    cache.note(8);
    s.fake
        .expect(&["podman", "image", "exists", IMAGE], failed(1, ""));
    assert_eq!(cache.get(&s.ctx).unwrap(), None);
    assert_eq!(cache.get(&s.ctx).unwrap(), None);
    s.fake.finish();
    // Forgotten, and the look fails: an error, and the next read asks
    // again; peek keeps what the last answered look found.
    cache.forget();
    s.fake.expect(
        &["podman", "image", "exists", IMAGE],
        failed(125, "Error: database is locked"),
    );
    assert!(cache.get(&s.ctx).is_err());
    assert_eq!(cache.peek(), Some(None));
    expect_labels(&s.fake, IMAGE, json!(null));
    assert!(cache.get(&s.ctx).unwrap().unwrap().labels.is_empty());
    s.fake.finish();
    // Past its age every read looks.
    let young = image::Cache::new(Duration::ZERO);
    for _ in 0..2 {
        expect_labels(&s.fake, IMAGE, json!(null));
        young.get(&s.ctx).unwrap();
    }
    s.fake.finish();
}

/// No lock is held across a podman call: a look that waits on podman
/// leaves `peek` free (the service's one runtime thread peeks every
/// tick), and callers that waited for a failing look share its failure
/// instead of asking podman one after another.
#[test]
fn test_a_slow_look_never_stalls_a_peek() {
    covers!("F-HST-30");
    let s = scene();
    let cache = Arc::new(image::Cache::new(Duration::from_secs(60)));
    expect_labels(&s.fake, IMAGE, json!(null));
    cache.get(&s.ctx).unwrap();
    s.fake.finish();
    let slow = |fake: &FakeRun, answer: Outcome| {
        let entered = Arc::new(AtomicBool::new(false));
        let flag = entered.clone();
        fake.expect_with(&["podman", "image", "exists", IMAGE], answer, move |_| {
            flag.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(1500));
        });
        entered
    };
    // A look under way: peek answers at once with what is held.
    cache.forget();
    let entered = slow(&s.fake, ran(0, ""));
    s.fake.expect(
        &["podman", "image", "inspect", "--format", "json", IMAGE],
        ran(0, &inspect_image(json!(null))),
    );
    let look = {
        let (cache, ctx) = (cache.clone(), s.ctx.clone());
        std::thread::spawn(move || cache.get(&ctx).unwrap())
    };
    while !entered.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let asked = Instant::now();
    assert!(cache.peek().is_some_and(|f| f.is_some()));
    assert!(
        asked.elapsed() < Duration::from_millis(500),
        "{:?}",
        asked.elapsed()
    );
    look.join().unwrap();
    s.fake.finish();
    // Two readers behind one failing look: one podman call, both fail.
    cache.forget();
    let entered = slow(&s.fake, failed(125, "Error: database is locked"));
    let readers: Vec<_> = (0..2)
        .map(|_| {
            let (cache, ctx) = (cache.clone(), s.ctx.clone());
            std::thread::spawn(move || cache.get(&ctx).is_err())
        })
        .collect();
    for reader in readers {
        assert!(reader.join().unwrap());
    }
    assert!(entered.load(Ordering::SeqCst));
    s.fake.finish();
}

/// What a build asks podman beside the `podman build`: there is no image,
/// the new one is sound, the tags move and nothing is left over. What it
/// makes of other answers is `switch`'s.
fn around_build(fake: &FakeRun) {
    fake.on("podman", ["image", "exists"]).answer(failed(1, ""));
    fake.on("podman", ["run", "--rm"]).ok(SOUND_REPORT);
    fake.on("podman", ["tag"]).ok("");
    fake.on("podman", ["image", "rm"]).ok("");
    fake.on("podman", ["images"]).ok("[]");
}

/// The `podman build` among the calls so far.
fn build_call(fake: &FakeRun) -> Cmd {
    let calls = fake.calls();
    let mut builds = calls.into_iter().filter(|c| c.args[0] == "build");
    builds.next().expect("no podman build")
}

/// A build of a program without prebuilt files.
fn build_argv<'a>(image: &'a str, hash_arg: &'a str, label: &'a str, dir: &'a str) -> Vec<&'a str> {
    vec![
        "podman",
        "build",
        "-t",
        image,
        "--build-arg",
        hash_arg,
        "--build-arg",
        "HOST_BUILD=source",
        "--label",
        label,
        dir,
    ]
}

/// Name and bytes of every file in `dir`, sorted, with `.md`, the
/// development recipe and the source bundle's folder left out.
fn files_of(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            !name.ends_with(".md") && name != "Containerfile.fake" && name != image::BUNDLE_DIR
        })
        .map(|e| {
            assert!(e.file_type().unwrap().is_file(), "{:?}", e.path());
            (
                e.file_name().to_string_lossy().into_owned(),
                fs::read(e.path()).unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

#[test]
fn test_image_sources_are_embedded_and_staged() {
    covers!("F-CFG-12", "F-RUN-05");
    let s = scene();
    let stage = s.data().join("setup/image");
    let stage_s = stage.to_string_lossy().into_owned();
    let hash_arg = format!("SRC_HASH={}", image::source_hash());
    let label = format!("io.podstage.image={IMAGE}");
    let lines = Lines(Mutex::new(Vec::new()));

    around_build(&s.fake);
    s.fake.expect(
        &build_argv(IMAGE_NEXT, &hash_arg, &label, &stage_s),
        ran(0, ""),
    );
    renew::image(&s.ctx, &lines).unwrap();
    assert_eq!(build_call(&s.fake).timeout, Duration::from_secs(7200));
    s.fake.finish();

    // The staged folder is the recipe of this checkout, file for file: a
    // file of the folder the binary does not carry fails here.
    let recipe = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../containers/session");
    let staged = files_of(&stage);
    assert_eq!(staged, files_of(&recipe));
    // `files_of` leaves the development recipe out on both sides.
    assert!(recipe.join("Containerfile.fake").is_file());
    assert!(!stage.join("Containerfile.fake").exists());
    assert!(staged.iter().any(|(n, _)| n == "Containerfile"));
    assert!(staged.iter().any(|(n, _)| n == "entrypoint.sh"));

    // Unchanged files are not rewritten; a changed one is put back, a file
    // that is no source leaves the build folder.
    let entry = stage.join("entrypoint.sh");
    let file = stage.join("Containerfile");
    let (entry_ino, file_ino) = (ino(&entry), ino(&file));
    fs::write(&entry, "#!/bin/sh\nexit 1\n").unwrap();
    fs::write(stage.join("leftover.txt"), "old").unwrap();
    s.fake.expect(
        &build_argv(IMAGE_NEXT, &hash_arg, &label, &stage_s),
        ran(0, ""),
    );
    renew::image(&s.ctx, &lines).unwrap();
    assert_eq!(files_of(&stage), files_of(&recipe));
    assert_eq!(ino(&file), file_ino, "an unchanged file keeps its inode");
    assert_ne!(ino(&entry), entry_ino);
    s.fake.finish();

    // A failed build names podman's last lines; silence is no answer.
    s.fake.expect(
        &build_argv(IMAGE_NEXT, &hash_arg, &label, &stage_s),
        failed(
            1,
            "STEP 3/9: RUN pacman -Syu\nerror: failed to synchronize all databases\n",
        ),
    );
    let e = renew::image(&s.ctx, &lines).unwrap_err();
    assert_eq!(e.code, Code::Internal);
    assert!(e.detail.contains("failed to synchronize"), "{e}");
    s.fake.expect(
        &build_argv(IMAGE_NEXT, &hash_arg, &label, &stage_s),
        Outcome::NoAnswer,
    );
    assert_eq!(
        code(renew::image(&s.ctx, &lines).unwrap_err()),
        Code::NoAnswer
    );
    s.fake.finish();

    // A second build or prune at the same time is refused before it stages.
    let held = locks::file_lock(&s.data().join("setup/image.lock"), Duration::ZERO).unwrap();
    fs::write(&entry, "changed").unwrap();
    assert_eq!(code(renew::image(&s.ctx, &lines).unwrap_err()), Code::Busy);
    assert_eq!(fs::read(&entry).unwrap(), b"changed");
    drop(held);
    s.fake.finish();

    // An instance builds its own tag.
    let s = scene_of("dev");
    around_build(&s.fake);
    let stage_s = s.data().join("setup/image").to_string_lossy().into_owned();
    let label = format!("io.podstage.image={IMAGE_DEV}");
    s.fake.expect(
        &build_argv(&s.ctx.paths.next_image(), &hash_arg, &label, &stage_s),
        ran(0, ""),
    );
    renew::image(&s.ctx, &lines).unwrap();
    s.fake.finish();
}

/// Progress that notes, per line, whether the runner was still in the
/// call that produced it.
struct Seen {
    fake: Arc<FakeRun>,
    lines: Mutex<Vec<(String, bool)>>,
}

impl Progress for Seen {
    fn step(&self, line: &str) {
        let during = self.fake.in_call();
        self.lines.lock().unwrap().push((line.to_owned(), during));
    }
}

#[test]
fn test_build_reports_each_step_while_it_runs() {
    covers!("F-RUN-05", "F-SET-09");
    let s = scene();
    let stage_s = s.data().join("setup/image").to_string_lossy().into_owned();
    let hash_arg = format!("SRC_HASH={}", image::source_hash());
    let label = format!("io.podstage.image={IMAGE}");
    let argv = build_argv(IMAGE_NEXT, &hash_arg, &label, &stage_s);
    around_build(&s.fake);
    let seen = Seen {
        fake: s.fake.clone(),
        lines: Mutex::new(Vec::new()),
    };
    // podman's output on both streams: step lines between lines that are
    // none, a cache or commit line before the first step counts not.
    let out = "\
--> Using cache 0123abcd
COMMIT early
STEP 1/4: FROM docker.io/library/archlinux:latest
Trying to pull docker.io/library/archlinux:latest...
STEP 2/4: RUN   pacman -Syu \t --noconfirm
:: Synchronizing package databases...
--> Using cache 4f2a9c
STEP 3/4: COPY entrypoint.sh /usr/local/bin/
COMMITTED is no commit line
COMMIT localhost/podstage-session:latest
--> 9e8d7c6b5a4f
Successfully tagged localhost/podstage-session:latest
";
    let err = "STEP 9/x: no step\n  STEP 4/4:LABEL io.podstage.src-hash=abc  \nWARN[0000] noise\n";
    let answer = Outcome::Ran {
        status: 0,
        out: out.to_owned(),
        err: err.to_owned(),
        truncated: false,
    };
    s.fake.expect(&argv, answer);
    renew::image(&s.ctx, &seen).unwrap();
    let mut lines = seen.lines.lock().unwrap().clone();
    // How the stream host is built is said before podman starts.
    let (first, during) = lines.remove(0);
    assert!(first.contains("compiled here") && !during, "{first}");
    assert!(lines.iter().all(|(_, during)| *during), "{lines:?}");
    let lines: Vec<String> = lines.into_iter().map(|(l, _)| l).collect();
    assert_eq!(
        lines,
        [
            "STEP 1/4: FROM docker.io/library/archlinux:latest",
            "STEP 2/4: RUN pacman -Syu --noconfirm",
            "--> Using cache 4f2a9c",
            "STEP 3/4: COPY entrypoint.sh /usr/local/bin/",
            "COMMIT localhost/podstage-session:latest",
            "STEP 4/4: LABEL io.podstage.src-hash=abc",
        ]
    );
    s.fake.finish();

    // A failing build reported its steps up to the failure, and the error
    // names podman's last lines.
    let seen = Seen {
        fake: s.fake.clone(),
        lines: Mutex::new(Vec::new()),
    };
    let out = "STEP 1/4: FROM x\nSTEP 2/4: RUN false\nError: building at STEP \"RUN false\": exit status 1\n";
    s.fake.expect(&argv, ran(1, out));
    let e = renew::image(&s.ctx, &seen).unwrap_err();
    assert_eq!(e.code, Code::Internal);
    assert!(e.detail.contains("building at STEP"), "{e}");
    let lines: Vec<String> = seen
        .lines
        .lock()
        .unwrap()
        .iter()
        .skip(1)
        .map(|(l, _)| l.clone())
        .collect();
    assert_eq!(lines, ["STEP 1/4: FROM x", "STEP 2/4: RUN false"]);
    s.fake.finish();
}

#[test]
fn test_build_error_carries_the_last_lines_of_a_long_output() {
    covers!("F-RUN-05");
    let s = scene();
    let stage_s = s.data().join("setup/image").to_string_lossy().into_owned();
    let hash_arg = format!("SRC_HASH={}", image::source_hash());
    let label = format!("io.podstage.image={IMAGE}");
    let mut out: String = (0..20_000).map(|i| format!("noise line {i}\n")).collect();
    out.push_str(&format!("{}\n", "x".repeat(10_000)));
    out.push_str("Error: the last word\n");
    around_build(&s.fake);
    s.fake.expect(
        &build_argv(IMAGE_NEXT, &hash_arg, &label, &stage_s),
        ran(1, &out),
    );
    let e = renew::image(&s.ctx, &Lines(Mutex::new(Vec::new()))).unwrap_err();
    assert_eq!(e.code, Code::Internal);
    // The outcome kept the first bytes only; the tail comes from the lines.
    assert!(build_call(&s.fake).max_output < out.len());
    let lines: Vec<&str> = e.detail.lines().collect();
    assert_eq!(lines.len(), 13, "{}", e.detail);
    assert!(lines[0].ends_with("failed (exit 1):"), "{}", lines[0]);
    assert_eq!(lines[1], "noise line 19990");
    // A long line is cut to 200 characters, marked.
    assert_eq!(lines[11], format!("{}...", "x".repeat(200)));
    assert_eq!(lines[12], "Error: the last word");
    s.fake.finish();
}

#[test]
fn test_stage_refuses_a_link_in_place_of_its_folder() {
    let s = scene();
    let elsewhere = tempfile::tempdir().unwrap();
    fs::write(elsewhere.path().join("keep.txt"), "mine").unwrap();
    let names = |dir: &Path| -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    };
    let lines = Lines(Mutex::new(Vec::new()));

    // The stage folder as a link: nothing is written into or removed from
    // its target, and nothing is built.
    around_build(&s.fake);
    let setup = s.data().join("setup");
    fs::create_dir_all(&setup).unwrap();
    symlink(elsewhere.path(), setup.join("image")).unwrap();
    let e = renew::image(&s.ctx, &lines).unwrap_err();
    assert_eq!(e.code, Code::Internal);
    assert!(e.detail.contains("no folder"), "{e}");
    assert_eq!(names(elsewhere.path()), ["keep.txt"]);

    // A link in place of the bundle's folder, or of a folder inside it:
    // the same refusal, nothing reaches the target.
    fs::remove_file(setup.join("image")).unwrap();
    let nested = format!("{}/vendor", image::BUNDLE_DIR);
    for inner in [image::BUNDLE_DIR, nested.as_str()] {
        let stage = setup.join("image");
        let _ = fs::remove_dir_all(&stage);
        let link = stage.join(inner);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(elsewhere.path(), &link).unwrap();
        let e = renew::image(&s.ctx, &lines).unwrap_err();
        assert_eq!(e.code, Code::Internal, "{inner}");
        assert!(e.detail.contains("no folder"), "{inner}: {e}");
        assert_eq!(names(elsewhere.path()), ["keep.txt"], "{inner}");
    }
    fs::remove_dir_all(setup.join("image")).unwrap();

    // `data_dir/setup` as a link: not even the lock file lands there.
    fs::remove_dir_all(&setup).unwrap();
    symlink(elsewhere.path(), &setup).unwrap();
    assert_eq!(
        code(renew::image(&s.ctx, &lines).unwrap_err()),
        Code::Internal
    );
    assert_eq!(code(image::prune(&s.ctx).unwrap_err()), Code::Internal);
    assert_eq!(names(elsewhere.path()), ["keep.txt"]);
    assert_eq!(
        fs::read(elsewhere.path().join("keep.txt")).unwrap(),
        b"mine"
    );
    s.fake.finish();
}
