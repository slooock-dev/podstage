//! What no update is, and what every failure before the watcher leaves:
//! the install as it was.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::time::Duration;

use podstage_core::locks;
use podstage_core::run::Outcome;
use podstage_core::setup::release::{self, asset_name};
use podstage_core::setup::selfupdate::{self, Block, Failure};
use podstage_core::setup::unit;
use podstage_proto::Code;
use podstage_testkit::{covers, put};

use super::scene::{NEW, NEW_BYTES, OLD, OWN, Scene, failed, previous, ran, sha};
use crate::setup::lines;

/// Nobody ran a file of the release, nor the kept one.
fn nothing_ran(s: &Scene, what: &str) {
    for call in s.world.run().calls() {
        let file = Path::new(&call.program);
        let ran = file.starts_with(s.folder()) && file != s.own();
        assert!(!ran, "{what}: {}", call.display());
    }
}

/// The job refuses with `code`, and everything is as before it.
fn refused(s: &Scene, code: Code, what: &str) -> String {
    let err = s.install().expect_err(what);
    assert_eq!(err.code, code, "{what}: {err}");
    assert_eq!(s.runs(), Some(s.own()), "{what}");
    s.untouched(what);
    let called = s.world.run().calls();
    let watchers = called.iter().filter(|c| c.program == "systemd-run");
    assert_eq!(watchers.count(), 0, "{what}");
    err.detail
}

/// The AppImage is attached last, so a release can be without it for a while.
#[test]
fn test_a_release_without_all_its_files_is_not_offered() {
    covers!("F-UPD-04", "F-UPD-05");
    let asset = asset_name(NEW);
    for missing in [asset.clone(), format!("{asset}.sha256")] {
        let s = Scene::new();
        s.pc().files.remove(&missing);
        let info = s.check();
        assert!(info.newer && !info.install, "{missing}");
        assert_eq!(info.why.as_deref(), Some(Block::Incomplete.sentence()));
        refused(&s, Code::UpdateBlocked, &missing);
        nothing_ran(&s, &missing);
    }
}

#[test]
fn test_a_file_that_is_not_what_its_checksum_says_never_runs() {
    covers!("F-UPD-04", "F-UPD-05");
    let s = Scene::new();
    s.release(NEW_BYTES, sha(b"something else"));
    // What a person reads; the sums are in the log.
    let said = refused(&s, Code::UpdateFailed, "another checksum");
    assert_eq!(said, release::NO_MATCH);
    nothing_ran(&s, "another checksum");
}

/// An older release put up under a newer number, its checksum fitting: what
/// the file says of itself is all that tells, and it never gets its name.
#[test]
fn test_an_older_release_under_a_newer_number_is_not_taken() {
    covers!("F-UPD-04", "F-UPD-05");
    for old in ["0.12.0", OWN] {
        let s = Scene::new();
        let part = s.work().join(asset_name(NEW));
        s.pc()
            .says
            .insert(part, ran(0, &format!("podstage {old}\n")));
        s.release(b"an older version", sha(b"an older version"));
        assert!(
            s.check().install,
            "{old}: nothing tells before the download"
        );
        let why = refused(&s, Code::UpdateFailed, old);
        assert!(why.contains("says something else of itself"), "{why}");
        // Asked for its version, and for nothing after that.
        let calls = s.world.run().calls();
        let asked = calls
            .iter()
            .filter(|c| Path::new(&c.program).starts_with(s.work()))
            .map(|c| c.args.join(" ".as_ref()));
        assert_eq!(asked.collect::<Vec<_>>(), ["--version"], "{old}");
    }
}

