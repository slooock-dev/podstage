//! The journal rule (R-PFX-07): a journal that fails a row is refused
//! with nothing moved and leaves its game out naming the field; a
//! finished journal proves nothing through a stale entry and leaves no
//! game out; a change that fails keeps its reason; a folder another game's
//! list or journal names stays where it is, a refused journal's too.

use podstage_core::locks;
use podstage_core::prefix;
use podstage_proto::Code;
use podstage_testkit::{Tree, covers};
use serde_json::{Value, json};

use super::support::*;

fn s(p: &std::path::Path) -> String {
    p.to_str().unwrap().to_owned()
}

/// A valid to_shared of example-game from stream-a, stopped at the move.
fn shared_plan(f: &Fix) -> Value {
    let appid = f.game("example-game").appid();
    let root = format!("/home/player/.local/share/Steam/steamapps/compatdata/{appid}/pfx");
    json!({
        "op": "to_shared", "game": "example-game", "sandbox": "stream-a",
        "source": s(&f.p("stream-a", "example-game")), "method": "rename", "step": "move",
        "stamp": "20270115T080000Z", "replaced": "", "vault_replaced": "",
        "others": {"stream-b": s(&f.p("stream-b", "example-game"))},
        "kept": {}, "kept_why": {},
        "vaults": {"stream-a": s(&f.data().join("saves/stream-a/example-game")),
                   "stream-b": s(&f.data().join("saves/stream-b/example-game"))},
        "roots": {"stream-a": root, "stream-b": root},
        "new_root": s(&f.s("example-game").join("pfx")),
        "pin": "GE-Proton9-20", "kind": "proton", "count": 2,
        "at": "2027-01-15T08:00:00+00:00"
    })
}

fn set(mut v: Value, key: &str, value: Value) -> Value {
    v[key] = value;
    v
}

/// A change of one row of a valid journal.
type Edit = fn(&Fix, Value) -> Value;

#[test]
fn test_journal_path_outside_the_computed_folders_is_refused() {
    covers!("R-PFX-07", "R-PFX-02");
    let cases: Vec<(&str, Edit)> = vec![
        ("game", |_, v| set(v, "game", json!("demo-racer"))),
        ("stamp", |_, v| set(v, "stamp", json!("2027-01-15"))),
        ("op", |_, v| set(v, "op", json!("rename_all"))),
        ("step", |_, v| set(v, "step", json!("halfway"))),
        ("sandbox", |_, v| set(v, "sandbox", json!("stream-x"))),
        ("source", |_, v| {
            set(v, "source", json!("/srv/elsewhere/prefix"))
        }),
        ("source", |f, v| {
            let dotted = format!("{}/../4243", s(&f.p("stream-a", "example-game")));
            set(v, "source", json!(dotted))
        }),
        ("replaced", |f, v| {
            set(
                v,
                "replaced",
                json!(s(&f.game_dir("example-game").join("other"))),
            )
        }),
        ("vault_replaced", |_, v| {
            set(
                v,
                "vault_replaced",
                json!("/srv/vault.replaced-20270115T080000Z"),
            )
        }),
        ("others", |_, v| {
            set(v, "others", json!({"stream-b": "/srv/b"}))
        }),
        ("others", |f, v| {
            set(
                v,
                "others",
                json!({"stream-x": s(&f.p("stream-b", "example-game"))}),
            )
        }),
        ("kept", |f, v| {
            set(
                v,
                "kept",
                json!({"stream-a": s(&f.p("stream-a", "example-game"))}),
            )
        }),
        ("vaults", |f, v| {
            set(
                v,
                "vaults",
                json!({"stream-a": s(&f.data().join("saves/stream-a/demo-racer"))}),
            )
        }),
        ("roots", |_, mut v| {
            v["roots"]["stream-a"] = json!("/home/player/elsewhere");
            v
        }),
        ("new_root", |_, v| {
            set(v, "new_root", json!("/srv/prefix/pfx"))
        }),
        ("pin", |_, v| set(v, "pin", json!("tools/GE-Proton9-20"))),
        ("state_from", |_, v| set(v, "state_from", json!("stream-a"))),
        ("kind", |_, v| set(v, "kind", json!("windows"))),
        ("method", |_, v| {
            // A detach copies; it never moves the desktop's folder.
            let v = set(
                set(set(v, "op", json!("detach")), "sandbox", json!("")),
                "own",
                json!([]),
            );
            set(v, "own_files", json!([]))
        }),
        ("method", |_, v| set(v, "method", json!("teleport"))),
        ("own", |f, v| {
            let elsewhere = f.data().join("own/stream-a/demo-racer");
            let pair = [
                s(&elsewhere.join("0123456789ab-a.ini")),
                s(&elsewhere.join("0123456789ab-b.ini")),
            ];
            set(v, "own", json!([pair]))
        }),
        ("aside", |f, _| {
            // A to_parallel a session planted: it sets a folder of nobody's
            // aside.
            let foreign = s(&f.root().join("srv/foreign"));
            json!({
                "op": "to_parallel", "game": "example-game", "step": "move",
                "stamp": "20270115T080000Z", "kind": "proton",
                "aside": {foreign.clone(): format!("{foreign}.backup-20270115T080000Z")},
                "save_sync": null, "at": "2027-01-15T08:00:00+00:00"
            })
        }),
        ("copier", |f, v| {
            let dest = s(&f
                .game_dir("example-game")
                .join("../demo-racer/prefix.partial-20270115T080000000000Z"));
            set(v, "copier", json!({"pid": 77, "start": "1", "dest": dest}))
        }),
    ];
    for (field, edit) in cases {
        let f = fix(EXAMPLE);
        make_prefix(&f.p("stream-a", "example-game"), "from stream-a");
        make_prefix(&f.p("stream-b", "example-game"), "from stream-b");
        let planted = edit(&f, shared_plan(&f));
        f.plant("example-game", &planted);
        // The global lock's file, made by the first change.
        drop(locks::global(&f.ctx(), locks::Mode::Shared, locks::SESSION_WAIT).unwrap());
        let before = Tree::of(&f.data());
        let why = prefix::left_out(&f.ctx(), &f.game("example-game"))
            .unwrap_or_else(|| panic!("{field}: the game is not left out"));
        let path = s(&f.game_dir("example-game").join("switch.json"));
        assert!(why.contains(&path), "{field}: {why}");
        assert!(
            why.contains(field) || field == "game" || field == "op" || field == "step",
            "{field}: {why}"
        );
        assert!(
            why.contains("nothing moves until it is fixed"),
            "{field}: {why}"
        );
        let e = to_shared_of(&f, "example-game").unwrap_err();
        assert_eq!(e.code, Code::MoveUnfinished, "{field}: {e:?}");
        before.assert_same(&Tree::of(&f.data()));
    }
}

