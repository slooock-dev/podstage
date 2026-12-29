//! A switch killed at any write step: the same switch run again through
//! the entry every surface calls finishes it, from the journal or from the
//! start, never a third state, and every prefix is still somewhere (S, its
//! own place or a listed backup).

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use podstage_core::config::PrefixMode;
use podstage_core::fsx::failpoint;
use podstage_proto::Code;
use podstage_proto::api::PrefixReport;
use podstage_testkit::covers;

use crate::support::*;

#[derive(Clone, Copy, Debug)]
enum Op {
    /// to_shared from stream-a, the rename on one file system.
    Rename,
    /// to_shared from stream-a, copied: every folder a device of its own.
    Copy,
    /// to_shared whose rename crosses file systems at run time.
    CrossesDevices,
    /// detach from the desktop's prefix.
    Detach,
    /// to_parallel with stream-b's backup set aside.
    ToParallel,
}

fn desktop_folder(f: &Fix) -> PathBuf {
    f.root().join("desktop/compatdata/4242")
}

fn setup(op: Op) -> Fix {
    match op {
        Op::Detach => {
            let f = fix("");
            let d = desktop_folder(&f);
            f.write_config(&format!(
                "\n[[game]]\nid = \"example-game\"\nname = \"Example Game\"\nkind = \"proton\"\n\
                 target = \"/srv/games/example/Example.exe\"\ncompat_tool = \"GE-Proton9-20\"\n\
                 prefix_mode = \"desktop\"\nprefix_path = \"{}\"\ndesktop_appid = 4242\n",
                d.display()
            ));
            make_prefix(&d, "the desktop's");
            put(&d.join("pfx/drive_c/user.reg"), "user");
            read_only(&d.join("pfx/drive_c/locked"));
            f
        }
        _ => {
            let f = fix(EXAMPLE);
            make_prefix(&f.p("stream-a", "example-game"), "from stream-a");
            put(
                &f.p("stream-a", "example-game").join("pfx/drive_c/user.reg"),
                "user",
            );
            read_only(&f.p("stream-a", "example-game").join("pfx/drive_c/locked"));
            make_prefix(&f.p("stream-b", "example-game"), "from stream-b");
            age(&f.p("stream-b", "example-game"));
            if let Op::ToParallel = op {
                to_shared_of(&f, "example-game").unwrap();
            }
            f
        }
    }
}

/// A folder without owner write, a file inside: a copy that makes it with
/// its mode before its entries fails, a partial that holds it is removed.
fn read_only(dir: &std::path::Path) {
    put(&dir.join("inside.txt"), "kept");
    fs::set_permissions(dir, fs::Permissions::from_mode(0o555)).unwrap();
}

/// Every folder below the world's root writable again, so it can be
/// removed.
fn writable(dir: &std::path::Path) {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return;
    };
    if meta.is_dir() {
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o755));
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            writable(&e.path());
        }
    }
}

fn run(op: Op, f: &Fix) -> podstage_core::error::Result<PrefixReport> {
    match op {
        Op::Rename | Op::Copy | Op::CrossesDevices => to_shared_of(f, "example-game"),
        Op::Detach => detach_of(f, "example-game"),
        Op::ToParallel => to_parallel_of(f, "example-game", true),
    }
}