/// A release that is not newer is none, and the version
/// of the press must be the one the release server names now.
#[test]
fn test_an_older_or_another_version_is_no_update() {
    covers!("F-UPD-05");
    for old in ["0.0.1", OWN] {
        let s = Scene::new();
        s.release_of(old, NEW_BYTES, sha(NEW_BYTES));
        let info = s.check();
        assert!(!info.newer && !info.install && info.why.is_none());
        let err = s.install_of(old).unwrap_err();
        assert_eq!(err.code, Code::UpdateFailed, "{err}");
        s.untouched(old);
        nothing_ran(&s, old);
    }
    let s = Scene::new();
    let err = s.install_of("999.0.9").unwrap_err();
    assert_eq!(err.code, Code::UpdateFailed, "{err}");
    s.untouched("another version than the latest");
}

#[test]
fn test_a_download_that_ends_early_leaves_nothing() {
    covers!("F-UPD-05");
    for status in [18, 22, 23, 28, 63] {
        let s = Scene::new();
        s.pc().cut = Some(status);
        let said = refused(&s, Code::UpdateFailed, &format!("curl exit {status}"));
        assert_eq!(said, release::NO_DOWNLOAD);
        nothing_ran(&s, "a cut download");
    }
}

/// The file is fetched into a folder only its owner reaches, and it is
/// verified there: nobody can change it between the check and the rename.
#[test]
fn test_the_download_lies_in_a_private_folder() {
    covers!("F-UPD-05");
    let s = Scene::new();
    // What a download that was cut left there goes first.
    put(s.work().join("old.part"), b"half");
    s.install().unwrap();
    let modes = s.pc().modes.clone();
    assert!(!modes.is_empty());
    assert!(modes.iter().all(|m| *m == 0o700), "{modes:?}");
    assert!(!s.work().exists());
    let mode = fs::metadata(s.new_file()).unwrap().permissions().mode();
    assert_eq!(mode & 0o111, 0o111);
}

/// Not the version it lies there as, or nothing that runs here.
#[test]
fn test_a_file_that_does_not_say_its_version_is_not_taken() {
    covers!("F-UPD-05");
    for answer in [
        Outcome::NoAnswer,
        ran(0, "podstage 999.0.9\n"),
        ran(0, "podstage 1999.1.0\n"),
        ran(0, ""),
        ran(1, &format!("podstage {NEW}\n")),
        ran(127, "no fuse\n"),
    ] {
        let s = Scene::new();
        let what = format!("{answer:?}");
        s.pc().says.insert(s.work().join(asset_name(NEW)), answer);
        refused(&s, Code::UpdateFailed, &what);
    }
}

