//! A disk that takes nothing for long, full or read-only after an error,
//! while podstage changes its version. Somewhere a version runs all the
//! time, and the change is over as soon as the disk takes something again.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use podstage_core::auth::rights::Grant;
use podstage_core::auth::{devices, invite};
use podstage_core::config;
use podstage_core::fsx::failpoint::{self, Fails};
use podstage_core::setup::selfupdate::Failure;
use podstage_core::setup::unit;
use podstage_proto::api::DeviceRight;
use podstage_testkit::covers;

use super::scene::{OWN, Scene, failed};
use super::{CHANGES, Change};

fn program(step: &str) -> bool {
    step.starts_with("systemctl") || step.starts_with("systemd-run") || step.starts_with("run ")
}

/// The drop-in lies in memory, not on the disk.
fn in_memory(step: &str) -> bool {
    step == "remove drop-in"
}

/// Names can still go and change, nothing can be written.
fn full(step: &str) -> bool {
    !program(step) && !in_memory(step) && !matches!(step, "remove" | "rename" | "rmdir")
}

fn read_only(step: &str) -> bool {
    !program(step) && !in_memory(step)
}

/// How a change under way goes on.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Then {
    /// There is room again.
    Room,
    /// The power goes before.
    Cut,
}

/// The disk stops taking anything at every single step of the watcher.
#[test]
fn test_a_disk_that_takes_nothing_leaves_a_version_that_runs() {
    covers!("F-UPD-06");
    for change in CHANGES {
        for (disk, fails) in [("full", full as Fails), ("read-only", read_only)] {
            for then in [Then::Room, Then::Cut] {
                let steps = (1..)
                    .take_while(|n| walk(change, *n, fails, then, disk))
                    .count();
                assert!(steps > 15, "{change:?} {disk}: only {steps} steps");
            }
        }
    }
}

/// False when the watcher has fewer than `n` steps.
fn walk(change: Change, n: u32, fails: Fails, then: Then, disk: &str) -> bool {
    let (s, other) = change.scene();
    let stores = s.stores();
    change.press(&s);
    failpoint::stays(n, fails);
    let mut watcher = s.watcher();
    let _ = watcher.go(&|| s.asked());
    if failpoint::pending() {
        failpoint::disarm();
        return false;
    }
    let what = format!("{change:?}, the disk {disk} from step {n} on");
    let whole = |s: &Scene| {
        let runs = s.runs().unwrap_or_else(|| panic!("{what}: nothing runs"));
        let good = runs == s.own() || change.works() && runs == other;
        assert!(good, "{what}: {} runs", runs.display());
        for file in [runs, s.named()] {
            assert!(file.is_file(), "{what}: {} is gone", file.display());
        }
        // The program the watcher is: killed now, its unit starts it again.
        let over = s.record()["run"].is_null();
        assert!(over || s.own().is_file(), "{what}: no file for the watcher");
    };
    whole(&s);
    // It tries again, and does not start the service every time.
    let starts = s.pc().starts.len();
    for _ in 0..3 {
        let _ = watcher.go(&|| s.asked());
        whole(&s);
    }
    assert_eq!(s.pc().starts.len(), starts, "{what}: starts on and on");
    match then {
        Then::Room => {
            failpoint::disarm();
            watcher
                .go(&|| s.asked())
                .unwrap_or_else(|e| panic!("{what}: {e}"));
        }
        Then::Cut => {
            drop(watcher);
            s.power_back();
            whole(&s);
            failpoint::disarm();
            s.power_back();
        }
    }
    whole(&s);
    assert_eq!(s.stores(), stores, "{what}");
    if s.runs() == Some(s.own()) {
        change.undone(&s, &what);
        assert!(failed(&s).is_some(), "{what}: nothing is said");
    } else {
        change.done(&s, &other, &what);
    }
    true
}

fn mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// A full disk says nothing about the version, which may be tried again.
#[test]
fn test_a_full_disk_before_the_copies_keeps_the_version() {
    covers!("F-UPD-06");
    let s = Scene::new();
    s.install().unwrap();
    let state = s.ctx.paths.state_dir();
    mode(&state, 0o555);
    let mut watcher = s.watcher();
    for _ in 0..5 {
        let _ = watcher.go(&|| s.asked());
        assert_eq!(s.runs(), Some(s.own()));
    }
    assert_eq!(s.pc().starts, [s.own()], "one start is enough");
    mode(&state, 0o755);
    watcher.go(&|| s.asked()).unwrap();
    s.untouched("after the full disk");
    let why = Failure::Interrupted.sentence();
    assert_eq!(failed(&s).map(|f| f.1).as_deref(), Some(why));
    assert!(why.contains("settings and devices"), "{why}");
    assert!(s.check().install, "may be tried again");
}

/// The disk fills up while the new version is on trial. What the person
/// does in the weeks after it is not undone by the next start of the PC: a
/// device signed out stays signed out.
#[test]
fn test_a_full_disk_on_trial_does_not_bring_old_devices_back_later() {
    covers!("F-UPD-06");
    let s = Scene::new();
    let code = invite::create(&s.ctx, None, Grant::of(DeviceRight::Play)).unwrap();
    let token = invite::redeem(&s.ctx, code.code.as_str(), "lost phone").unwrap();
    s.install().unwrap();
    let state = s.ctx.paths.state_dir();
    let units = unit::path(&s.ctx.paths).unwrap();
    let units = units.parent().unwrap();
    let mut watcher = s.watcher();
    for _ in 0..5 {
        let _ = watcher.go(&|| {
            if s.runs() == Some(s.new_file()) {
                mode(&state, 0o555);
                mode(units, 0o555);
            }
            s.asked()
        });
        assert!(s.runs().is_some_and(|f| f.is_file()));
    }
    mode(&state, 0o755);
    mode(units, 0o755);
    watcher.go(&|| s.asked()).unwrap();
    drop(watcher);
    devices::revoke_by_id_or_name(&s.ctx, "lost phone").unwrap();
    config::update(&s.ctx, |c| {
        c.host.name = Some("renamed since".to_owned());
        Ok(())
    })
    .unwrap();
    assert_eq!(s.power_back(), OWN);
    let known = devices::verify(&s.ctx, token.as_str()).unwrap();
    assert!(known.is_none(), "the signed-out device is back");
    assert!(s.stores().0.contains("renamed since"), "{}", s.stores().0);
}

/// The new version wrote settings of its own, and there is no room to put
/// the old ones back: the version before runs on those until there is.
#[test]
fn test_settings_that_cannot_be_put_back_are_put_back_later() {
    covers!("F-UPD-06");
    let change = Change::Update { works: false };
    let (s, _) = change.scene();
    let before = s.stores();
    s.install().unwrap();
    let config = s.ctx.paths.config_file();
    let folder = config.parent().unwrap();
    let mut watcher = s.watcher();
    for _ in 0..4 {
        let _ = watcher.go(&|| {
            if s.runs() == Some(s.new_file()) && s.stores() == before {
                fs::write(&config, "schema = 99\n").unwrap();
                mode(folder, 0o555);
            }
            None
        });
        assert_eq!(s.runs(), Some(s.own()));
    }
    assert_eq!(s.pc().starts, [s.new_file(), s.own()]);
    assert_eq!(s.stores().0, "schema = 99\n");
    mode(folder, 0o755);
    watcher.go(&|| s.asked()).unwrap();
    assert_eq!(s.stores(), before);
    // It reads them at its start.
    assert_eq!(s.pc().starts, [s.new_file(), s.own(), s.own()]);
    change.undone(&s, "after the full disk");
}
