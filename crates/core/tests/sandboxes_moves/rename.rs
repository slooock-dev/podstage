//! Renames and the copy across file systems.

use super::*;

#[test]
fn test_a_rename_failed_at_any_step_is_undone_or_finished_by_the_config() {
    covers!("R-SBX-02", "R-SBX-03");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    let homes = w.homes();
    put(&homes.join("stream-a/f"), "a");
    let store = |home: &Path| overlay::root(&w.ctx, home).join("slot/upper/u");
    put(&store(&homes.join("stream-a")), "u");
    put(&w.data().join("saves/stream-a/example-game/s.sav"), "save");
    let look = || {
        (
            tree(&homes),
            tree(&w.data().join("overlays")),
            tree(&w.data().join("saves")),
            w.file_text(),
        )
    };
    let mut before = look();
    let mut finished = 0;
    for n in 1.. {
        failpoint::arm(n);
        w.idle();
        let got = sandbox::rename(&w.ctx, &sid("stream-a"), &sid("stream-c"));
        let fired = !failpoint::pending();
        failpoint::disarm();
        match got {
            Err(e) => {
                assert!(records(&w).is_empty(), "step {n}: {:?}", records(&w));
                assert!(fired, "step {n}: {e}");
                assert_eq!(e.code, Code::MoveFailed, "step {n}: {e}");
                assert!(look() == before, "step {n}: not undone whole");
            }
            Ok(entry) => {
                // The config names stream-c: every folder stands under it.
                assert_eq!(entry.name, sid("stream-c"), "step {n}");
                assert_eq!(w.cfg().sandboxes[0].name, sid("stream-c"), "step {n}");
                assert!(!homes.join("stream-a").exists(), "step {n}");
                assert!(homes.join("stream-c/f").exists(), "step {n}");
                assert!(store(&homes.join("stream-c")).exists(), "step {n}");
                let save = w.data().join("saves/stream-c/example-game/s.sav");
                assert!(save.exists(), "step {n}");
                if !fired {
                    assert!(records(&w).is_empty(), "step {n}: {:?}", records(&w));
                    break;
                }
                // The failure came after the config's rename: the record
                // stays until the next operation on the sandbox finishes
                // it. Renamed back for the next step.
                assert_eq!(records(&w), ["rename-stream-a.json"], "step {n}");
                finished += 1;
                w.idle();
                sandbox::rename(&w.ctx, &sid("stream-c"), &sid("stream-a")).unwrap();
                // The file is written in full now; the folders are as before.
                let now = look();
                assert!(
                    now.0 == before.0 && now.1 == before.1 && now.2 == before.2,
                    "step {n}"
                );
                assert_eq!(w.cfg().sandboxes[0].name, sid("stream-a"), "step {n}");
                before.3 = now.3;
            }
        }
    }
    assert_eq!(
        finished, 1,
        "only the config's folder sync follows its rename"
    );
    w.fake.finish();
}

#[test]
fn test_a_config_unreadable_after_a_failed_write_keeps_the_move_record() {
    covers!("R-SBX-02");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    let homes = w.homes();
    put(&homes.join("stream-a/f"), "a");
    let config = w.ctx.paths.config_file();
    // Step 1 moves the HOME; 2 to 5 write the config up to its rename, 6
    // syncs its folder and fails. Then the config cannot be read.
    let hooked = config.clone();
    failpoint::set_hook(move |name, _| {
        if name == "move conclude" {
            fs::set_permissions(&hooked, Permissions::from_mode(0o000)).unwrap();
        }
    });
    failpoint::arm(6);
    w.idle();
    let e = sandbox::rename(&w.ctx, &sid("stream-a"), &sid("stream-c")).unwrap_err();
    assert!(!failpoint::pending());
    failpoint::disarm();
    assert_eq!(e.code, Code::MoveUnfinished, "{e}");
    // Nothing is undone and the record stays: which place holds is not
    // known.
    assert!(homes.join("stream-c/f").exists() && !homes.join("stream-a").exists());
    assert_eq!(records(&w), ["rename-stream-a.json"]);
    // Readable again, the config names stream-c: the rename run again
    // finishes the record.
    fs::set_permissions(&config, Permissions::from_mode(0o600)).unwrap();
    assert_eq!(w.cfg().sandboxes[0].name, sid("stream-c"));
    sandbox::rename(&w.ctx, &sid("stream-c"), &sid("stream-c")).unwrap();
    assert!(records(&w).is_empty(), "{:?}", records(&w));
    assert!(homes.join("stream-c/f").exists());
    w.fake.finish();
}

#[test]
fn test_cross_device_move_syncs_the_copy_before_the_source_goes() {
    covers!("R-CFG-15");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    let home = w.homes().join("stream-a");
    put(&home.join("f"), "a");
    let target = target_of(&w);
    let copy = target.join("stream-a");
    // The sync fails (the step right after the copy): the copy goes, the
    // source and the config stay.
    let file = w.file_text();
    w.idle();
    script_cp(
        &w,
        &home,
        &copy,
        ran(0, ""),
        AfterCp::Then(1, io::ErrorKind::Other),
    );
    failpoint::arm_as(1, io::ErrorKind::CrossesDevices);
    let e = sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap_err();
    failpoint::disarm();
    assert_eq!(e.code, Code::MoveFailed, "{e}");
    assert!(
        e.detail.contains("the copy cannot be written to disk"),
        "{e}"
    );
    assert_eq!(fs::read_to_string(home.join("f")).unwrap(), "a");
    assert!(!copy.exists() && !w.root.join("srv").exists());
    assert_eq!(w.file_text(), file);
    w.fake.finish();
    // On success the copy is synced while its source is still there.
    let synced = std::rc::Rc::new(std::cell::Cell::new(0));
    let (seen, source) = (synced.clone(), home.clone());
    failpoint::set_hook(move |name, path| {
        if name == "copy sync" {
            assert!(source.join("f").exists(), "the source went before the sync");
            assert!(path.join("f").exists(), "the sync comes after the copy");
            seen.set(seen.get() + 1);
        }
    });
    w.idle();
    script_cp(
        &w,
        &home,
        &copy,
        ran(0, ""),
        AfterCp::Then(0, io::ErrorKind::Other),
    );
    failpoint::arm_as(1, io::ErrorKind::CrossesDevices);
    let moved = sandbox::move_root(&w.ctx, &target, &Lines::default());
    failpoint::disarm();
    assert_eq!(moved.unwrap(), target);
    assert_eq!(synced.get(), 1);
    assert!(!home.exists());
    assert_eq!(fs::read_to_string(copy.join("f")).unwrap(), "a");
    w.fake.finish();
}