#[test]
fn test_finished_journal_with_a_stale_entry_keeps_the_game() {
    covers!("R-PFX-07");
    let f = fix(EXAMPLE);
    // Finished, and its others name a sandbox the config no longer has.
    let done = set(
        set(shared_plan(&f), "step", json!("done")),
        "others",
        json!({"stream-x": "/srv/gone"}),
    );
    f.plant("example-game", &done);
    assert_eq!(prefix::left_out(&f.ctx(), &f.game("example-game")), None);
    // A finished journal in the history that does not read proves nothing
    // and leaves nobody out either.
    put(
        f.game_dir("example-game")
            .join("journals/0000-bad-to_shared.json"),
        "{not json",
    );
    assert_eq!(prefix::left_out(&f.ctx(), &f.game("example-game")), None);
    // A commit whose change the config holds is finished too.
    f.write_config(&EXAMPLE.replace("\"parallel\"", "\"shared\""));
    f.plant(
        "example-game",
        &set(shared_plan(&f), "step", json!("commit")),
    );
    assert_eq!(prefix::left_out(&f.ctx(), &f.game("example-game")), None);
}

#[test]
fn test_unfinished_switch_that_fails_leaves_the_game_out_with_its_reason() {
    covers!("R-PFX-07", "R-PFX-02");
    let f = fix(EXAMPLE);
    make_prefix(&f.p("stream-a", "example-game"), "from stream-a");
    // S is there already and the journal names no place to keep it.
    make_prefix(&f.s("example-game"), "not this game's");
    f.plant("example-game", &shared_plan(&f));
    let e = to_shared_of(&f, "example-game").unwrap_err();
    assert_eq!(e.code, Code::PrefixChangeFailed, "{e:?}");
    assert!(e.detail.contains("both"), "{}", e.detail);
    let why = prefix::left_out(&f.ctx(), &f.game("example-game")).unwrap();
    assert!(
        why.starts_with("the prefix change stopped; run it again"),
        "{why}"
    );
    assert!(why.contains("both"), "{why}");
    assert_eq!(f.switch_json("example-game")["step"], "move");
    assert_eq!(
        marker(&f.s("example-game")).as_deref(),
        Some("not this game's")
    );
    assert_eq!(
        marker(&f.p("stream-a", "example-game")).as_deref(),
        Some("from stream-a")
    );
    // Another change of the game is refused meanwhile.
    let e = to_parallel_of(&f, "example-game", true).unwrap_err();
    assert_eq!(e.code, Code::MoveUnfinished);
}