/// Every place a prefix may be after any step; the markers found there.
fn markers(f: &Fix) -> Vec<String> {
    let mut out = Vec::new();
    let mut places = vec![f.s("example-game")];
    for sid in ["stream-a", "stream-b"] {
        let p = f.p(sid, "example-game");
        let parent = p.parent().unwrap().to_path_buf();
        for e in fs::read_dir(&parent).unwrap().flatten() {
            places.push(e.path());
        }
    }
    for e in fs::read_dir(f.game_dir("example-game"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with("prefix.replaced-") {
            places.push(e.path());
        }
    }
    for p in places {
        if let Some(m) = marker(&p) {
            out.push(m);
        }
    }
    out.sort();
    out
}

fn finished(op: Op, f: &Fix) -> bool {
    let j = fs::read_to_string(f.game_dir("example-game").join("switch.json")).ok();
    let done = j.is_some_and(|t| t.contains("\"step\": \"done\""));
    let mode = f.mode("example-game");
    match op {
        Op::ToParallel => done && mode == PrefixMode::Parallel,
        _ => done && mode == PrefixMode::Shared && marker(&f.s("example-game")).is_some(),
    }
}

fn arm(op: Op, n: u32) {
    match op {
        Op::Copy => {
            failpoint::split_devices();
            failpoint::arm(n);
        }
        Op::CrossesDevices => failpoint::arm_as(n, io::ErrorKind::CrossesDevices),
        _ => failpoint::arm(n),
    }
}

#[test]
fn test_interrupted_switch_is_finished_by_the_rerun() {
    covers!("R-PFX-02", "R-PFX-03", "F-SAV-10", "R-PFX-01");
    for op in [
        Op::Rename,
        Op::Copy,
        Op::CrossesDevices,
        Op::Detach,
        Op::ToParallel,
    ] {
        let reference = setup(op);
        let want = markers(&reference);
        writable(&reference.root());
        drop(reference);
        let mut n = 1;
        loop {
            let f = setup(op);
            arm(op, n);
            let first = run(op, &f);
            let fired = !failpoint::pending();
            failpoint::disarm();
            if !fired {
                let done = finished(op, &f);
                writable(&f.root());
                first.unwrap_or_else(|e| panic!("{op:?}: {e:?}"));
                assert!(done, "{op:?} without a failure did not finish");
                break;
            }
            // The same switch again: then the state is one of the two.
            if let Op::Copy = op {
                failpoint::split_devices();
            }
            let before = finished(op, &f);
            let again = run(op, &f);
            failpoint::disarm();
            let fin = finished(op, &f);
            // The rerun finishes: a switch that stopped is resumed
            // from its journal, one refused before it began runs whole.
            // Only a first run that got as far as the done journal (its
            // folder sync failed past the rename) refuses the rerun.
            let rerun_ok = match &again {
                Ok(_) => true,
                Err(e) => before && matches!(e.code, Code::NotSwitchable | Code::NotInPlace),
            };
            assert!(
                fin && rerun_ok,
                "{op:?} failing at step {n}: the rerun did not finish ({first:?}, {again:?}): {}",
                fs::read_to_string(f.game_dir("example-game").join("switch.json"))
                    .unwrap_or_default()
            );
            if fin && !matches!(op, Op::ToParallel) {
                let inside = f.s("example-game").join("pfx/drive_c/locked/inside.txt");
                assert_eq!(
                    fs::read_to_string(inside).ok().as_deref(),
                    Some("kept"),
                    "{op:?} at {n}"
                );
            }
            let fresh = f.game("example-game");
            assert_eq!(
                podstage_core::prefix::left_out(&f.ctx(), &fresh),
                None,
                "{op:?} at {n}: {again:?}"
            );
            assert!(
                !exists(&f.game_dir("example-game").join("prefix.partial")),
                "{op:?} at {n}"
            );
            let partials: Vec<_> = fs::read_dir(f.game_dir("example-game"))
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().contains(".partial"))
                .collect();
            assert!(partials.is_empty(), "{op:?} at {n}: {partials:?}");
            let got = markers(&f);
            let mut expect = want.clone();
            match op {
                Op::Detach => {
                    assert_eq!(
                        marker(&desktop_folder(&f)).as_deref(),
                        Some("the desktop's")
                    );
                    if fin {
                        expect.push("the desktop's".to_owned());
                    }
                }
                // A copy keeps its source as a listed backup.
                Op::Copy | Op::CrossesDevices if got.len() > want.len() => {
                    expect.push("from stream-a".to_owned());
                    expect.sort();
                    assert!(
                        fin,
                        "{op:?} at step {n}: a copy beside an unfinished change"
                    );
                }
                _ => {}
            }
            assert_eq!(
                got, expect,
                "{op:?} at step {n}: a prefix is lost or doubled"
            );
            writable(&f.root());
            n += 1;
            assert!(n < 400, "{op:?}: the failure never went past the last step");
        }
        assert!(n > 4, "{op:?}: only {n} write steps");
        eprintln!("{op:?}: a failure at each of {} write steps", n - 1);
    }
}
