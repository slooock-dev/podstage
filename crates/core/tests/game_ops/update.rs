//! Update from source (F-GAC-13, F-SRC-08, R-GAM-23): the record read
//! again by its reference; prefix fields, the prefix kind and the prefix
//! keys of env are never changed, a different prefix at the source is a
//! note.

use std::fs;

use podstage_core::config::{self, PrefixMode};
use podstage_core::ops::games;
use podstage_proto::api::{GameNew, NoteCode, SourceApply, SourceScan};
use podstage_proto::{Code, GameId};
use podstage_testkit::covers;
use serde_json::json;

use crate::common::*;
use crate::desk::*;

/// `(field, old, new)` of each change.
fn changes(u: &podstage_proto::api::SourceUpdate) -> Vec<(String, String, String)> {
    u.changes
        .iter()
        .map(|c| (c.field.clone(), c.old.clone(), c.new.clone()))
        .collect()
}

fn apply() -> Option<SourceApply> {
    Some(SourceApply::default())
}

#[test]
fn test_update_never_touches_prefix_fields() {
    covers!("R-GAM-23", "F-GAC-13", "F-SRC-08", "T-GAM-34");
    let f = fix("");
    let mut d = Desk::new(&f);
    d.set(&[example()]);
    d.started(EXAMPLE_ID);
    let ctx = f.ctx();
    let res = games::batch_add(
        &ctx,
        local(),
        batch(&[(EXAMPLE_ID, "desktop")], &[]),
        &Quiet,
    )
    .unwrap();
    let id = res.added_items[0].id.clone();
    let desk = d.compatdata(EXAMPLE_ID).display().to_string();

    // Nothing changed at the source: no change, no note.
    let u = games::update_from_source(&ctx, local(), &id, None).unwrap();
    assert!(u.changes.is_empty(), "{u:?}");
    assert_eq!(u.prefix_note, None);
    assert!(!u.applied);

    // The desktop now runs it with arguments, an env key and another
    // prefix: the fields change, the prefix is a note.
    let elsewhere = d.path("prefixes/example");
    make_prefix(&elsewhere, "elsewhere");
    let mut s = example();
    s.options = format!(
        "DXVK_HUD=1 STEAM_COMPAT_DATA_PATH={} %command% -windowed",
        elsewhere.display()
    );
    d.set(&[s]);
    let before = config_text(&f);
    let u = games::update_from_source(&ctx, local(), &id, None).unwrap();
    assert_eq!(
        changes(&u),
        [
            ("args".into(), "".into(), "-windowed".into()),
            ("env".into(), "".into(), "DXVK_HUD=1".into()),
        ]
    );
    let note = u.prefix_note.clone().unwrap();
    assert_eq!(note.code, NoteCode::PrefixChangedAtSource);
    assert!(note.note.key.starts_with("the source now names {now}"));
    assert!(note.note.params.contains_key("was"), "{note:?}");
    assert!(note.detail.contains("~/prefixes/example"), "{note:?}");
    assert!(!u.applied);
    assert_eq!(config_text(&f), before, "a check writes nothing");

    let u = games::update_from_source(&ctx, local(), &id, apply()).unwrap();
    assert!(u.applied);
    let g = raw(&f, id.as_str());
    assert_eq!(g.args, "-windowed");
    assert_eq!(g.env.get("DXVK_HUD").map(String::as_str), Some("1"));
    assert_eq!(g.prefix_mode, PrefixMode::Desktop);
    assert_eq!(g.prefix_path, desk);
    assert_eq!(g.desktop_appid, EXAMPLE_ID);

    // A game that left the desktop's prefix keeps its own and the prefix
    // keys of its env; the source's prefix is no note for it.
    let f = fix("");
    let mut d = Desk::new(&f);
    let mut s = example();
    s.options = format!(
        "DXVK_HUD=1 STEAM_COMPAT_DATA_PATH={} %command%",
        d.path("prefixes/example").display()
    );
    d.set(&[s]);
    let target = d.path("games/example/Example.exe").display().to_string();
    f.write_config(&format!(
        r#"
[[game]]
id = "example-game"
name = "Example Game"
kind = "proton"
target = "{target}"
compat_tool = "GE-Proton9-20"
prefix_mode = "parallel"
mounts = ["~/games/example:rw"]
source = "desktop-steam"
source_ref = "{EXAMPLE_ID}"
env = {{ DXVK_HUD = "0", STEAM_COMPAT_DATA_PATH = "/srv/prefixes/example" }}
"#
    ));
    let id = gid("example-game");
    let u = games::update_from_source(&f.ctx(), local(), &id, apply()).unwrap();
    assert_eq!(u.prefix_note, None, "{u:?}");
    let target_change = changes(&u).into_iter().find(|c| c.0 == "target");
    assert_eq!(target_change, None, "{u:?}");
    let g = raw(&f, "example-game");
    assert_eq!(g.env.get("DXVK_HUD").map(String::as_str), Some("1"));
    assert_eq!(
        g.env.get("STEAM_COMPAT_DATA_PATH").map(String::as_str),
        Some("/srv/prefixes/example")
    );
    assert_eq!(g.prefix_mode, PrefixMode::Parallel);

    // Unreadable is never gone; a record that is gone is; a game without a
    // record has no source.
    fs::write(d.file(), b"\x00broken").unwrap();
    let e = games::update_from_source(&f.ctx(), local(), &id, None).unwrap_err();
    assert_eq!(e.code, Code::SourceUnreadable, "{e:?}");
    d.set(&[quest()]);
    let e = games::update_from_source(&f.ctx(), local(), &id, None).unwrap_err();
    assert_eq!(e.code, Code::SourceGone, "{e:?}");
    games::add(&f.ctx(), local(), proton("Demo Racer")).unwrap();
    let e = games::check_update_from_source(&f.ctx(), local(), &gid("demo-racer")).unwrap_err();
    assert_eq!(e.code, Code::NoSource, "{e:?}");
    let e = games::update_from_source(&f.ctx(), local(), &GameId::parse("nothing").unwrap(), None)
        .unwrap_err();
    assert_eq!(e.code, Code::NotFound);
}