#[test]
fn test_to_parallel_journal_naming_a_move_is_refused() {
    covers!("T-SAV-26", "R-PFX-07");
    for method in ["copy", "rename"] {
        let f = fix(&EXAMPLE.replace("\"parallel\"", "\"shared\""));
        make_prefix(&f.s("example-game"), "shared");
        let j = json!({
            "op": "to_parallel", "game": "example-game", "step": "move",
            "stamp": "20270115T080000Z", "kind": "proton", "method": method,
            "aside": {}, "save_sync": null, "at": "2027-01-15T08:00:00+00:00"
        });
        f.plant("example-game", &j);
        let why = prefix::left_out(&f.ctx(), &f.game("example-game")).unwrap();
        assert!(
            why.contains("names a move in a change that moves none"),
            "{why}"
        );
        let e = to_parallel_of(&f, "example-game", true).unwrap_err();
        assert_eq!(e.code, Code::MoveUnfinished);
        assert_eq!(marker(&f.s("example-game")).as_deref(), Some("shared"));
        // The journal stays as it was: it is the claim to fix.
        assert_eq!(f.switch_json("example-game"), j);
    }
}

#[test]
fn test_planted_to_parallel_sets_no_foreign_folder_aside() {
    covers!("R-PFX-07", "T-SAV-26");
    let f = fix(&EXAMPLE.replace("\"parallel\"", "\"shared\""));
    make_prefix(&f.s("example-game"), "shared");
    let foreign = f.root().join("srv/foreign");
    make_prefix(&foreign, "nobody's");
    // stream-b's own prefix as text with another stamp than the journal's.
    let b = f.p("stream-b", "example-game");
    make_prefix(&b, "from stream-b");
    for aside in [
        json!({s(&foreign): format!("{}.backup-20270115T080000Z", s(&foreign))}),
        json!({s(&b): format!("{}.backup-20270101T000000Z", s(&b))}),
    ] {
        let j = json!({
            "op": "to_parallel", "game": "example-game", "step": "move",
            "stamp": "20270115T080000Z", "kind": "proton", "aside": aside,
            "save_sync": null, "at": "2027-01-15T08:00:00+00:00"
        });
        f.plant("example-game", &j);
        let why = prefix::left_out(&f.ctx(), &f.game("example-game")).unwrap();
        assert!(why.contains("'aside'"), "{why}");
        let e = to_parallel_of(&f, "example-game", true).unwrap_err();
        assert_eq!(e.code, Code::MoveUnfinished, "{e:?}");
        assert_eq!(marker(&foreign).as_deref(), Some("nobody's"));
        assert_eq!(marker(&b).as_deref(), Some("from stream-b"));
        assert_eq!(f.switch_json("example-game"), j);
        assert_eq!(
            f.mode("example-game"),
            podstage_core::config::PrefixMode::Shared
        );
    }
}