/// A service that cannot read its settings answers all the same, on this PC
/// only: the watcher would call it good, and no device could bring the
/// version before back.
#[test]
fn test_a_version_that_cannot_read_the_settings_is_not_taken() {
    covers!("F-UPD-05");
    let s = Scene::new();
    s.pc().reads = 1;
    refused(&s, Code::UpdateFailed, "it cannot read the settings");
    let asked = |s: &Scene| {
        let part = s.work().join(asset_name(NEW));
        let calls = s.world.run().calls();
        let of_it = calls.iter().filter(|c| Path::new(&c.program) == part);
        of_it
            .map(|c| c.args.join(" ".as_ref()).into_string().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(asked(&s), ["--version", "update-watch --reads"]);
    // What this version cannot read either is not held against the next.
    let s = Scene::new();
    s.pc().reads = 1;
    std::fs::write(s.ctx.paths.config_file(), "schema = 99\n").unwrap();
    s.install().unwrap();
    assert_eq!(asked(&s), ["--version"]);
}

#[test]
fn test_what_lies_at_the_name_of_the_new_file_is_not_overwritten() {
    covers!("F-UPD-05");
    let s = Scene::new();
    put(s.new_file(), b"something of the person");
    let err = s.install().unwrap_err();
    assert_eq!(err.code, Code::TargetExists, "{err}");
    assert_eq!(fs::read(s.new_file()).unwrap(), b"something of the person");
    // The release itself, fetched by hand before, is.
    let s = Scene::new();
    put(s.new_file(), NEW_BYTES);
    s.install().unwrap();
    s.watch().unwrap();
    assert_eq!(s.named(), s.new_file());
}

#[test]
fn test_a_watcher_that_does_not_start_takes_everything_back() {
    covers!("F-UPD-05", "F-UPD-06");
    for answer in [ran(1, ""), Outcome::NoAnswer, Outcome::NotFound, ran(0, "")] {
        let s = Scene::new();
        let what = format!("{answer:?}");
        s.hand_over_answers(answer);
        let err = s.install_alone().unwrap_err();
        assert_eq!(err.code, Code::HandoffFailed, "{what}: {err}");
        assert_eq!(s.runs(), Some(s.own()), "{what}");
        s.untouched(&what);
        // And may be pressed again.
        assert!(s.check().install, "{what}");
    }
    // One that came to life but gave no sign in time is stopped: it must
    // not wake up later.
    let s = Scene::new();
    s.hand_over_answers(ran(0, ""));
    s.install_alone().unwrap_err();
    assert!(
        lines(&s.world)
            .iter()
            .any(|l| l == "systemctl --user stop podstage-update.service")
    );
}

/// No session is cut, and no other job.
#[test]
fn test_a_session_or_a_job_keeps_the_version() {
    covers!("F-UPD-05");
    let s = Scene::new();
    s.session();
    refused(&s, Code::SessionRunning, "a session runs");
    assert!(
        !s.world.run().calls().iter().any(|c| c.program == "curl"),
        "asked the release server before the session was seen"
    );
    // One that started while the file was fetched: the watcher sees it.
    let s = Scene::new();
    s.install().unwrap();
    s.session();
    s.watch().unwrap();
    assert_eq!(s.pc().starts.len(), 0);
    assert_eq!(s.runs(), Some(s.own()));
    s.untouched("a session started meanwhile");
    assert_eq!(
        failed(&s),
        Some((NEW.to_owned(), Failure::InUse.sentence().to_owned()))
    );
    assert!(s.check().install, "may be tried again");
    // A job that does not end.
    let s = Scene::new();
    s.install().unwrap();
    let job = locks::jobs_shared(&s.ctx);
    s.watch().unwrap();
    drop(job);
    assert_eq!(s.pc().starts.len(), 0);
    s.untouched("a job runs");
    // A second press while one is under way.
    let s = Scene::new();
    s.install().unwrap();
    let err = s.install().unwrap_err();
    assert_eq!(err.code, Code::Busy, "{err}");
    s.watch().unwrap();
    assert_eq!(s.named(), s.new_file());
}

/// The file lies under its name for some seconds before it starts.
#[test]
fn test_a_file_changed_after_the_check_is_not_started() {
    covers!("F-UPD-05");
    let s = Scene::new();
    s.install().unwrap();
    std::fs::write(s.new_file(), "another program").unwrap();
    s.watch().unwrap();
    assert_eq!(s.pc().starts.len(), 0);
    assert_eq!((s.runs(), s.named()), (Some(s.own()), s.own()));
    assert_eq!(
        failed(&s),
        Some((NEW.to_owned(), Failure::NotStarted.sentence().to_owned()))
    );
}

#[test]
fn test_why_no_update_by_button() {
    covers!("F-UPD-05");
    let blocked = |s: &Scene, block: Block| {
        let info = s.check();
        assert!(info.newer && !info.install, "{info:?}");
        assert_eq!(info.why.as_deref(), Some(block.sentence()));
        let err = s.install().unwrap_err();
        assert_eq!(err.code, Code::UpdateBlocked, "{err}");
        assert_eq!(err.detail, block.sentence());
        nothing_ran(s, block.sentence());
    };
    // No AppImage.
    let mut s = Scene::new();
    s.ctx.paths.appimage = None;
    blocked(&s, Block::NoAppimage);
    // `$APPIMAGE` of another program this one was started from, or of a
    // copy the unit does not start.
    let mut s = Scene::new();
    let other = s.folder().join("other.AppImage");
    put(&other, b"other");
    s.ctx.paths.appimage = Some(other);
    blocked(&s, Block::OtherUnit);
    // A folder in which everybody can swap the new file before it runs; the
    // sticky bit keeps them from it.
    let s = Scene::new();
    let mode = |mode| fs::set_permissions(s.folder(), fs::Permissions::from_mode(mode)).unwrap();
    mode(0o777);
    blocked(&s, Block::Folder);
    mode(0o1777);
    assert!(s.check().install);
    // A `serve` by hand beside the unit.
    let s = Scene::new();
    s.pc().runs = None;
    blocked(&s, Block::OtherUnit);
    // No unit.
    let s = Scene::new();
    fs::remove_file(unit::path(&s.ctx.paths).unwrap()).unwrap();
    blocked(&s, Block::OtherUnit);
    // A folder that cannot be written, and a link to the file.
    let s = Scene::new();
    let mode = |m| fs::set_permissions(s.folder(), fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    blocked(&s, Block::Folder);
    mode(0o755);
    let s = Scene::new();
    let real = s.folder().join("elsewhere.AppImage");
    fs::rename(s.own(), &real).unwrap();
    symlink(&real, s.own()).unwrap();
    blocked(&s, Block::Folder);
}

/// Who never pressed has no file, no call and no change of any of this.
#[test]
fn test_without_an_update_a_start_does_nothing() {
    covers!("F-UPD-05", "F-UPD-06");
    let s = Scene::new();
    let calls = s.world.run().calls().len();
    let before = s.everything();
    selfupdate::settle(&s.ctx);
    assert!(selfupdate::state(&s.ctx.paths).is_none());
    assert_eq!(s.world.run().calls().len(), calls);
    assert_eq!(s.everything(), before);
    // The look at the releases alone writes nothing either.
    s.check();
    assert_eq!(s.everything(), before);
}

/// A service that starts while the watcher works, the new version or the
/// old one, leaves the change alone.
#[test]
fn test_a_start_leaves_a_watcher_at_work_alone() {
    covers!("F-UPD-06");
    let s = Scene::new();
    s.install().unwrap();
    let before = s.everything();
    let lock = s.ctx.paths.data_dir.join("runtime/update.lock");
    let held = locks::file_lock(&lock, Duration::ZERO).unwrap();
    selfupdate::settle(&s.ctx);
    selfupdate::settle(&s.ctx_of(&s.new_file()));
    drop(held);
    assert_eq!(s.everything(), before);
    s.watch().unwrap();
    assert_eq!(s.named(), s.new_file());
}

/// What cannot be read is no reason to forget a change under way.
#[test]
fn test_an_unreadable_record_changes_nothing() {
    covers!("F-UPD-06");
    let s = Scene::new();
    put(s.ctx.paths.state_dir().join("update.json"), b"{");
    selfupdate::settle(&s.ctx);
    assert!(selfupdate::state(&s.ctx.paths).is_none());
    assert_eq!(s.install().unwrap_err().code, Code::StoreInvalid);
    assert_eq!(s.named(), s.own());
}

#[test]
fn test_the_version_before_comes_back_by_a_press() {
    covers!("F-UPD-06");
    let s = Scene::updated();
    let state = selfupdate::state(&s.ctx.paths).unwrap();
    assert_eq!(state.previous.as_deref(), Some(OLD));
    let stores = s.stores();
    assert_eq!(s.back().unwrap(), OLD);
    s.watch().unwrap();
    assert_eq!(s.runs(), Some(s.older()));
    assert_eq!(s.named(), s.older());
    assert!(!s.own().exists());
    assert_eq!(previous(&s), None);
    assert_eq!(s.stores(), stores, "settings and devices of today stay");
    s.tidy("after the way back");
}

#[test]
fn test_what_keeps_the_version_before_away() {
    covers!("F-UPD-06");
    let refused = |s: &Scene, code: Code, what: &str| {
        let err = s.back().expect_err(what);
        assert_eq!(err.code, code, "{what}: {err}");
        assert_eq!(s.runs(), Some(s.own()), "{what}");
        s.untouched(what);
    };
    // It cannot read what this version wrote.
    let s = Scene::updated();
    s.pc().reads = 1;
    refused(&s, Code::ConfigInvalid, "unreadable settings");
    assert!(s.older().is_file());
    // The kept file is another one now: never run.
    let s = Scene::updated();
    fs::write(s.older(), b"something else").unwrap();
    refused(&s, Code::NotFound, "another file");
    nothing_ran(&s, "another file");
    // It went.
    let s = Scene::updated();
    fs::remove_file(s.older()).unwrap();
    assert!(selfupdate::state(&s.ctx.paths).is_none());
    refused(&s, Code::NotFound, "no file");
    // A session runs.
    let s = Scene::updated();
    s.session();
    refused(&s, Code::SessionRunning, "a session");
    // Nothing was ever updated.
    refused(&Scene::new(), Code::NotFound, "no update before");
}

/// The way back that does not work leads back to the version that runs, and
/// the kept one stays kept.
#[test]
fn test_a_version_before_that_does_not_answer_stays_kept() {
    covers!("F-UPD-06");
    let s = Scene::updated();
    s.pc().silent.insert(s.older());
    s.back().unwrap();
    s.watch().unwrap();
    assert_eq!(s.runs(), Some(s.own()));
    s.untouched("after the way back that failed");
    assert!(s.older().is_file());
    let state = selfupdate::state(&s.ctx.paths).unwrap();
    assert_eq!(state.previous.as_deref(), Some(OLD));
    let why = Failure::NoAnswer.sentence().to_owned();
    assert_eq!(failed(&s), Some((OLD.to_owned(), why)));
}

/// One version before is kept, not all of them.
#[test]
fn test_the_kept_file_goes_with_the_next_update() {
    covers!("F-UPD-05");
    let s = Scene::updated();
    s.install().unwrap();
    assert!(s.older().is_file(), "kept until the new version answered");
    s.watch().unwrap();
    assert!(!s.older().exists());
    assert_eq!(previous(&s).as_deref(), Some(OWN));
    // A file that is not what was kept is somebody's.
    let s = Scene::updated();
    fs::write(s.older(), b"something else").unwrap();
    s.install().unwrap();
    s.watch().unwrap();
    assert!(s.older().exists());
}

/// Somebody replaced the AppImage by hand since: no way back to the version
/// that runs, and no word of a version it has overtaken.
#[test]
fn test_an_update_by_hand_makes_the_record_old() {
    covers!("F-UPD-06");
    let s = Scene::new();
    let record = |kept: &str, failed: &str, back: bool| {
        let text = serde_json::json!({
            "previous": {"version": kept, "file": s.own(), "sha256": ""},
            "failed": {"version": failed, "why": "no_answer", "back": back},
        });
        put(s.record_file(), text.to_string().as_bytes());
        selfupdate::state(&s.ctx.paths)
    };
    for overtaken in [OWN, OLD] {
        assert_eq!(record(OWN, overtaken, false), None, "{overtaken}");
    }
    let state = record(OLD, NEW, false).unwrap();
    assert!(state.previous.is_some() && state.failed.is_some());
    assert!(record(OWN, OLD, true).unwrap().failed.is_some());
}

/// The running version's file was replaced in place, and the service not
/// started again: it is no way back, so nothing begins.
#[test]
fn test_a_replaced_file_of_the_running_version_is_no_way_back() {
    covers!("F-UPD-06");
    let s = Scene::new();
    s.pc().says.insert(s.own(), ran(0, "podstage 998.0.0\n"));
    refused(
        &s,
        Code::UpdateFailed,
        "another file under the running name",
    );
}
