//! games.add: the id, the kept data of a removed game, the defaults, the
//! device's reach and the text rules.

use podstage_core::ops::games;
use podstage_proto::Code;
use podstage_proto::api::GameNew;
use podstage_testkit::covers;
use serde_json::json;

use crate::common::*;

#[test]
fn test_id_with_leftover_data_needs_the_explicit_choice() {
    covers!("F-GAC-02", "T-GAM-06");
    let f = fix(EXAMPLE);
    make_prefix(&f.s("demo-racer"), "kept");
    let before = config_text(&f);
    let mut req = proton("Demo Racer");
    req.id = Some("demo-racer".into());
    let e = games::add(&f.ctx(), local(), req.clone()).unwrap_err();
    assert_eq!(e.code, Code::IdHasData, "{e:?}");
    assert!(e.detail.contains("adopt_data"), "{}", e.detail);
    assert_eq!(config_text(&f), before);

    // adopt_data goes with an explicit id.
    let mut derived = proton("Demo Racer");
    derived.adopt_data = true;
    let e = games::add(&f.ctx(), local(), derived).unwrap_err();
    assert!(fields(&e).get("adopt_data").is_some(), "{e:?}");

    // A listed id is a field error, adopted or not.
    let mut taken = proton("Other");
    taken.id = Some("example-game".into());
    taken.adopt_data = true;
    let e = games::add(&f.ctx(), local(), taken).unwrap_err();
    assert!(fields(&e).get("id").is_some(), "{e:?}");

    req.adopt_data = true;
    let saved = games::add(&f.ctx(), local(), req).unwrap();
    assert_eq!(saved.game.id.as_str(), "demo-racer");
}

#[test]
fn test_derived_id_skips_ids_with_leftover_data() {
    covers!("F-GAC-02", "T-GAM-06");
    let f = fix(EXAMPLE);
    put(&f.data().join("saves/stream-a/demo-racer/marker"), "kept");
    let saved = games::add(&f.ctx(), local(), proton("Demo Racer")).unwrap();
    assert_eq!(saved.game.id.as_str(), "demo-racer-2");
    // A reserved word is never an id.
    let saved = games::add(&f.ctx(), local(), proton("Leftover")).unwrap();
    assert_ne!(saved.game.id.as_str(), "leftover");
    assert!(
        saved.game.id.as_str().starts_with("leftover-"),
        "{:?}",
        saved.game.id
    );
    // An explicit reserved id is a field error.
    let mut req = proton("Batch");
    req.id = Some("batch".into());
    let e = games::add(&f.ctx(), local(), req).unwrap_err();
    assert!(fields(&e).get("id").is_some(), "{e:?}");
}

#[test]
fn test_adopted_data_is_found_unchanged() {
    covers!("F-GAC-02", "R-GAM-22");
    let f = fix(EXAMPLE);
    make_prefix(&f.s("demo-racer"), "kept");
    put(&f.data().join("saves/_shared/demo-racer/marker"), "vault");
    put(
        &f.data().join("own/stream-a/demo-racer/settings.ini"),
        "own",
    );
    let before = (
        files(&f.game_dir("demo-racer")),
        files(&f.data().join("saves")),
        files(&f.data().join("own")),
    );
    let listed = games::leftover(&f.ctx(), local()).unwrap().games;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].id.as_str(), "demo-racer");
    assert_eq!((listed[0].vaults, listed[0].own_files), (1, 1));
    assert!(listed[0].prefix_bytes.is_some_and(|b| b > 0), "{listed:?}");

    let mut req = proton("Demo Racer");
    req.id = Some("demo-racer".into());
    req.adopt_data = true;
    req.prefix_mode = Some(podstage_proto::api::PrefixMode::Shared);
    games::add(&f.ctx(), local(), req).unwrap();
    let after = (
        files(&f.game_dir("demo-racer")),
        files(&f.data().join("saves")),
        files(&f.data().join("own")),
    );
    assert_eq!(after, before);
    assert_eq!(marker(&f.s("demo-racer")).as_deref(), Some("kept"));
    assert!(games::leftover(&f.ctx(), local()).unwrap().games.is_empty());
}

