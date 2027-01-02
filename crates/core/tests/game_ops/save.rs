//! games.save: the questions before any write, the library_rw switch, the
//! refusals of a save that would move a prefix, an edit while the game
//! runs, the merge of a cleared desktop prefix.

use podstage_core::games::{model, own};
use podstage_core::ops::games;
use podstage_proto::Code;
use podstage_proto::api::Confirm;
use podstage_testkit::{Chmod, covers};
use serde_json::json;

use super::common::*;

#[test]
fn test_confirm_needed_lists_open_codes_before_any_write() {
    covers!("R-GAM-26", "F-GAC-03", "T-GAM-28", "R-GAM-10");
    let f = fix(TAKEOVER);
    let before = config_text(&f);
    let id = gid("demo-racer");
    let rename = |confirm: serde_json::Value| {
        patch(json!({"name": "Demo Racer Deluxe", "confirm": confirm}))
    };
    let e = games::save(&f.ctx(), local(), &id, rename(json!([]))).unwrap_err();
    assert_eq!(e.code, Code::ConfirmNeeded, "{e:?}");
    assert_eq!(e.extra["confirm"], json!(["new_shortcut_id", "library_rw"]));
    assert_eq!(e.extra["sandboxes"], json!(["stream-a", "stream-b"]));
    assert!(
        e.detail
            .starts_with("new_shortcut_id: Steam sees a new game"),
        "{}",
        e.detail
    );
    assert_eq!(config_text(&f), before);

    // One answered, the other stays open.
    let e = games::save(&f.ctx(), local(), &id, rename(json!(["new_shortcut_id"]))).unwrap_err();
    assert_eq!(e.extra["confirm"], json!(["library_rw"]));
    assert_eq!(config_text(&f), before);

    // A refusal of the request comes before the question.
    let bad = patch(json!({"name": "Demo Racer Deluxe", "workdir": "relative/dir"}));
    let e = games::save(&f.ctx(), local(), &id, bad).unwrap_err();
    assert!(fields(&e).get("workdir").is_some(), "{e:?}");

    let saved = games::save(
        &f.ctx(),
        local(),
        &id,
        rename(json!(["new_shortcut_id", "library_rw"])),
    )
    .unwrap();
    assert!(saved.new_shortcut_id);
    assert_eq!(saved.library_rw, [sid("stream-a"), sid("stream-b")]);
    assert_eq!(raw(&f, "demo-racer").name, "Demo Racer Deluxe");

    // Arguments keep the shortcut id: nothing to ask.
    let f = fix(EXAMPLE);
    let saved = games::save(
        &f.ctx(),
        local(),
        &gid("example-game"),
        patch(json!({"args": "-dx11"})),
    )
    .unwrap();
    assert!(!saved.new_shortcut_id);
}

#[test]
fn test_unknown_confirm_code_is_a_field_error() {
    covers!("R-GAM-26");
    let codes = games::confirm_codes(&["library_rw".into(), "autostart_moves".into()]).unwrap();
    assert_eq!(codes, [Confirm::LibraryRw, Confirm::AutostartMoves]);
    let e = games::confirm_codes(&["new_shortcut_id".into(), "move_it".into()]).unwrap_err();
    let got = fields(&e);
    let why = got["confirm"].as_str().unwrap();
    assert!(why.contains("move_it"), "{why}");
    assert!(
        why.contains("new_shortcut_id, autostart_moves, library_rw"),
        "{why}"
    );

    // Each write answers it as a field error, before anything else.
    let f = fix(EXAMPLE);
    let before = config_text(&f);
    let bad = json!(["new_shortcut_id", "move_it"]);
    let mut req = proton("Demo Racer");
    req.confirm = serde_json::from_value(bad.clone()).unwrap();
    let e = games::add(&f.ctx(), local(), req).unwrap_err();
    assert!(fields(&e).get("confirm").is_some(), "{e:?}");
    let req = patch(json!({"name": "Example Game Deluxe", "confirm": bad}));
    let e = games::save(&f.ctx(), local(), &gid("example-game"), req).unwrap_err();
    assert!(fields(&e).get("confirm").is_some(), "{e:?}");
    let req = member(json!({"autostart": true, "confirm": ["move_it"]}));
    let e = games::set_membership(
        &f.ctx(),
        local(),
        &sid("stream-a"),
        &gid("example-game"),
        req,
    )
    .unwrap_err();
    assert!(fields(&e).get("confirm").is_some(), "{e:?}");
    assert_eq!(config_text(&f), before);
}

