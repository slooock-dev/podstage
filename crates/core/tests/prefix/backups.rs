//! The backups list: the lists 0.10 wrote are shown as written, every
//! reason reads back and is translated, a deletion takes only what the
//! game's own folders allow.

use std::fs;
use std::path::Path;

use podstage_core::i18n::tr;
use podstage_core::prefix::backups::{self, State, Why};
use podstage_proto::Code;
use podstage_testkit::{Chmod, covers};
use serde_json::Value;

use crate::support::*;

#[path = "../support/recordings.rs"]
#[allow(dead_code)]
pub(crate) mod recordings;

const UMU: &str = r#"
[[game]]
id = "umu-a"
name = "Example Game Umu"
kind = "umu"
target = "/srv/games/umu-a/a.exe"
prefix_mode = "shared"

[[game]]
id = "umu-b"
name = "Demo Racer Umu"
kind = "umu"
target = "/srv/games/umu-b/b.exe"
prefix_mode = "shared"
"#;

/// The recording's text with its fixture paths moved into `f`.
fn respell(f: &Fix, text: &str) -> String {
    let appid = f.game("example-game").appid().to_string();
    text.replace("/fix/data", f.data().to_str().unwrap())
        .replace(
            "/fix/sessions/stream-a",
            f.home("stream-a").to_str().unwrap(),
        )
        .replace(
            "/fix/sessions/stream-b",
            f.home("stream-b").to_str().unwrap(),
        )
        .replace("/fix/home/player1", f.root().join("home").to_str().unwrap())
        .replace("2512678696", &appid)
}

#[test]
fn test_recorded_backups_list_is_shown() {
    covers!("F-SAV-10", "R-PFX-01");
    let cases = recordings::dirs(&recordings::golden().join("data_files"));
    let cases: Vec<_> = cases
        .into_iter()
        .filter(|d| {
            d.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("backups-")
        })
        .collect();
    assert_eq!(cases.len(), 6);
    for case in cases {
        let f = fix(&format!("{EXAMPLE}{UMU}"));
        let result = recordings::json(&case.join("expected/result.json"));
        let target = respell(&f, result["path"].as_str().unwrap());
        let game = Path::new(&target)
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let text = respell(
            &f,
            &String::from_utf8(recordings::read(&case.join("expected/backups.json"))).unwrap(),
        );
        put(Path::new(&target), &text);
        let written: Vec<Value> = serde_json::from_str(&text).unwrap();
        // The first entry's folder is there, the others are not.
        let first = written[0]["path"].as_str().unwrap();
        fs::create_dir_all(first).unwrap();
        let listed = backups::list(&f.ctx(), &gid(&game)).unwrap();
        assert_eq!(listed.len(), written.len(), "{}", case.display());
        for (l, w) in listed.iter().zip(&written) {
            assert_eq!(l.entry.path, w["path"].as_str().unwrap());
            assert_eq!(l.entry.sandbox, w["sandbox"].as_str().unwrap());
            assert_eq!(l.entry.why, w["why"].as_str().unwrap());
            assert_eq!(l.entry.size, w["size"].as_u64());
            assert_eq!(l.entry.measured.as_deref(), w["measured"].as_str());
            assert!(l.why.is_some(), "{}: {}", case.display(), l.entry.why);
        }
        for l in &listed {
            let want = if l.index == 0 {
                [State::Found, State::NotChecked]
            } else {
                [State::Gone, State::NotChecked]
            };
            assert!(
                want.contains(&l.state),
                "{}: {:?} {}",
                case.display(),
                l.state,
                l.entry.path
            );
        }
        // Listing changes nothing.
        assert_eq!(fs::read_to_string(&target).unwrap(), text);
    }
}

#[test]
fn test_every_backup_reason_round_trips_and_has_a_catalog_entry() {
    covers!("T-GAM-36", "F-SAV-10");
    let mut texts = Vec::new();
    for why in Why::ALL {
        assert_eq!(Why::parse(why.as_str()), Some(why));
        assert_eq!(why.label("en"), why.as_str());
        let de = why.label("de");
        assert!(
            !de.is_empty() && de != why.as_str(),
            "{why:?} has no German entry"
        );
        assert_eq!(tr("de", why.as_str(), &[]), de);
        texts.push(why.as_str());
    }
    texts.sort();
    texts.dedup();
    assert_eq!(texts.len(), Why::ALL.len());
    // Every reason a recording of 0.10 wrote is one of the five.
    for file in recordings::files(&recordings::golden().join("data_files"), "backups.json") {
        let entries: Vec<Value> = serde_json::from_slice(&recordings::read(&file)).unwrap();
        for e in entries {
            let text = e["why"].as_str().unwrap();
            assert!(Why::parse(text).is_some(), "{}: {text}", file.display());
        }
    }
    assert_eq!(Why::parse("lost"), None);
}