#[test]
fn test_add_defaults_source_membership_and_pin() {
    covers!("F-GAC-02", "R-GAM-09", "T-GAM-30");
    let f = fix(EXAMPLE);
    let saved = games::add(&f.ctx(), local(), proton("Demo Racer")).unwrap();
    let g = raw(&f, "demo-racer");
    assert_eq!(g.source, "manual");
    assert_eq!(saved.game.appears_in.len(), 2);
    assert!(saved.game.hidden_in.is_empty());
    assert_eq!(saved.pinned, "");

    // A new shared proton game without a tool is pinned.
    let mut req = new(
        json!({"name": "Sample Quest", "target": "/srv/games/quest/Quest.exe",
                             "prefix_mode": "shared", "appears_in": ["stream-b"]}),
    );
    req.source = Some(podstage_proto::api::GameSource::Scan);
    let saved = games::add(&f.ctx(), local(), req).unwrap();
    assert_eq!(saved.pinned, "proton_experimental");
    let g = raw(&f, "sample-quest");
    assert_eq!(g.compat_tool, "proton_experimental");
    assert_eq!(g.source, "scan");
    assert_eq!(saved.game.hidden_in, [sid("stream-a")]);
}

#[test]
fn test_device_paths_stay_inside_the_game_folders() {
    covers!("F-GAC-02", "F-GAC-03", "F-DEV-07");
    let f = fix(&format!("{EXAMPLE}{GAME_DIRS}"));
    let before = config_text(&f);
    let req = new(
        json!({"name": "Demo Racer", "target": "/srv/games/racer/Racer.exe",
                         "mounts": ["/srv/games/racer"], "own_files": ["/srv/games/racer/a.ini"]}),
    );
    local_only(&games::add(&f.ctx(), device(), req.clone()).unwrap_err());
    // An own file is copied, never mounted: a field problem.
    let own = new(
        json!({"name": "Demo Racer", "target": "~/Games/racer/Racer.exe",
                         "own_files": ["/srv/games/racer/a.ini"]}),
    );
    let e = games::add(&f.ctx(), device(), own).unwrap_err();
    assert!(fields(&e).get("own_files[0]").is_some(), "{e:?}");
    assert_eq!(config_text(&f), before);
    // The local caller is not bounded by the game folders.
    games::add(&f.ctx(), local(), req).unwrap();
    // A device's save checks only what it changes.
    let saved = games::save(
        &f.ctx(),
        device(),
        &gid("demo-racer"),
        patch(json!({"args": "-windowed"})),
    )
    .unwrap();
    assert_eq!(saved.game.args, "-windowed");
}

#[test]
fn test_category_c_in_any_text_field_is_a_field_error() {
    covers!("R-GAM-05");
    let f = fix(EXAMPLE);
    let before = config_text(&f);
    let bad = "a\u{7}b";
    let req = new(
        json!({"name": "Demo Racer", "target": "/srv/games/racer/Racer.exe",
                         "args": bad, "workdir": bad, "env": {"DXVK_HUD": bad},
                         "mounts": [bad], "saves": [{"host": bad, "sandbox": bad}],
                         "own_files": [bad], "art": {"grid": bad}, "source_ref": bad,
                         "host_lock": bad, "compat_tool": bad, "prefix_path": bad}),
    );
    let e = games::add(&f.ctx(), local(), req).unwrap_err();
    let got = fields(&e);
    for key in [
        "args",
        "workdir",
        "env.DXVK_HUD",
        "mounts[0]",
        "saves[0].host",
        "saves[0].sandbox",
        "own_files[0]",
        "art.grid",
        "source_ref",
        "host_lock",
        "compat_tool",
        "prefix_path",
    ] {
        assert!(got.get(key).is_some(), "{key}: {got}");
    }
    let e = games::save(
        &f.ctx(),
        local(),
        &gid("example-game"),
        patch(json!({"mo2_start": "x\u{200b}"})),
    )
    .unwrap_err();
    assert!(fields(&e).get("mo2_start").is_some(), "{e:?}");
    assert_eq!(config_text(&f), before);
    assert!(files(&f.data().join("art")).is_empty());
}