/// A Heroic sideload of Sample Quest on a Wine build: a Windows row with
/// no tool of its own.
fn heroic(f: &Fix) -> (String, podstage_proto::api::SourceRow) {
    let home = f.w.paths().home.unwrap();
    let root = home.join(".config/heroic");
    let exe = home.join("games/quest/Quest.exe");
    put(&exe, "MZ");
    let prefix = home.join("games/prefix-quest");
    fs::create_dir_all(prefix.join("drive_c")).unwrap();
    put(
        &root.join("sideload_apps/library.json"),
        &json!({"games": [{"app_name": "side1", "title": "Sample Quest",
                           "install": {"executable": exe, "platform": "Windows"}}]})
        .to_string(),
    );
    put(
        &root.join("GamesConfig/side1.json"),
        &json!({"side1": {"winePrefix": prefix,
                          "wineVersion": {"bin": "/opt/wine/bin/wine", "type": "wine"}}})
        .to_string(),
    );
    let rows = games::source_rows(&f.ctx(), local(), "heroic", SourceScan::default())
        .unwrap()
        .rows;
    let r = row(&rows, "Sample Quest").clone();
    assert_eq!(r.blocked, "", "{r:?}");
    (prefix.display().to_string(), r)
}

/// `row`'s entry with the pin `tool`, stored in `mode`.
fn stored(row: &podstage_proto::api::SourceRow, mode: &str, prefix: &str, tool: &str) -> GameNew {
    let mut v = serde_json::to_value(&row.entry).unwrap();
    v["compat_tool"] = json!(tool);
    v["prefix_mode"] = json!(mode);
    if mode == "desktop" {
        v["prefix_path"] = json!(prefix);
    } else {
        v.as_object_mut().unwrap().remove("prefix_path");
    }
    serde_json::from_value(v).unwrap()
}

#[test]
fn test_empty_source_tool_keeps_the_pin() {
    covers!("R-GAM-23", "F-GAC-13");
    let f = fix("");
    let (prefix, r) = heroic(&f);
    assert_eq!(r.entry.compat_tool, None);

    // Shared: the source names no tool, the game keeps its pin.
    let saved = games::add(
        &f.ctx(),
        local(),
        stored(&r, "shared", &prefix, "GE-Proton9-20"),
    )
    .unwrap();
    let id = saved.game.id.clone();
    let u = games::update_from_source(&f.ctx(), local(), &id, apply()).unwrap();
    assert!(u.changes.is_empty(), "{u:?}");
    assert!(!u.applied);
    assert_eq!(raw(&f, id.as_str()).compat_tool, "GE-Proton9-20");

    // In place the desktop's choice wins: no tool is a change.
    let f = fix("");
    let (prefix, r) = heroic(&f);
    let saved = games::add(
        &f.ctx(),
        local(),
        stored(&r, "desktop", &prefix, "GE-Proton9-20"),
    )
    .unwrap();
    let id = saved.game.id.clone();
    let u = games::update_from_source(&f.ctx(), local(), &id, None).unwrap();
    assert_eq!(
        changes(&u),
        [("compat_tool".into(), "GE-Proton9-20".into(), "".into())],
        "{u:?}"
    );
    assert_eq!(u.prefix_note, None);
    let _ = config::load(&f.ctx()).unwrap();
}
