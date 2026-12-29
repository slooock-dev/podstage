//! Moves of the sandboxes root.

use super::*;

#[test]
fn test_a_root_move_moves_only_the_derived_homes() {
    covers!("R-CFG-15");
    let (w, target) = crowded();
    let before = others(&w);
    assert_eq!(before.len(), 7, "{before:?}");
    w.idle();
    let lines = Lines::default();
    assert_eq!(sandbox::move_root(&w.ctx, &target, &lines).unwrap(), target);
    assert_moved(&w, &target);
    assert_eq!(others(&w), before);
    let lines = lines.0.lock().unwrap();
    let stay = format!("4 other entries stay in {}", w.homes().display());
    assert!(lines.contains(&stay), "{lines:?}");
    w.fake.finish();

    // Moved back, the old root is empty once the others are gone: it goes.
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    put(&w.homes().join("stream-a/f"), "a");
    w.idle();
    sandbox::move_root(&w.ctx, &target_of(&w), &Lines::default()).unwrap();
    assert!(!w.homes().exists());
    assert!(target_of(&w).join("stream-a/f").exists());
    w.fake.finish();
}

#[test]
fn test_a_root_move_across_file_systems_copies_only_the_derived_homes() {
    covers!("R-CFG-15");
    let (w, target) = crowded();
    let before = others(&w);
    w.idle();
    // stream-a's rename crosses devices. Its copy arms the same for the
    // rename of folder-b, which comes after two steps: the sync of the
    // copy and stream-a's overlay storage move.
    script_cp(
        &w,
        &w.homes().join("stream-a"),
        &target.join("stream-a"),
        ran(0, ""),
        AfterCp::Then(3, io::ErrorKind::CrossesDevices),
    );
    script_cp(
        &w,
        &w.homes().join("folder-b"),
        &target.join("folder-b"),
        ran(0, ""),
        AfterCp::Then(0, io::ErrorKind::Other),
    );
    failpoint::arm_as(1, io::ErrorKind::CrossesDevices);
    let lines = Lines::default();
    let moved = sandbox::move_root(&w.ctx, &target, &lines);
    failpoint::disarm();
    assert_eq!(moved.unwrap(), target);
    // The copies hold the HOMEs, their sources went at the commit, and
    // nothing else of the old root was copied or removed.
    assert_moved(&w, &target);
    assert_eq!(others(&w), before);
    let lines = lines.0.lock().unwrap();
    let copies = lines.iter().filter(|l| l.starts_with("copying ")).count();
    assert_eq!(copies, 2, "{lines:?}");
    w.fake.finish();
}

#[test]
fn test_a_failed_root_move_leaves_the_old_root_as_it_was() {
    covers!("R-CFG-15", "T-CFG-09");
    let (w, target) = crowded();
    let before = state(&w, &target);
    let file = w.file_text();
    let unchanged = |why: &str| {
        assert_eq!(state(&w, &target), before, "{why}");
        assert_eq!(w.file_text(), file, "{why}");
        // The new root and the folder above it, created for the move, go.
        assert!(!w.root.join("srv").exists(), "{why}");
    };

    // One file system: step 1 moves stream-a, 2 its overlay storage, 3
    // folder-b; 4 to 7 are the config write up to its rename (temp file,
    // write, sync, rename). Step 8, the sync of the config's folder, is
    // past the rename: last in this test.
    for n in 1..=7 {
        failpoint::arm(n);
        w.idle();
        let e = sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap_err();
        failpoint::disarm();
        assert_eq!(e.code, Code::MoveFailed, "step {n}: {e}");
        unchanged(&format!("step {n}"));
    }

    // Across file systems: both HOMEs are copied and synced, then the
    // config write fails. The copies go; the sources were never touched.
    w.idle();
    script_cp(
        &w,
        &w.homes().join("stream-a"),
        &target.join("stream-a"),
        ran(0, ""),
        AfterCp::Then(3, io::ErrorKind::CrossesDevices),
    );
    script_cp(
        &w,
        &w.homes().join("folder-b"),
        &target.join("folder-b"),
        ran(0, ""),
        AfterCp::Then(2, io::ErrorKind::Other),
    );
    failpoint::arm_as(1, io::ErrorKind::CrossesDevices);
    let e = sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap_err();
    failpoint::disarm();
    assert_eq!(e.code, Code::MoveFailed, "{e}");
    unchanged("after the copies");

    // A cp that fails leaves nothing at the new root either.
    w.idle();
    script_cp(
        &w,
        &w.homes().join("stream-a"),
        &target.join("stream-a"),
        failed(1, "cp: no space left"),
        AfterCp::Partial,
    );
    failpoint::arm_as(1, io::ErrorKind::CrossesDevices);
    let e = sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap_err();
    failpoint::disarm();
    assert_eq!(e.code, Code::MoveFailed, "{e}");
    assert!(e.detail.contains("cp exited 1: cp: no space left"), "{e}");
    unchanged("a failed cp");

    // A failure at the sync of the config's folder: the config already
    // names the new root, so the move holds, not undone. Its record stays
    // until the next root move: an old config that comes back after a
    // crash still meets it.
    w.idle();
    failpoint::arm(8);
    let moved = sandbox::move_root(&w.ctx, &target, &Lines::default());
    assert!(!failpoint::pending(), "step 8 is past the move");
    failpoint::disarm();
    assert_eq!(moved.unwrap(), target);
    assert_moved(&w, &target);
    assert_eq!(records(&w), ["root.json"]);
    w.idle();
    assert_eq!(
        sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap(),
        target
    );
    assert_moved(&w, &target);
    assert!(records(&w).is_empty(), "{:?}", records(&w));
    w.fake.finish();
}