/// Every field a session mounts from, one at a time, outside the game
/// folders: below the home (`~/Documents`, a dot folder), elsewhere on the
/// host, and a target that names a game folder itself (its folder, the
/// home, is what a session binds).
const OUTSIDE: [&str; 3] = ["~/Documents", "~/.ssh", "/srv/elsewhere"];

fn bound_requests(outside: &str) -> Vec<(&'static str, GameNew)> {
    let base = json!({"name": "Demo Racer", "kind": "umu",
                      "target": "~/Games/racer/Racer.exe", "workdir": "~/Games/racer",
                      "compat_tool": "~/Games/tools/GE-Proton", "prefix_mode": "desktop",
                      "prefix_path": "~/Games/racer/prefix"});
    let with = |key: &str, value: serde_json::Value| {
        let mut v = base.clone();
        v[key] = value;
        new(v)
    };
    vec![
        (
            "target",
            with("target", json!(format!("{outside}/Racer.exe"))),
        ),
        ("target folder", with("target", json!("~/Games"))),
        ("workdir", with("workdir", json!(outside))),
        ("compat_tool", with("compat_tool", json!(outside))),
        ("prefix_path", with("prefix_path", json!(outside))),
        ("mounts ro", with("mounts", json!([outside]))),
        (
            "mounts rw",
            with("mounts", json!([format!("{outside}:rw")])),
        ),
        (
            "saves.host",
            with(
                "saves",
                json!([{"host": outside, "sandbox": "${SANDBOX_HOME}/saves"}]),
            ),
        ),
    ]
}

#[test]
fn test_a_device_mounts_nothing_outside_the_game_folders() {
    covers!("F-GAC-02", "F-GAC-03", "F-DEV-07");
    for outside in OUTSIDE {
        for (what, req) in bound_requests(outside) {
            let f = fix(GAME_DIRS);
            let before = config_text(&f);
            let e = games::add(&f.ctx(), device(), req).unwrap_err();
            assert_eq!(e.code, Code::LocalOnly, "{outside} {what}: {e:?}");
            assert_eq!(config_text(&f), before, "{outside} {what}");
        }
    }
    // Inside the game folders a device's paths are taken.
    let f = fix(GAME_DIRS);
    let (_, inside) = bound_requests("~/Games/racer").swap_remove(2);
    games::add(&f.ctx(), device(), inside).unwrap();
}

#[test]
fn test_the_local_caller_mounts_any_host_path() {
    covers!("F-GAC-02", "F-GAC-03");
    for outside in OUTSIDE {
        for (what, req) in bound_requests(outside) {
            let f = fix(GAME_DIRS);
            games::add(&f.ctx(), local(), req)
                .unwrap_or_else(|e| panic!("{outside} {what}: {e:?}"));
        }
    }
}