/// to_shared of example-game: stream-b's prefix is listed as not chosen.
fn switched() -> Fix {
    let f = fix(EXAMPLE);
    make_prefix(&f.p("stream-a", "example-game"), "from stream-a");
    make_prefix(&f.p("stream-b", "example-game"), "from stream-b");
    age(&f.p("stream-b", "example-game"));
    to_shared_of(&f, "example-game").unwrap();
    f
}

#[test]
fn test_delete_backup_takes_only_a_listed_folder_of_the_game() {
    covers!("R-PFX-01", "F-SAV-10");
    let f = switched();
    let b = f.p("stream-b", "example-game");
    let path = b.to_str().unwrap().to_owned();
    // Another entry than the caller saw: refused.
    let e = backups::delete(&f.ctx(), &gid("example-game"), 0, "/srv/other").unwrap_err();
    assert_eq!(e.code, Code::BackupChanged);
    let e = backups::delete(&f.ctx(), &gid("example-game"), 5, "/srv/other").unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    // A desktop process in it: refused, kept.
    f.w.procs()
        .add_complete(2001, "wine64")
        .environ([("WINEPREFIX", b.join("pfx").to_str().unwrap())]);
    let e = backups::delete(&f.ctx(), &gid("example-game"), 0, &path).unwrap_err();
    assert_eq!(e.code, Code::DesktopUsesPrefix);
    assert!(exists(&b));
    f.w.procs().remove(2001);
    let gone = backups::delete(&f.ctx(), &gid("example-game"), 0, &path).unwrap();
    assert_eq!(gone.path, path);
    assert!(!exists(&b));
    assert!(f.backups("example-game").is_empty());
    assert_eq!(
        marker(&f.s("example-game")).as_deref(),
        Some("from stream-a")
    );
}

#[test]
fn test_an_entry_outside_the_games_folders_is_dropped_and_never_deleted() {
    covers!("R-PFX-01");
    let f = switched();
    let outside = f.root().join("srv/elsewhere");
    make_prefix(&outside, "not a backup");
    let mut entries = f.backups("example-game");
    let mut junk = entries[0].clone();
    junk["path"] = Value::from(outside.to_str().unwrap());
    entries.push(junk);
    put(
        &f.game_dir("example-game").join("backups.json"),
        &serde_json::to_string_pretty(&entries).unwrap(),
    );
    let listed = backups::list(&f.ctx(), &gid("example-game")).unwrap();
    assert_eq!(listed[1].state, State::NotChecked);
    let e = backups::delete(&f.ctx(), &gid("example-game"), 1, outside.to_str().unwrap());
    assert!(e.is_ok(), "{e:?}");
    assert_eq!(
        marker(&outside).as_deref(),
        Some("not a backup"),
        "a folder outside the game's was deleted"
    );
    assert_eq!(f.backups("example-game").len(), 1);
    // The shared prefix itself is never a backup to delete.
    let mut entries = f.backups("example-game");
    let mut live = entries[0].clone();
    live["path"] = Value::from(f.s("example-game").to_str().unwrap());
    entries.push(live);
    put(
        &f.game_dir("example-game").join("backups.json"),
        &serde_json::to_string_pretty(&entries).unwrap(),
    );
    let s = f.s("example-game");
    let e = backups::delete(&f.ctx(), &gid("example-game"), 1, s.to_str().unwrap()).unwrap_err();
    assert_eq!(e.code, Code::BackupKept, "{e:?}");
    assert_eq!(marker(&s).as_deref(), Some("from stream-a"));
    assert_eq!(f.backups("example-game").len(), 2);
}

#[test]
fn test_a_present_unchecked_entry_stays_listed() {
    covers!("R-PFX-01");
    let f = switched();
    // A folder in a sandbox HOME that no folder of the game computes.
    let other = f.home("stream-a").join("Games/elsewhere");
    make_prefix(&other, "someone's");
    let mut entries = f.backups("example-game");
    let mut odd = entries[0].clone();
    odd["path"] = Value::from(other.to_str().unwrap());
    entries.push(odd);
    put(
        &f.game_dir("example-game").join("backups.json"),
        &serde_json::to_string_pretty(&entries).unwrap(),
    );
    let listed = backups::list(&f.ctx(), &gid("example-game")).unwrap();
    assert_eq!(listed[1].state, State::NotChecked);
    let e =
        backups::delete(&f.ctx(), &gid("example-game"), 1, other.to_str().unwrap()).unwrap_err();
    assert_eq!(e.code, Code::BackupKept, "{e:?}");
    assert_eq!(marker(&other).as_deref(), Some("someone's"));
    assert_eq!(f.backups("example-game"), entries);
}

