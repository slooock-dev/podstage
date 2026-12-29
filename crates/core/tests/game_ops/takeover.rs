//! The desktop Steam's shortcuts as source rows (F-SRC-04) and their
//! take-over: the choice table, the default prefix, the `library_rw`
//! question of a take-over on Steam's own Proton (R-GAM-10, R-GAM-11).

use std::fs;

use podstage_core::config;
use podstage_core::ops::games;
use podstage_proto::Code;
use podstage_proto::api::{PrefixMode, SourceScan};
use podstage_testkit::covers;
use regex::Regex;

use crate::common::*;
use crate::desk::*;

struct Case {
    clause: &'static str,
    shortcut: fn(&Desk) -> Shortcut,
    /// The desktop as the listing finds it.
    setup: fn(&Desk),
    /// Every sandbox writes game updates to the library.
    library_rw: bool,
    choices: &'static [PrefixMode],
    prefix: Option<PrefixMode>,
    sandboxes: &'static [&'static str],
    save_hint: Option<&'static str>,
    blocked: bool,
}

const BOTH: &[PrefixMode] = &[PrefixMode::Desktop, PrefixMode::Shared];
const SHARED: &[PrefixMode] = &[PrefixMode::Shared];

#[test]
fn test_default_prefix_choice_table() {
    covers!("F-SRC-04", "F-GAC-15", "R-GAM-24");
    let cases = [
        Case {
            clause: "a custom tool and a desktop prefix with pfx/: in place",
            shortcut: |_| example(),
            setup: |d| d.started(EXAMPLE_ID),
            library_rw: false,
            choices: BOTH,
            prefix: Some(PrefixMode::Desktop),
            sandboxes: &[],
            save_hint: None,
            blocked: false,
        },
        Case {
            clause: "Steam's own Proton in overlay sandboxes: a copy by default",
            shortcut: |_| racer(),
            setup: |d| {
                d.started(RACER_ID);
                d.save(RACER_ID, "Saved Games/Demo Racer/slot1.sav");
            },
            library_rw: false,
            choices: BOTH,
            prefix: Some(PrefixMode::Shared),
            sandboxes: &["stream-a", "stream-b"],
            save_hint: Some("Saved Games/Demo Racer"),
            blocked: false,
        },
        Case {
            clause: "Steam's own Proton where every sandbox writes to the library",
            shortcut: |_| racer(),
            setup: |d| d.started(RACER_ID),
            library_rw: true,
            choices: BOTH,
            prefix: Some(PrefixMode::Desktop),
            sandboxes: &[],
            save_hint: None,
            blocked: false,
        },
        Case {
            clause: "never started on the desktop: no desktop prefix",
            shortcut: |_| quest(),
            setup: |_| {},
            library_rw: false,
            choices: SHARED,
            prefix: Some(PrefixMode::Shared),
            sandboxes: &[],
            save_hint: None,
            blocked: false,
        },
        Case {
            clause: "a compat data folder without pfx/ is no desktop prefix",
            shortcut: |_| quest(),
            setup: |d| fs::create_dir_all(d.compatdata(QUEST_ID)).unwrap(),
            library_rw: false,
            choices: SHARED,
            prefix: Some(PrefixMode::Shared),
            sandboxes: &[],
            save_hint: None,
            blocked: false,
        },
        Case {
            clause: "STEAM_COMPAT_DATA_PATH in the launch options names the prefix",
            shortcut: |d| {
                let mut s = quest();
                let elsewhere = d.path("prefixes/quest");
                s.options = format!("STEAM_COMPAT_DATA_PATH={} %command%", elsewhere.display());
                s
            },
            setup: |d| make_prefix(&d.path("prefixes/quest"), "elsewhere"),
            library_rw: false,
            choices: BOTH,
            prefix: Some(PrefixMode::Desktop),
            sandboxes: &[],
            save_hint: None,
            blocked: false,
        },
        Case {
            clause: "a tool the host does not have",
            shortcut: |_| {
                let mut s = quest();
                s.tool = "Missing-Proton-1".into();
                s
            },
            setup: |d| d.started(QUEST_ID),
            library_rw: false,
            choices: &[],
            prefix: None,
            sandboxes: &[],
            save_hint: None,
            blocked: true,
        },
        Case {
            clause: "a start file directly in the home: the home cannot be mounted",
            shortcut: |_| shortcut(QUEST_ID, "Sample Quest", "Quest.exe", "GE-Proton9-20"),
            setup: |_| {},
            library_rw: false,
            choices: &[],
            prefix: None,
            sandboxes: &[],
            save_hint: None,
            blocked: true,
        },
    ];
    for case in cases {
        let f = fix("");
        let mut d = Desk::new(&f);
        let s = (case.shortcut)(&d);
        d.set(&[s]);
        (case.setup)(&d);
        if case.library_rw {
            config::update(&f.ctx(), |c| {
                for sc in &mut c.sandboxes {
                    sc.library_rw = true;
                }
                Ok(())
            })
            .unwrap();
        }
        let rows = games::source_rows(&f.ctx(), local(), "desktop-steam", SourceScan::default())
            .unwrap()
            .rows;
        assert_eq!(rows.len(), 1, "{}: {rows:?}", case.clause);
        let r = &rows[0];
        assert_eq!(r.prefix_choices, case.choices, "{}", case.clause);
        assert_eq!(r.prefix, case.prefix, "{}", case.clause);
        assert_eq!(r.entry.prefix_mode, case.prefix, "{}", case.clause);
        let shown: Vec<&str> = r.sandboxes_note.iter().map(|s| s.as_str()).collect();
        assert_eq!(shown, case.sandboxes, "{}", case.clause);
        assert_eq!(r.save_hint.as_deref(), case.save_hint, "{}", case.clause);
        assert_eq!(
            !r.blocked.is_empty(),
            case.blocked,
            "{}: {r:?}",
            case.clause
        );
        assert_eq!(r.blocked_note.is_some(), case.blocked, "{}", case.clause);
        assert_eq!(r.default_pick, !case.blocked, "{}", case.clause);
        // The desktop's prefix is in the entry only where the game runs in
        // it.
        assert_eq!(
            r.entry.prefix_path.is_some(),
            case.prefix == Some(PrefixMode::Desktop),
            "{}",
            case.clause
        );
    }

    // A non-Steam shortcut that starts no Windows program is no row.
    let f = fix("");
    let mut d = Desk::new(&f);
    d.set(&[
        example(),
        shortcut(9, "Demo Racer", "games/racer/racer.sh", ""),
    ]);
    d.started(EXAMPLE_ID);
    let rows = games::source_rows(&f.ctx(), local(), "desktop-steam", SourceScan::default())
        .unwrap()
        .rows;
    let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["Example Game"]);

    // The in-place entry: the game folder writable, the desktop lock, the
    // shortcut's appid, the record.
    let r = &rows[0];
    let e = &r.entry;
    assert_eq!(e.target, "~/games/example/Example.exe");
    assert_eq!(
        e.mounts.as_deref(),
        Some(&["~/games/example:rw".to_owned()][..])
    );
    assert_eq!(e.compat_tool.as_deref(), Some("GE-Proton9-20"));
    assert_eq!(e.desktop_appid, Some(EXAMPLE_ID));
    assert_eq!(
        e.source_ref.as_deref(),
        Some(EXAMPLE_ID.to_string().as_str())
    );
    assert_eq!(r.r#ref, key(EXAMPLE_ID));
    assert_eq!(r.runs_with, "GE-Proton9-20");
    assert_eq!(
        e.prefix_path.as_deref(),
        Some(d.compatdata(EXAMPLE_ID).to_str().unwrap())
    );
    let lock = Regex::new(e.host_lock.as_deref().unwrap()).unwrap();
    let exe = d.path("games/example/Example.exe");
    assert!(lock.is_match(&format!("{} -windowed", exe.display())));
    assert!(lock.is_match(&format!(
        "Z:{}",
        exe.display().to_string().replace('/', "\\")
    )));
    assert!(!lock.is_match(&d.path("games/example2/Example.exe").display().to_string()));

    // Read only: nothing below the desktop Steam changed.
    let before = tree(&d.root);
    games::source_rows(&f.ctx(), local(), "desktop-steam", SourceScan::default()).unwrap();
    assert_eq!(tree(&d.root), before);
}

