//! games.membership and the list's view per sandbox.

use podstage_core::config;
use podstage_core::ops::games;
use podstage_proto::Code;
use podstage_proto::api::EntryStatus;
use podstage_testkit::covers;
use serde_json::json;

use super::common::*;

fn both() -> Fix {
    fix(&format!("{EXAMPLE}{QUEST}"))
}

#[test]
fn test_hiding_in_the_last_sandbox_refused() {
    covers!("R-GAM-07", "F-GAC-04");
    let f = both();
    let id = gid("example-game");
    let hide = member(json!({"shown": false}));
    let saved =
        games::set_membership(&f.ctx(), local(), &sid("stream-a"), &id, hide.clone()).unwrap();
    assert_eq!(saved.game.hidden_in, [sid("stream-a")]);
    let before = config_text(&f);
    let e =
        games::set_membership(&f.ctx(), local(), &sid("stream-b"), &id, hide.clone()).unwrap_err();
    assert_eq!(e.code, Code::LastSandbox, "{e:?}");
    assert_eq!(config_text(&f), before);
    // appears_in [] of a save is the same refusal as a field error.
    let e = games::save(&f.ctx(), local(), &id, patch(json!({"appears_in": []}))).unwrap_err();
    assert!(fields(&e).get("appears_in").is_some(), "{e:?}");
    let e = games::save(
        &f.ctx(),
        local(),
        &id,
        patch(json!({"appears_in": ["stream-c"]})),
    )
    .unwrap_err();
    assert!(fields(&e).get("appears_in").is_some(), "{e:?}");
    // Unknown sandbox or game.
    let e =
        games::set_membership(&f.ctx(), local(), &sid("stream-c"), &id, hide.clone()).unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    let e = games::set_membership(
        &f.ctx(),
        local(),
        &sid("stream-a"),
        &gid("demo-racer"),
        hide,
    )
    .unwrap_err();
    assert_eq!(e.code, Code::NotFound);
}

#[test]
fn test_hiding_clears_autostart() {
    covers!("R-GAM-07", "R-GAM-08", "F-GAC-04");
    let f = both();
    let a = sid("stream-a");
    let on = member(json!({"autostart": true}));
    let saved =
        games::set_membership(&f.ctx(), local(), &a, &gid("example-game"), on.clone()).unwrap();
    assert_eq!(saved.autostart_from, "");
    let shown = &saved.game.appears_in[0];
    assert!(shown.autostart);
    // A missing start file outranks the autostart.
    assert_eq!(shown.status, EntryStatus::PathMissing);

    // Another game asks before it takes the autostart over.
    let before = config_text(&f);
    let e = games::set_membership(&f.ctx(), local(), &a, &gid("sample-quest"), on).unwrap_err();
    assert_eq!(e.code, Code::ConfirmNeeded, "{e:?}");
    assert_eq!(e.extra["confirm"], json!(["autostart_moves"]));
    assert_eq!(e.extra["autostart_from_name"], json!("Example Game"));
    assert_eq!(config_text(&f), before);
    let moved = member(json!({"autostart": true, "confirm": ["autostart_moves"]}));
    let saved = games::set_membership(&f.ctx(), local(), &a, &gid("sample-quest"), moved).unwrap();
    assert_eq!(saved.autostart_from, "example-game");

    // Hiding clears it; a hidden game cannot autostart.
    let hide = member(json!({"shown": false}));
    games::set_membership(&f.ctx(), local(), &a, &gid("sample-quest"), hide).unwrap();
    let sc = cfg(&f).sandboxes.into_iter().next().unwrap();
    assert_eq!(sc.autostart_game, None);
    let e = games::set_membership(
        &f.ctx(),
        local(),
        &a,
        &gid("sample-quest"),
        member(json!({"autostart": true})),
    )
    .unwrap_err();
    assert!(fields(&e).get("autostart").is_some(), "{e:?}");
    // A save's appears_in hides as well, and clears the autostart.
    games::set_membership(
        &f.ctx(),
        local(),
        &sid("stream-b"),
        &gid("example-game"),
        member(json!({"autostart": true})),
    )
    .unwrap();
    games::save(
        &f.ctx(),
        local(),
        &gid("example-game"),
        patch(json!({"appears_in": ["stream-a"]})),
    )
    .unwrap();
    let sb = cfg(&f).sandboxes.into_iter().nth(1).unwrap();
    assert_eq!(sb.autostart_game, None);
    assert_eq!(sb.hidden_games, [gid("example-game")]);
}

#[test]
fn test_a_game_takes_the_start_from_a_steam_game() {
    covers!("F-GAC-04", "F-STM-02");
    let f = both();
    let a = sid("stream-a");
    config::update(&f.ctx(), |c| {
        c.sandboxes[0].autostart_app = Some(1001);
        Ok(())
    })
    .unwrap();
    let on = member(json!({"autostart": true}));
    games::set_membership(&f.ctx(), local(), &a, &gid("example-game"), on).unwrap();
    let sc = cfg(&f).sandboxes.into_iter().next().unwrap();
    assert_eq!(sc.autostart_app, None);
    assert_eq!(sc.autostart_game, Some(gid("example-game")));
}

#[test]
fn test_list_shows_each_sandbox_and_the_derived_fields() {
    covers!("F-GAC-01");
    let takeover = TAKEOVER.replace("/srv/games", "~/Games");
    let f = fix(&format!("{EXAMPLE}{takeover}"));
    let home = f.ctx().paths.home.unwrap();
    podstage_testkit::put(home.join("Games/racer/Racer.exe"), b"MZ");
    let list = games::list(&f.ctx(), local()).unwrap().games;
    let ids: Vec<&str> = list.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(ids, ["example-game", "demo-racer"]);
    let example = &list[0];
    assert_eq!(example.sandbox_count, 2);
    // No Steam login in either HOME, and the start file is missing.
    assert_eq!(example.appears_in[0].status, EntryStatus::PathMissing);
    assert!(
        example.appears_in[0].left_out.starts_with("not installed"),
        "{example:?}"
    );
    assert!(!example.takes_over);
    assert!(!example.has_source);
    let racer = &list[1];
    assert!(racer.takes_over);
    assert_eq!(racer.prefix_shown, "/srv/steam/steamapps/compatdata/4000");
    // Steam's own Proton in an overlay sandbox: left out until library_rw.
    assert!(
        racer.appears_in[0].left_out.contains("library_rw"),
        "{racer:?}"
    );
    assert_eq!(
        games::get(&f.ctx(), local(), &gid("demo-racer")).unwrap(),
        list[1]
    );
    let e = games::get(&f.ctx(), local(), &gid("sample-quest")).unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    // A desktop entry stored without source_ref names its shortcut.
    let desktop = patch(json!({"source": "desktop-steam", "confirm": ["library_rw"]}));
    let saved = games::save(&f.ctx(), local(), &gid("demo-racer"), desktop).unwrap();
    assert!(saved.game.has_source);
}
