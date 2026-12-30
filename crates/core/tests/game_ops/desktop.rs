//! Leaving the desktop's prefix: a save returns a game to the
//! mode it had before desktop, which `prefix_base` keeps; the other mode
//! goes through set_prefix.

use podstage_core::config::{self, PrefixBase, PrefixMode};
use podstage_core::ops::games;
use podstage_proto::Code;
use podstage_testkit::covers;
use serde_json::json;

use super::common::*;

fn shared(games: &str) -> String {
    games.replace("prefix_mode = \"parallel\"", "prefix_mode = \"shared\"")
}

fn enter(f: &Fix) {
    let req = patch(json!({"prefix_mode": "desktop", "prefix_path": "/srv/steam/compatdata/7"}));
    games::save(&f.ctx(), local(), &gid("example-game"), req).unwrap();
    assert_eq!(raw(f, "example-game").prefix_mode, PrefixMode::Desktop);
}

fn leave(f: &Fix, mode: &str) -> podstage_core::error::Result<podstage_proto::api::GameSaved> {
    let req = patch(json!({"prefix_mode": mode, "prefix_path": ""}));
    games::save(&f.ctx(), local(), &gid("example-game"), req)
}

#[test]
fn test_leaving_desktop_toward_the_other_mode_is_refused() {
    covers!("R-GAM-05", "F-GAC-03");
    for (from, other) in [("parallel", "shared"), ("shared", "parallel")] {
        let f = fix(&EXAMPLE.replace("\"parallel\"", &format!("\"{from}\"")));
        enter(&f);
        let (base, mode) = if from == "parallel" {
            (PrefixBase::Parallel, PrefixMode::Parallel)
        } else {
            (PrefixBase::Shared, PrefixMode::Shared)
        };
        assert_eq!(raw(&f, "example-game").prefix_base, base, "{from}");
        let before = config_text(&f);
        let e = leave(&f, other).unwrap_err();
        let why = fields(&e)["prefix"].as_str().unwrap_or_default().to_owned();
        assert!(
            why.contains("set_prefix") && why.contains(from),
            "{from}: {why}"
        );
        assert_eq!(config_text(&f), before);
        // Back to the stored base: taken, and the base is no longer kept.
        let saved = leave(&f, from).unwrap();
        let g = raw(&f, "example-game");
        assert_eq!(g.prefix_mode, mode);
        assert_eq!(g.prefix_base, PrefixBase::Shared);
        assert_eq!(saved.game.prefix_path, "");
    }
}

#[test]
fn test_leaving_desktop_returns_to_the_stored_base() {
    covers!("R-GAM-05", "F-GAC-03");
    for (games, mode) in [
        (EXAMPLE.to_owned(), PrefixMode::Parallel),
        (shared(EXAMPLE), PrefixMode::Shared),
    ] {
        let f = fix(&games);
        enter(&f);
        let base = raw(&f, "example-game").prefix_base;
        // A save that stays in desktop keeps the base.
        let req = patch(json!({"args": "-dx11", "prefix_path": "/srv/steam/compatdata/8"}));
        games::save(&f.ctx(), local(), &gid("example-game"), req).unwrap();
        assert_eq!(raw(&f, "example-game").prefix_base, base);
        leave(
            &f,
            if mode == PrefixMode::Parallel {
                "parallel"
            } else {
                "shared"
            },
        )
        .unwrap();
        assert_eq!(raw(&f, "example-game").prefix_mode, mode);
        assert!(!config_text(&f).contains("prefix_base"));
    }
}

#[test]
fn test_a_game_added_as_desktop_leaves_to_shared() {
    covers!("R-GAM-05", "F-GAC-02");
    let f = fix("");
    let req = new(
        json!({"name": "Example Game", "target": "/srv/games/example/Example.exe",
                         "compat_tool": "GE-Proton9-20", "prefix_mode": "desktop",
                         "prefix_path": "/srv/steam/compatdata/7"}),
    );
    games::add(&f.ctx(), local(), req).unwrap();
    assert_eq!(raw(&f, "example-game").prefix_base, PrefixBase::Shared);
    assert!(!config_text(&f).contains("prefix_base"));
    let e = leave(&f, "parallel").unwrap_err();
    assert!(fields(&e).get("prefix").is_some(), "{e:?}");
    leave(&f, "shared").unwrap();
    assert_eq!(raw(&f, "example-game").prefix_mode, PrefixMode::Shared);
}

#[test]
fn test_prefix_base_in_a_hand_edited_config() {
    covers!("R-GAM-05");
    let desktop = "\n[[game]]\nid = \"example-game\"\nname = \"Example Game\"\nkind = \"proton\"\n\
                   target = \"/srv/games/example/Example.exe\"\ncompat_tool = \"GE-Proton9-20\"\n\
                   prefix_mode = \"desktop\"\nprefix_path = \"/srv/steam/compatdata/7\"\n";
    // Without the key: base shared.
    let f = fix(desktop);
    assert_eq!(raw(&f, "example-game").prefix_base, PrefixBase::Shared);
    // Written by hand: read.
    f.write_config(&format!("{desktop}prefix_base = \"parallel\"\n"));
    assert_eq!(raw(&f, "example-game").prefix_base, PrefixBase::Parallel);
    assert!(config_text(&f).contains("prefix_base = \"parallel\""));
    // A value the key does not take is a config problem.
    for bad in ["desktop", "own"] {
        f.write_config(&format!("{desktop}prefix_base = \"{bad}\"\n"));
        let e = config::load(&f.ctx()).unwrap_err();
        assert_eq!(e.code, Code::ConfigInvalid, "{bad}: {e:?}");
        assert!(format!("{e:?}").contains("prefix_base"), "{e:?}");
    }
}