#[test]
fn test_take_over_on_steams_own_proton_asks_library_rw() {
    covers!("R-GAM-10", "R-GAM-11", "F-GAC-16", "F-SRC-04");
    let f = fix("");
    let mut d = Desk::new(&f);
    d.set(&[racer()]);
    d.started(RACER_ID);
    let ctx = f.ctx();

    // In place on Steam's own Proton: every overlay sandbox that shows it
    // switches, asked once, nothing written before the answer.
    let before = config_text(&f);
    let e =
        games::batch_add(&ctx, local(), batch(&[(RACER_ID, "desktop")], &[]), &Quiet).unwrap_err();
    assert_eq!(e.code, Code::ConfirmNeeded, "{e:?}");
    assert_eq!(e.extra["confirm"], serde_json::json!(["library_rw"]));
    assert_eq!(
        e.extra["sandboxes"],
        serde_json::json!(["stream-a", "stream-b"])
    );
    assert_eq!(config_text(&f), before);

    // An unknown code is a field error, not a broken body (R-GAM-26).
    let e = games::batch_add(
        &ctx,
        local(),
        batch(&[(RACER_ID, "desktop")], &["libary_rw"]),
        &Quiet,
    )
    .unwrap_err();
    assert!(fields(&e).get("confirm").is_some(), "{e:?}");
    assert_eq!(config_text(&f), before);

    // Confirmed: added in place, the sandboxes switched.
    let res = games::batch_add(
        &ctx,
        local(),
        batch(&[(RACER_ID, "desktop")], &["library_rw"]),
        &Quiet,
    )
    .unwrap();
    assert!(res.skipped.is_empty(), "{res:?}");
    assert_eq!(res.added_items.len(), 1);
    let id = res.added_items[0].id.to_string();
    let lib: Vec<&str> = res.library_rw.iter().map(|s| s.as_str()).collect();
    assert_eq!(lib, ["stream-a", "stream-b"]);
    let c = cfg(&f);
    assert!(c.sandboxes.iter().all(|s| s.library_rw));
    let g = raw(&f, &id);
    assert_eq!(g.prefix_mode, config::PrefixMode::Desktop);
    assert_eq!(g.prefix_path, d.compatdata(RACER_ID).to_str().unwrap());
    assert_eq!(g.desktop_appid, RACER_ID);
    assert_eq!(g.compat_tool, "proton_experimental");
    assert_eq!(g.source, "desktop-steam");
    assert_eq!(g.source_ref, RACER_ID.to_string());

    // Left to its default the row is a copy: the in-place write before it
    // asks nothing and switches no sandbox.
    let f = fix("");
    let mut d = Desk::new(&f);
    d.set(&[racer()]);
    d.started(RACER_ID);
    let res = games::batch_add(&f.ctx(), local(), batch(&[(RACER_ID, "")], &[]), &Quiet).unwrap();
    assert!(res.skipped.is_empty(), "{res:?}");
    assert!(res.library_rw.is_empty());
    assert!(cfg(&f).sandboxes.iter().all(|s| !s.library_rw));
    let g = raw(&f, &res.added_items[0].id.to_string());
    assert_eq!(g.prefix_mode, config::PrefixMode::Shared);
    assert_eq!(g.desktop_appid, RACER_ID);

    // The same shortcut on a custom tool asks nothing.
    let f = fix("");
    let mut d = Desk::new(&f);
    let mut s = racer();
    s.tool = "GE-Proton9-20".into();
    d.set(&[s]);
    d.started(RACER_ID);
    let res = games::batch_add(&f.ctx(), local(), batch(&[(RACER_ID, "")], &[]), &Quiet).unwrap();
    assert_eq!(res.added_items.len(), 1, "{res:?}");
    assert!(res.library_rw.is_empty());
    assert!(cfg(&f).sandboxes.iter().all(|s| !s.library_rw));
}
