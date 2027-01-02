//! Desktop shortcuts beyond their own source: the scan lists the row of a
//! shortcut that starts from a scanned folder (F-SRC-05), and a shortcut
//! whose start file is not on disk stays a row that can be taken over
//! (F-SRC-04).

use std::fs;

use podstage_core::ops::games;
use podstage_proto::api::{GameSource, PrefixMode, SourceApply, SourceScan};
use podstage_testkit::{Chmod, covers};

use super::common::*;
use super::desk::*;

#[test]
fn test_the_scan_lists_a_folders_desktop_shortcut() {
    covers!("F-SRC-05", "F-SRC-04");
    let f = fix("");
    let mut d = Desk::new(&f);
    let mut blocked = quest();
    blocked.tool = "Missing-Proton-1".into();
    d.set(&[example(), blocked]);
    d.started(EXAMPLE_ID);
    put(d.path("games/racer/Racer.exe"), "MZ");
    let ctx = f.ctx();
    let scan = SourceScan {
        dirs: Some(vec![d.path("games").display().to_string()]),
    };
    let rows = games::source_rows(&ctx, local(), "scan", scan)
        .unwrap()
        .rows;
    assert_eq!(rows.len(), 3, "{rows:?}");

    // The folder Example Game's shortcut starts from lists the shortcut:
    // its desktop prefix and its saves are offered as from desktop-steam.
    let desk: Vec<_> = rows
        .iter()
        .filter(|r| r.source == GameSource::DesktopSteam)
        .collect();
    assert_eq!(desk.len(), 1, "{rows:?}");
    assert_eq!(desk[0].r#ref, key(EXAMPLE_ID));
    assert_eq!(desk[0].name, "Example Game");
    assert_eq!(
        desk[0].prefix_choices,
        [PrefixMode::Desktop, PrefixMode::Shared]
    );
    assert_eq!(desk[0].entry.desktop_appid, Some(EXAMPLE_ID));
    let shown = serde_json::to_value(desk[0]).unwrap();
    assert_eq!(shown["start_file"], "Example.exe", "{shown}");
    assert_eq!(shown["start_kind"], "windows-exe");

    // A shortcut that cannot be taken over leaves the scan row and says why.
    let q = rows
        .iter()
        .find(|r| r.entry.target.ends_with("Quest.exe"))
        .unwrap();
    assert_eq!(q.source, GameSource::Scan);
    assert!(
        q.note.contains(
            "desktop shortcut not used: Proton version Missing-Proton-1 is not installed on the host"
        ),
        "{q:?}"
    );
    // The reader words it: the reason is a note inside the note.
    let unused = q.notes.iter().find(|n| !n.nested.is_empty()).unwrap();
    assert_eq!(unused.key, "desktop shortcut not used: {reason}");
    let reason = &unused.nested["reason"];
    assert_eq!(
        reason.key,
        "Proton version {tool} is not installed on the host"
    );
    assert_eq!(reason.params["tool"], "Missing-Proton-1");
    // A folder no shortcut starts from stays the scan's.
    let r = rows
        .iter()
        .find(|r| r.entry.target.ends_with("Racer.exe"))
        .unwrap();
    assert_eq!(r.source, GameSource::Scan);
    assert!(!r.note.contains("desktop shortcut"), "{r:?}");

    // The row is added as the take-over it is.
    let res = games::batch_add(
        &ctx,
        local(),
        batch(&[(EXAMPLE_ID, "desktop")], &[]),
        &Quiet,
    )
    .unwrap();
    assert!(res.skipped.is_empty(), "{res:?}");
    let g = raw(&f, res.added_items[0].id.as_str());
    assert_eq!(g.desktop_appid, EXAMPLE_ID);
    assert_eq!(g.prefix_path, d.compatdata(EXAMPLE_ID).to_str().unwrap());
}

#[test]
fn test_a_shortcut_without_its_start_file_can_be_taken_over() {
    covers!("F-SRC-04", "R-GAM-23");
    let f = fix("");
    let mut d = Desk::new(&f);
    d.set(&[example()]);
    d.started(EXAMPLE_ID);
    // On a drive not mounted now.
    fs::remove_file(d.path("games/example/Example.exe")).unwrap();
    let ctx = f.ctx();
    let rows = games::source_rows(&ctx, local(), "desktop-steam", SourceScan::default())
        .unwrap()
        .rows;
    let r = row(&rows, "Example Game");
    assert_eq!(r.blocked, "", "{r:?}");
    assert_eq!(r.prefix_choices, [PrefixMode::Desktop, PrefixMode::Shared]);
    let res = games::batch_add(
        &ctx,
        local(),
        batch(&[(EXAMPLE_ID, "desktop")], &[]),
        &Quiet,
    )
    .unwrap();
    assert!(res.skipped.is_empty(), "{res:?}");
    let id = res.added_items[0].id.clone();

    // Update from source reads the record as it is, not as unreadable.
    let mut s = example();
    s.options = "%command% -windowed".into();
    d.set(&[s]);
    fs::remove_file(d.path("games/example/Example.exe")).unwrap();
    let up = games::update_from_source(&ctx, local(), &id, Some(SourceApply::default())).unwrap();
    assert!(up.applied, "{up:?}");
    assert_eq!(raw(&f, id.as_str()).args, "-windowed");
}

#[test]
fn test_a_desktop_prefix_that_cannot_be_looked_at_blocks_the_row() {
    covers!("F-SRC-04");
    let f = fix("");
    let mut d = Desk::new(&f);
    d.set(&[example()]);
    d.started(EXAMPLE_ID);
    let prefix = d.compatdata(EXAMPLE_ID);
    let closed = Chmod::set(&prefix, 0o000);
    let rows = games::source_rows(&f.ctx(), local(), "desktop-steam", SourceScan::default());
    drop(closed);
    let rows = rows.unwrap().rows;
    assert_eq!(row(&rows, "Example Game").blocked, "could not be read");
}