#[test]
fn test_library_rw_question_and_switch() {
    covers!("R-GAM-10", "T-GAM-31", "F-GAC-02");
    let f = fix("");
    let home = f.ctx().paths.home.unwrap();
    podstage_testkit::put(home.join("Games/racer/Racer.exe"), b"MZ");
    let req = new(
        json!({"name": "Demo Racer", "target": "~/Games/racer/Racer.exe",
                         "compat_tool": "proton_experimental", "prefix_mode": "desktop",
                         "prefix_path": "/srv/steam/steamapps/compatdata/4000",
                         "appears_in": ["stream-a"]}),
    );
    let e = games::add(&f.ctx(), local(), req.clone()).unwrap_err();
    assert_eq!(e.code, Code::ConfirmNeeded, "{e:?}");
    assert_eq!(e.extra["confirm"], json!(["library_rw"]));
    assert_eq!(e.extra["sandboxes"], json!(["stream-a"]));
    assert!(cfg(&f).games.is_empty());

    let mut req = req;
    req.confirm = Some(vec!["library_rw".into()]);
    let saved = games::add(&f.ctx(), local(), req).unwrap();
    assert_eq!(saved.library_rw, [sid("stream-a")]);
    let c = cfg(&f);
    assert!(c.sandboxes[0].library_rw);
    assert!(!c.sandboxes[1].library_rw);
    let a = &saved.game.appears_in[0];
    assert_eq!((a.sandbox.as_str(), a.left_out.as_str()), ("stream-a", ""));

    // Shown in stream-b by membership, which asks nothing: the list says
    // why the start leaves it out there.
    games::set_membership(
        &f.ctx(),
        local(),
        &sid("stream-b"),
        &gid("demo-racer"),
        member(json!({"shown": true})),
    )
    .unwrap();
    let g = games::get(&f.ctx(), local(), &gid("demo-racer")).unwrap();
    let b = g
        .appears_in
        .iter()
        .find(|a| a.sandbox.as_str() == "stream-b")
        .unwrap();
    assert!(b.left_out.contains("library_rw"), "{}", b.left_out);

    // A save while one sandbox needs it asks for that one.
    let e = games::save(
        &f.ctx(),
        local(),
        &gid("demo-racer"),
        patch(json!({"args": "-safe"})),
    )
    .unwrap_err();
    assert_eq!(e.extra["sandboxes"], json!(["stream-b"]));
}

#[test]
fn test_save_refuses_a_change_that_would_move_the_prefix() {
    covers!("R-GAM-05", "F-GAC-03");
    let f = fix(EXAMPLE);
    let before = config_text(&f);
    let id = gid("example-game");
    let e = games::save(
        &f.ctx(),
        local(),
        &id,
        patch(json!({"prefix_mode": "shared"})),
    )
    .unwrap_err();
    assert!(fields(&e).get("prefix_mode").is_some(), "{e:?}");
    let e = games::save(
        &f.ctx(),
        local(),
        &id,
        patch(json!({"compat_tool": "SteamLinuxRuntime_Sniper"})),
    )
    .unwrap_err();
    assert!(fields(&e).get("compat_tool").is_some(), "{e:?}");
    assert_eq!(config_text(&f), before);

    // A switch that stopped half way holds every change of the prefix.
    f.plant(
        "example-game",
        &json!({"op": "to_shared", "game": "example-game"}),
    );
    let e = games::save(
        &f.ctx(),
        local(),
        &id,
        patch(json!({"name": "Example Game Deluxe", "confirm": ["new_shortcut_id"]})),
    )
    .unwrap_err();
    assert_eq!(e.code, Code::MoveUnfinished, "{e:?}");
    assert_eq!(config_text(&f), before);
    // A change that leaves the prefix alone is saved.
    games::save(&f.ctx(), local(), &id, patch(json!({"args": "-dx11"}))).unwrap();
}