#[test]
fn test_a_device_edit_moves_no_mounted_folder_outside_the_game_folders() {
    covers!("F-GAC-03", "F-DEV-07");
    let f = fix(GAME_DIRS);
    let entry = new(json!({"name": "Demo Racer", "kind": "umu",
                           "target": "~/Games/racer/Racer.exe", "prefix_mode": "desktop",
                           "compat_tool": "GE-Proton9-20",
                           "prefix_path": "~/Games/racer/prefix",
                           "saves": [{"host": "~/Games/racer/saves", "sandbox": ""}]}));
    games::add(&f.ctx(), device(), entry).unwrap();
    let id = gid("demo-racer");
    let before = config_text(&f);
    for req in [
        json!({"prefix_path": "~/Documents/prefix"}),
        json!({"saves": [{"host": "~/Documents/saves", "sandbox": ""}]}),
        json!({"prefix_path": "/srv/elsewhere"}),
    ] {
        let e = games::save(&f.ctx(), device(), &id, patch(req.clone())).unwrap_err();
        assert_eq!(e.code, Code::LocalOnly, "{req}: {e:?}");
        assert_eq!(config_text(&f), before, "{req}");
    }
    // Moved by the local caller, a device's later edit keeps it as it is.
    let moved = json!({"prefix_path": "~/Documents/prefix"});
    games::save(&f.ctx(), local(), &id, patch(moved)).unwrap();
    games::save(&f.ctx(), device(), &id, patch(json!({"args": "-dx11"}))).unwrap();
    // Within the game folders a device moves it.
    let back = json!({"prefix_path": "~/Games/racer/prefix2"});
    games::save(&f.ctx(), device(), &id, patch(back)).unwrap();
}

/// A synced pair whose session side no sandbox that shows the game has is
/// refused at add and at edit, field `saves[i].sandbox`, with the way to
/// write the sandbox home; nothing is written. A stored entry with such a
/// pair stays as it is through an edit of another field.
#[test]
fn test_save_pair_out_of_the_session_is_refused() {
    covers!("F-GAC-02", "F-GAC-03", "R-SAV-22");
    let f = fix("");
    let before = config_text(&f);
    let pair = |sandbox: &str| json!([{"host": "/srv/saves/racer", "sandbox": sandbox}]);
    let req = new(json!({
        "name": "Demo Racer",
        "kind": "native",
        "target": "/srv/games/racer/racer.sh",
        "save_sync": true,
        "saves": pair("~/.local/share/demo-racer"),
    }));
    let e = games::add(&f.ctx(), local(), req).unwrap_err();
    let home = f.w.paths().home.unwrap();
    assert_eq!(
        fields(&e)["saves[0].sandbox"],
        json!(format!(
            "{}/.local/share/demo-racer is not in the session, which has only the sandbox \
             home and the folders it mounts; ~ is the host home; write \
             ${{SANDBOX_HOME}}/.local/share/demo-racer for the sandbox home",
            home.display()
        ))
    );
    assert_eq!(config_text(&f), before);

    // Reachable: stored. An edit to an unreachable side is refused.
    let ok = new(json!({
        "name": "Demo Racer",
        "kind": "native",
        "target": "/srv/games/racer/racer.sh",
        "save_sync": true,
        "saves": pair("${SANDBOX_HOME}/.local/share/demo-racer"),
    }));
    let id = games::add(&f.ctx(), local(), ok).unwrap().game.id;
    let stored = config_text(&f);
    let e = games::save(
        &f.ctx(),
        local(),
        &id,
        patch(json!({"saves": pair("/srv/saves/racer")})),
    )
    .unwrap_err();
    assert!(
        fields(&e)["saves[0].sandbox"]
            .as_str()
            .is_some_and(|m| m.ends_with("write the sandbox home as ${SANDBOX_HOME}")),
        "{e:?}"
    );
    assert_eq!(config_text(&f), stored);

    // A stored entry with such a pair stays as it is through another edit.
    f.write_config(
        r#"
[[game]]
id = "example-game"
name = "Example Game"
kind = "native"
target = "/srv/games/example/example.sh"
prefix_mode = "none"
[[game.saves]]
host = "/srv/saves/example"
sandbox = "~/.local/share/example-game"
"#,
    );
    let rename = patch(json!({"name": "Example Game Two", "confirm": ["new_shortcut_id"]}));
    games::save(&f.ctx(), local(), &gid("example-game"), rename).unwrap();
    let text = config_text(&f);
    assert!(
        text.contains("sandbox = \"~/.local/share/example-game\""),
        "{text}"
    );
}
