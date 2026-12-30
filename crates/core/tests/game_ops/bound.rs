//! A device's save binds no host path outside its browse roots, the game
//! folders: a tool parked on a native game that a kind change would bind,
//! and art, which the start copies into the sandbox. A device never
//! switches a sandbox to `library_rw`, asked or confirmed.

use podstage_core::error::Error;
use podstage_core::games::art;
use podstage_core::ops::games;
use podstage_core::run::Caller;
use podstage_proto::Code;
use podstage_testkit::covers;
use serde_json::json;

use super::common::*;
use super::desk::*;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n0000";

#[test]
fn test_a_kind_change_walks_the_tool_it_binds() {
    covers!("F-GAC-03");
    for outside in ["~/.ssh", "/srv/elsewhere"] {
        let f = fix(GAME_DIRS);
        let parked = new(json!({"name": "Example Game", "kind": "native",
                                "target": "~/Games/example/run.sh", "compat_tool": outside}));
        // Native binds no tool: taken.
        games::add(&f.ctx(), device(), parked).unwrap();
        let before = config_text(&f);
        for kind in ["umu", "proton"] {
            let req = patch(json!({"kind": kind, "prefix_mode": "parallel"}));
            let e = games::save(&f.ctx(), device(), &gid("example-game"), req).unwrap_err();
            assert_eq!(e.code, Code::LocalOnly, "{outside} {kind}: {e:?}");
            assert_eq!(config_text(&f), before);
        }
        // The local caller is not bounded.
        let req = patch(json!({"kind": "umu", "prefix_mode": "parallel"}));
        games::save(&f.ctx(), local(), &gid("example-game"), req).unwrap();
    }
    // A tool inside the game folders follows the kind change.
    let f = fix(GAME_DIRS);
    let parked = new(json!({"name": "Example Game", "kind": "native",
                            "target": "~/Games/example/run.sh",
                            "compat_tool": "~/Games/tools/GE-Proton"}));
    games::add(&f.ctx(), device(), parked).unwrap();
    let req = patch(json!({"kind": "umu", "prefix_mode": "parallel"}));
    games::save(&f.ctx(), device(), &gid("example-game"), req).unwrap();
}

#[test]
fn test_a_device_art_value_stays_in_the_roots_or_the_artwork_folder() {
    covers!("F-GAC-02", "F-GAC-03");
    for outside in [
        "~/.ssh/grid.png",
        "~/Pictures/grid.png",
        "/srv/elsewhere/grid.png",
    ] {
        let f = fix(GAME_DIRS);
        let before = config_text(&f);
        let req = new(
            json!({"name": "Example Game", "target": "~/Games/example/Example.exe",
                             "compat_tool": "GE-Proton9-20", "art": {"hero": outside}}),
        );
        let e = games::add(&f.ctx(), device(), req.clone()).unwrap_err();
        assert!(fields(&e).get("art.hero").is_some(), "{outside}: {e:?}");
        assert_eq!(config_text(&f), before);
        // The local caller is not bounded, and a device save that leaves
        // the value as it is does not walk it.
        games::add(&f.ctx(), local(), req).unwrap();
        let req = patch(json!({"args": "-dx11"}));
        games::save(&f.ctx(), device(), &gid("example-game"), req).unwrap();
        let req = patch(json!({"art": {"hero": outside, "grid": outside}}));
        let e = games::save(&f.ctx(), device(), &gid("example-game"), req).unwrap_err();
        let got = fields(&e);
        assert!(
            got.get("art.grid").is_some() && got.get("art.hero").is_none(),
            "{got}"
        );
    }
    // Inside the game folders, and the game's staged upload in the data
    // folder.
    let f = fix(GAME_DIRS);
    let staged = art::stage(&f.ctx(), &gid("example-game"), "grid", PNG).unwrap();
    let req = new(
        json!({"name": "Example Game", "target": "~/Games/example/Example.exe",
                         "compat_tool": "GE-Proton9-20",
                         "art": {"grid": staged.to_str().unwrap(),
                                 "hero": "~/Games/example/hero.png"}}),
    );
    games::add(&f.ctx(), device(), req).unwrap();
    let stored = raw(&f, "example-game").art.grid;
    assert!(stored.contains("_shared"), "{stored}");
    // A stored picture named again is taken too.
    let req = patch(json!({"art": {"wide": stored}}));
    games::save(&f.ctx(), device(), &gid("example-game"), req).unwrap();
}

#[test]
fn test_a_device_never_switches_a_sandbox_to_library_rw() {
    covers!("F-DEV-07", "R-GAM-10");
    // A save that keeps the take-over in place: asked or confirmed, a
    // device is refused before the question, nothing written. The refusal
    // names the sandboxes the host's question names, so the page can say
    // which ones to switch at the host.
    let f = fix(TAKEOVER);
    let before = config_text(&f);
    let id = gid("demo-racer");
    let rename = |confirm| patch(json!({"name": "Demo Racer Deluxe", "confirm": confirm}));
    let asked = games::save(
        &f.ctx(),
        Caller::Local,
        &id,
        rename(json!(["new_shortcut_id"])),
    );
    let switching = sandboxes(&asked.unwrap_err(), Code::ConfirmNeeded);
    for confirm in [
        json!(["new_shortcut_id"]),
        json!(["new_shortcut_id", "library_rw"]),
    ] {
        let e = games::save(&f.ctx(), device(), &id, rename(confirm)).unwrap_err();
        assert_eq!(sandboxes(&e, Code::LocalOnly), switching);
    }
    assert_eq!(config_text(&f), before);

    // A batch row taken over in place: refused for the whole batch.
    let f = fix("");
    let mut d = Desk::new(&f);
    d.set(&[racer()]);
    d.started(RACER_ID);
    let before = config_text(&f);
    let asked = games::check_batch(
        &f.ctx(),
        Caller::Local,
        &batch(&[(RACER_ID, "desktop")], &[]),
    );
    let switching = sandboxes(&asked.unwrap_err(), Code::ConfirmNeeded);
    for confirm in [&[][..], &["library_rw"][..]] {
        let req = batch(&[(RACER_ID, "desktop")], confirm);
        let checked = games::check_batch(&f.ctx(), device(), &req).unwrap_err();
        assert_eq!(sandboxes(&checked, Code::LocalOnly), switching);
        let added = games::batch_add(&f.ctx(), device(), req, &Quiet).unwrap_err();
        assert_eq!(sandboxes(&added, Code::LocalOnly), switching);
    }
    assert_eq!(config_text(&f), before);
    // Left to its default the row is a copy, open to a device.
    let res = games::batch_add(&f.ctx(), device(), batch(&[(RACER_ID, "")], &[]), &Quiet).unwrap();
    assert_eq!(res.added_items.len(), 1, "{res:?}");
    assert!(res.library_rw.is_empty());
    assert!(cfg(&f).sandboxes.iter().all(|s| !s.library_rw));
}

/// The `sandboxes` extra of `e`, which must be `code`; never empty.
fn sandboxes(e: &Error, code: Code) -> serde_json::Value {
    assert_eq!(e.code, code, "{e:?}");
    let names = e.extra.get("sandboxes").cloned().unwrap_or_default();
    assert!(names.as_array().is_some_and(|a| !a.is_empty()), "{e:?}");
    names
}