#[test]
fn test_a_config_sync_failure_keeps_the_copy_sources_until_the_next_root_move() {
    covers!("R-CFG-15", "T-CFG-09");
    let (w, target) = crowded();
    let old = |name: &str| w.homes().join(name);
    // Across file systems: both HOMEs are copied and synced; the config
    // write then fails at its sixth step, the sync of its folder, after
    // its rename.
    w.idle();
    script_cp(
        &w,
        &old("stream-a"),
        &target.join("stream-a"),
        ran(0, ""),
        AfterCp::Then(3, io::ErrorKind::CrossesDevices),
    );
    script_cp(
        &w,
        &old("folder-b"),
        &target.join("folder-b"),
        ran(0, ""),
        AfterCp::Then(6, io::ErrorKind::Other),
    );
    failpoint::arm_as(1, io::ErrorKind::CrossesDevices);
    let moved = sandbox::move_root(&w.ctx, &target, &Lines::default());
    assert!(!failpoint::pending(), "the config's folder sync failed");
    failpoint::disarm();
    // The config names the new root and the move answers so; the record
    // and both sources stay, so no undo can remove the only complete copy.
    assert_eq!(moved.unwrap(), target);
    assert_eq!(w.cfg().app.sandbox_root, target.to_str().unwrap());
    assert_eq!(records(&w), ["root.json"]);
    for name in ["stream-a", "folder-b"] {
        assert!(old(name).join("f").exists(), "{name}: source gone");
        assert!(target.join(name).join("f").exists(), "{name}: copy gone");
    }
    w.fake.finish();
    // The next root move finishes it: the sources go, then the record.
    w.idle();
    assert_eq!(
        sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap(),
        target
    );
    assert_moved(&w, &target);
    assert!(records(&w).is_empty(), "{:?}", records(&w));
    w.fake.finish();
}

#[test]
fn test_a_root_move_refuses_homes_it_must_not_move_or_place() {
    covers!("R-CFG-15");
    let w = world();
    let homes = w.homes();
    let target = target_of(&w);
    put(&homes.join("stream-a/inner/f"), "a");
    let path = |p: PathBuf| p.to_str().unwrap().to_owned();
    // stream-a's new HOME would be stream-b's HOME (not created yet), or
    // its folder holds stream-b's HOME, which a move would take along.
    for pinned in [
        path(target.join("stream-a")),
        path(homes.join("stream-a/inner")),
    ] {
        w.sandboxes(&[("stream-a", 47989, ""), ("stream-b", 48289, &pinned)]);
        let (before, file) = (tree(&homes), w.file_text());
        w.idle();
        let e = sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap_err();
        assert_eq!(fields(&e), ["path"], "{pinned}: {e}");
        assert!(e.detail.contains("HOME of sandbox stream-b"), "{e}");
        assert_eq!(tree(&homes), before);
        assert_eq!(w.file_text(), file);
        assert!(!target.exists());
    }
    // A HOME that is a mount point: a copy would take the whole drive.
    w.sandboxes(&[("stream-a", 47989, "")]);
    failpoint::device(&homes.join("stream-a"), u64::MAX);
    w.idle();
    let e = sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap_err();
    failpoint::disarm();
    assert_eq!(fields(&e), ["path"], "{e}");
    assert!(e.detail.contains("mount point"), "{e}");
    assert!(homes.join("stream-a/inner/f").exists() && !target.exists());
    // A HOME whose folder is a link: moved by hand, a relative one would
    // point elsewhere. Refused before stream-a's real folder moves.
    put(&w.root.join("srv/real-e/f"), "e");
    symlink("../../srv/real-e", homes.join("stream-e")).unwrap();
    w.sandboxes(&[("stream-a", 47989, ""), ("stream-e", 48289, "")]);
    w.idle();
    let e = sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap_err();
    assert_eq!(fields(&e), ["path"], "{e}");
    assert!(
        e.detail
            .contains("the folder of sandbox stream-e is a link: move it by hand"),
        "{e}"
    );
    assert!(homes.join("stream-a/inner/f").exists() && !target.exists());
    assert_eq!(fs::read_to_string(homes.join("stream-e/f")).unwrap(), "e");
    w.fake.finish();
}