#[test]
fn test_delete_backup_removes_a_folder_without_owner_write() {
    covers!("R-PFX-01");
    let f = switched();
    let b = f.p("stream-b", "example-game");
    let locked = b.join("pfx/drive_c/locked");
    put(&locked.join("inside.txt"), "wine's");
    let closed = Chmod::set(&locked, 0o555);
    let got = backups::delete(&f.ctx(), &gid("example-game"), 0, b.to_str().unwrap());
    drop(closed);
    got.unwrap();
    assert!(!exists(&b));
    assert!(f.backups("example-game").is_empty());
}

#[test]
fn test_a_carry_relists_a_backup_listed_under_another_spelling_of_the_home() {
    covers!("R-PFX-05", "T-SAV-24");
    let f = fix(EXAMPLE);
    let own = f.p("stream-a", "example-game");
    make_prefix(&own, "listed");
    let alias = f.root().join("alias");
    std::os::unix::fs::symlink(f.home("stream-a"), &alias).unwrap();
    let spelled = alias.join(own.strip_prefix(f.home("stream-a")).unwrap());
    let listed = |path: &Path| {
        put(
            &f.game_dir("example-game").join("backups.json"),
            &serde_json::json!([{"path": path.to_str().unwrap(), "sandbox": "stream-a",
                                 "why": "not chosen", "size": 30,
                                 "measured": "2027-01-15T08:00:00+00:00"}])
            .to_string(),
        );
    };
    listed(&own);
    let set = backups::set_aside(&f.ctx(), &f.game("example-game"), &sid("stream-a"))
        .unwrap()
        .unwrap();
    // Killed before the list was written, the list spelling the HOME
    // through a link; the carry then put the live prefix at P(n).
    listed(&spelled);
    make_prefix(&own, "live");
    let again = backups::set_aside(&f.ctx(), &f.game("example-game"), &sid("stream-a")).unwrap();
    assert_eq!(again, None);
    assert_eq!(marker(&own).as_deref(), Some("live"));
    assert_eq!(marker(Path::new(&set)).as_deref(), Some("listed"));
    assert_eq!(f.backups("example-game")[0]["path"], set.as_str());
}

#[test]
fn test_set_aside_finds_a_backup_listed_under_another_spelling_of_the_home() {
    covers!("R-PFX-05", "T-SAV-24");
    let f = fix(EXAMPLE);
    let own = f.p("stream-a", "example-game");
    make_prefix(&own, "listed");
    // The list names the folder through another spelling of the HOME.
    let alias = f.root().join("alias");
    std::os::unix::fs::symlink(f.home("stream-a"), &alias).unwrap();
    let spelled = alias.join(own.strip_prefix(f.home("stream-a")).unwrap());
    put(
        &f.game_dir("example-game").join("backups.json"),
        &serde_json::json!([{"path": spelled.to_str().unwrap(), "sandbox": "stream-a",
                             "why": "not chosen", "size": 30,
                             "measured": "2027-01-15T08:00:00+00:00"}])
        .to_string(),
    );
    let new = backups::set_aside(&f.ctx(), &f.game("example-game"), &sid("stream-a"))
        .unwrap()
        .unwrap();
    let set = format!("{}.backup-20270115T080000Z", own.display());
    assert_eq!(new, set);
    assert_eq!(marker(Path::new(&set)).as_deref(), Some("listed"));
    assert!(!exists(&own));
    assert_eq!(f.backups("example-game")[0]["path"], set.as_str());
}

#[test]
fn test_a_backup_delete_changes_nothing_on_a_mount_below() {
    covers!("R-PFX-01", "F-SAV-10");
    use std::os::unix::fs::PermissionsExt;
    let f = switched();
    let b = f.p("stream-b", "example-game");
    let path = b.to_str().unwrap().to_owned();
    // A read-only folder in the backup, as wine leaves some, and a drive
    // mounted below it with one of its own.
    let drive = b.join("pfx/drive_d");
    let locked = drive.join("locked");
    put(&locked.join("f"), "keep");
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o7777;
    let closed = Chmod::set(&locked, 0o555);
    podstage_core::fsx::failpoint::device(&drive, u64::MAX);
    let e = backups::delete(&f.ctx(), &gid("example-game"), 0, &path).unwrap_err();
    podstage_core::fsx::failpoint::disarm();
    assert_eq!(e.code, Code::DeleteFailed, "{e}");
    assert_eq!(mode(&locked), 0o555, "a folder on the mount was changed");
    assert_eq!(fs::read_to_string(locked.join("f")).unwrap(), "keep");
    drop(closed);
}