#[test]
fn test_a_sandbox_rename_rewrites_the_keys_of_aside() {
    covers!("R-PFX-07", "R-SBX-02");
    let f = fix(&EXAMPLE.replace("\"parallel\"", "\"shared\""));
    make_prefix(&f.s("example-game"), "shared");
    let a = f.p("stream-a", "example-game");
    make_prefix(&a, "from stream-a");
    let stamp = "20270115T080000Z";
    let aside_of = |p: &std::path::Path| format!("{}.backup-{stamp}", s(p));
    // A to_parallel stopped before its move: stream-a's listed backup is
    // still to be set aside.
    f.plant(
        "example-game",
        &json!({
            "op": "to_parallel", "game": "example-game", "step": "move",
            "stamp": stamp, "kind": "proton", "aside": {s(&a): aside_of(&a)},
            "save_sync": null, "at": "2027-01-15T08:00:00+00:00"
        }),
    );
    put(
        f.game_dir("example-game").join("backups.json"),
        json!([{"path": s(&a), "sandbox": "stream-a", "why": "not chosen",
                 "size": 64, "measured": "2027-01-15T08:00:00+00:00"}])
        .to_string(),
    );
    podstage_core::sandbox::rename(&f.ctx(), &sid("stream-a"), &sid("stream-c")).unwrap();
    let moved = f.p("stream-c", "example-game");
    let after = f.switch_json("example-game");
    let pairs: Vec<(String, Value)> = after["aside"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    assert_eq!(pairs, vec![(s(&moved), json!(aside_of(&moved)))]);
    assert_eq!(f.backups("example-game")[0]["path"], s(&moved));
    // The rewritten journal passes its rows: the same switch, run again,
    // finishes it at the new place.
    to_parallel_of(&f, "example-game", true).unwrap();
    assert_eq!(f.switch_json("example-game")["step"], "done");
    let set_aside = std::path::PathBuf::from(aside_of(&moved));
    assert_eq!(marker(&set_aside).as_deref(), Some("from stream-a"));
    assert!(!exists(&moved));
    assert_eq!(f.backups("example-game")[0]["path"], s(&set_aside));
}

#[test]
fn test_a_rename_waits_for_a_stopped_change_that_names_the_sandbox() {
    covers!("R-PFX-07", "R-SBX-02");
    let f = fix(EXAMPLE);
    make_prefix(&f.p("stream-a", "example-game"), "from stream-a");
    make_prefix(&f.p("stream-b", "example-game"), "from stream-b");
    let j = shared_plan(&f);
    f.plant("example-game", &j);
    let homes = Tree::of(&f.data().join("homes"));
    // Renamed, stream-a would be no sandbox of the config, and the change
    // could not be finished.
    let e =
        podstage_core::sandbox::rename(&f.ctx(), &sid("stream-a"), &sid("stream-c")).unwrap_err();
    assert_eq!(e.code, Code::MoveUnfinished, "{e:?}");
    assert!(e.detail.contains("Example Game"), "{}", e.detail);
    homes.assert_same(&Tree::of(&f.data().join("homes")));
    assert_eq!(f.switch_json("example-game"), j);
    // stream-b is named by its rows (others, vaults, roots): the same.
    let e =
        podstage_core::sandbox::rename(&f.ctx(), &sid("stream-b"), &sid("stream-d")).unwrap_err();
    assert_eq!(e.code, Code::MoveUnfinished, "{e:?}");
    // Finished, the journal names nobody a rename could strand.
    f.plant("example-game", &set(j, "step", json!("done")));
    podstage_core::sandbox::rename(&f.ctx(), &sid("stream-b"), &sid("stream-d")).unwrap();
}

#[test]
fn test_a_delete_waits_for_a_stopped_change_that_names_the_sandbox() {
    covers!("R-PFX-07", "R-SBX-06");
    let f = fix(EXAMPLE);
    make_prefix(&f.p("stream-a", "example-game"), "from stream-a");
    make_prefix(&f.p("stream-b", "example-game"), "from stream-b");
    let j = shared_plan(&f);
    f.plant("example-game", &j);
    let homes = Tree::of(&f.data().join("homes"));
    // Deleted, the journal's rows would name no sandbox and a source
    // prefix in the HOME would go with it.
    for data in [true, false] {
        let e =
            podstage_core::sandbox::delete(&f.ctx(), &sid("stream-a"), data, &Quiet).unwrap_err();
        assert_eq!(e.code, Code::MoveUnfinished, "{e:?}");
        assert!(e.detail.contains("Example Game"), "{}", e.detail);
    }
    homes.assert_same(&Tree::of(&f.data().join("homes")));
    assert_eq!(f.switch_json("example-game"), j);
}

#[test]
fn test_another_games_backups_list_keeps_the_folder_in_place() {
    covers!("R-PFX-07");
    let f = fix(&format!("{EXAMPLE}{QUEST}"));
    let a = f.p("stream-a", "example-game");
    make_prefix(&a, "from stream-a");
    put(
        f.game_dir("sample-quest").join("backups.json"),
        json!([{"path": s(&a), "sandbox": "stream-a", "why": "not chosen",
                 "size": 64, "measured": "2027-01-15T08:00:00+00:00"}])
        .to_string(),
    );
    let report = to_shared_of(&f, "example-game");
    assert_eq!(marker(&a).as_deref(), Some("from stream-a"), "{report:?}");
    assert_eq!(marker(&f.s("example-game")), None, "{report:?}");
}

#[test]
fn test_another_games_refused_journal_stops_the_move() {
    covers!("R-PFX-07");
    let f = fix(&format!("{EXAMPLE}{QUEST}"));
    let a = f.p("stream-a", "example-game");
    make_prefix(&a, "from stream-a");
    make_prefix(&f.p("stream-b", "example-game"), "from stream-b");
    f.plant("example-game", &shared_plan(&f));
    // Finished, and refused by its rows (no such game, no such sandbox): it
    // still names stream-a's folder.
    f.plant(
        "sample-quest",
        &json!({"step": "done", "sandbox": "stream-x", "others": {"stream-x": s(&a)}}),
    );
    let e = to_shared_of(&f, "example-game").unwrap_err();
    assert!(e.detail.contains("is another game's"), "{}", e.detail);
    assert_eq!(marker(&a).as_deref(), Some("from stream-a"));
    assert_eq!(marker(&f.s("example-game")), None);
}