#[test]
fn test_edit_while_the_game_runs_applies_at_the_next_start() {
    covers!("R-GAM-25", "F-GAC-03");
    let f = fix(EXAMPLE);
    f.session_runs("stream-a");
    let saved = games::save(
        &f.ctx(),
        local(),
        &gid("example-game"),
        patch(json!({"args": "-dx11", "mo2_start": ""})),
    )
    .unwrap();
    assert_eq!(saved.game.args, "-dx11");
    assert_eq!(raw(&f, "example-game").args, "-dx11");
    games::set_membership(
        &f.ctx(),
        local(),
        &sid("stream-a"),
        &gid("example-game"),
        member(json!({"autostart": true})),
    )
    .unwrap();
}

#[test]
fn test_clearing_the_desktop_prefix_drops_desktop_appid() {
    covers!("R-GAM-11");
    let f = fix(TAKEOVER);
    let c = cfg(&f);
    let stored = raw(&f, "demo-racer");
    let cleared = patch(json!({"prefix_path": "", "prefix_mode": "parallel"}));
    let merged = model::merged(&c, Some(&stored), &cleared).unwrap();
    assert_eq!(merged.desktop_appid, 0);
    let named = patch(json!({"prefix_path": "", "prefix_mode": "parallel", "desktop_appid": 4000}));
    assert_eq!(
        model::merged(&c, Some(&stored), &named)
            .unwrap()
            .desktop_appid,
        4000
    );
    let kept = patch(json!({"args": "-safe"}));
    assert_eq!(
        model::merged(&c, Some(&stored), &kept)
            .unwrap()
            .desktop_appid,
        4000
    );
}

#[test]
fn test_save_drops_the_own_copies_of_removed_own_files() {
    covers!("F-GAC-03");
    let with_own = format!(
        "{EXAMPLE}own_files = [\"~/Documents/Example/a.ini\", \"~/Documents/Example/b.ini\"]\n"
    );
    let f = fix(&with_own);
    let ctx = f.ctx();
    let id = gid("example-game");
    let hosts = f.game("example-game").own_files;
    let copy = |s: &str, host: &std::path::Path| own::copy_path(&ctx.paths, &sid(s), &id, host);
    for s in ["stream-a", "stream-b"] {
        for host in &hosts {
            put(copy(s, host), "edited in the sandbox");
        }
    }
    let keep_a = patch(json!({"own_files": ["~/Documents/Example/a.ini"]}));
    let saved = games::save(&ctx, local(), &id, keep_a).unwrap();
    assert_eq!(saved.dropped_own, [hosts[1].to_string_lossy().into_owned()]);
    assert!(saved.own_errors.is_empty(), "{saved:?}");
    for s in ["stream-a", "stream-b"] {
        assert!(
            exists(&copy(s, &hosts[0])),
            "{s}: a listed file's copy went"
        );
        assert!(
            !exists(&copy(s, &hosts[1])),
            "{s}: the dropped file's copy stayed"
        );
    }

    // A copy that cannot be deleted is reported per sandbox; the write stays.
    let folder = copy("stream-b", &hosts[0]).parent().unwrap().to_path_buf();
    let closed = Chmod::set(&folder, 0o555);
    let none = patch(json!({"own_files": []}));
    let saved = games::save(&ctx, local(), &id, none).unwrap();
    drop(closed);
    assert_eq!(saved.dropped_own, [hosts[0].to_string_lossy().into_owned()]);
    assert_eq!(saved.own_errors.len(), 1, "{saved:?}");
    assert!(saved.own_errors[0].starts_with("stream-b: "), "{saved:?}");
    assert!(raw(&f, "example-game").own_files.is_empty());
    assert!(!exists(&copy("stream-a", &hosts[0])));
}