#[test]
fn test_a_root_at_a_desktop_steam_folder_is_refused() {
    covers!("R-CFG-15", "R-SET-10");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    put(&w.homes().join("stream-a/f"), "a");
    let drive = w.root.join("drive");
    let library = drive.join("library");
    fs::create_dir_all(&library).unwrap();
    w.desktop_steam(&[&library]);
    let file = w.file_text();
    // A new root that holds the library, is it, or lies in it.
    for new in [drive.clone(), library.clone(), library.join("sandboxes")] {
        w.idle();
        let e = sandbox::move_root(&w.ctx, &new, &Lines::default()).unwrap_err();
        assert_eq!(
            (e.code, fields(&e)),
            (Code::Invalid, vec!["path".to_owned()]),
            "{}: {e}",
            new.display()
        );
    }
    assert_eq!(w.file_text(), file);
    assert!(w.homes().join("stream-a/f").exists());

    // An old root that holds it, set by hand: its sandboxes stay.
    w.config(&format!(
        "[app]\nsandbox_root = {:?}\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n",
        drive.to_str().unwrap()
    ));
    put(&drive.join("stream-a/f"), "a");
    w.idle();
    let e = sandbox::move_root(&w.ctx, &target_of(&w), &Lines::default()).unwrap_err();
    assert_eq!(fields(&e), ["path"], "{e}");
    assert!(drive.join("stream-a/f").exists() && !w.root.join("srv").exists());

    // A list that cannot be read refuses with the read's code.
    w.sandboxes(&[("stream-a", 47989, "")]);
    put(
        &w.user()
            .join(".local/share/Steam/steamapps/libraryfolders.vdf"),
        "\"libraryfolders\" {",
    );
    w.idle();
    let e = sandbox::move_root(&w.ctx, &target_of(&w), &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");
    assert!(
        e.detail.contains("library list (libraryfolders.vdf)"),
        "{e}"
    );
    assert!(w.homes().join("stream-a/f").exists() && !w.root.join("srv").exists());
    w.fake.finish();
}

#[test]
fn test_overlay_storage_under_the_new_key_refuses_the_move() {
    covers!("R-CFG-15", "R-SBX-02");
    // A rename: storage under the new HOME's key belongs to no sandbox.
    let w = world();
    let homes = w.homes();
    w.sandboxes(&[("stream-a", 47989, "")]);
    put(&homes.join("stream-a/f"), "a");
    put(
        &overlay::root(&w.ctx, &homes.join("stream-a")).join("slot/upper/u"),
        "mine",
    );
    put(
        &overlay::root(&w.ctx, &homes.join("stream-c")).join("slot/upper/u"),
        "nobody's",
    );
    let before = (
        tree(&homes),
        tree(&w.data().join("overlays")),
        w.file_text(),
    );
    w.idle();
    let e = sandbox::rename(&w.ctx, &sid("stream-a"), &sid("stream-c")).unwrap_err();
    assert_eq!(e.code, Code::MoveFailed, "{e}");
    assert!(e.detail.contains("exists already"), "{e}");
    let after = (
        tree(&homes),
        tree(&w.data().join("overlays")),
        w.file_text(),
    );
    assert_eq!(after, before, "the rename was not undone whole");
    w.fake.finish();

    // A root move: the same, every HOME back at the old root.
    let (w, target) = crowded();
    put(
        &overlay::root(&w.ctx, &target.join("stream-a")).join("slot/upper/u"),
        "nobody's",
    );
    let before = (
        tree(&w.homes()),
        tree(&w.data().join("overlays")),
        w.file_text(),
    );
    w.idle();
    let e = sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::MoveFailed, "{e}");
    let after = (
        tree(&w.homes()),
        tree(&w.data().join("overlays")),
        w.file_text(),
    );
    assert_eq!(after, before, "the root move was not undone whole");
    w.fake.finish();
}

#[test]
fn test_a_new_root_with_entries_keeps_them() {
    covers!("R-CFG-15");
    let (w, target) = crowded();
    put(&target.join("theirs/file"), "t");
    put(&target.join("notes.txt"), "n");
    let kept = tree(&target);
    // Undone: the new root keeps its entries, nothing of the move stays.
    failpoint::arm(3);
    w.idle();
    let e = sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap_err();
    failpoint::disarm();
    assert_eq!(e.code, Code::MoveFailed, "{e}");
    assert_eq!(tree(&target), kept);
    // Done: the HOMEs join them.
    w.idle();
    sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap();
    assert_moved_beside(
        &w,
        &target,
        &["folder-b", "notes.txt", "stream-a", "theirs"],
    );
    let mut now = tree(&target);
    now.retain(|p, _| p.starts_with("theirs") || p.starts_with("notes.txt"));
    assert_eq!(now, kept);
    w.fake.finish();
}

/// The entries of `target` after a move into a root that held some.
fn assert_moved_beside(w: &World, target: &Path, names: &[&str]) {
    let mut got: Vec<String> = fs::read_dir(target)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    got.sort();
    assert_eq!(got, names);
    assert_eq!(fs::read_to_string(target.join("stream-a/f")).unwrap(), "a");
    assert_eq!(w.cfg().app.sandbox_root, target.to_str().unwrap());
}
