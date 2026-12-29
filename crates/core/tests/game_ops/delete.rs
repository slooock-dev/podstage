//! games.delete: the config first, then the appid records and the own
//! copies; vaults and backups stay; the shared prefix only on request and
//! never beside a session that shows the game.

use podstage_core::ops::games;
use podstage_proto::Code;
use podstage_proto::api::GameDelete;
use podstage_testkit::covers;
use serde_json::json;

use crate::common::*;
use crate::world::{record, run};

fn shared(games: &str) -> String {
    games.replace("prefix_mode = \"parallel\"", "prefix_mode = \"shared\"")
}

#[test]
fn test_delete_order_and_what_stays() {
    covers!("F-GAC-05", "R-GAM-22");
    let f = fix(&format!("{EXAMPLE}{QUEST}"));
    let id = gid("example-game");
    let own = f.p("stream-a", "example-game");
    make_prefix(&own, "own");
    run(&f, "stream-a", &["example-game", "sample-quest"]).unwrap();
    games::set_membership(
        &f.ctx(),
        local(),
        &sid("stream-b"),
        &id,
        member(json!({"autostart": true})),
    )
    .unwrap();
    games::set_membership(
        &f.ctx(),
        local(),
        &sid("stream-a"),
        &id,
        member(json!({"shown": false})),
    )
    .unwrap();
    put(
        &f.data().join("own/stream-b/example-game/settings.ini"),
        "own",
    );
    put(
        &f.data().join("saves/stream-b/example-game/marker"),
        "vault",
    );
    let backups = r#"[{"path": "/srv/old", "sandbox": "stream-a", "why": "not chosen"}]"#;
    put(&f.game_dir("example-game").join("backups.json"), backups);

    let gone = games::delete(&f.ctx(), local(), &id, GameDelete::default()).unwrap();
    assert_eq!(gone.sandbox_count, 1);
    assert!(gone.own_errors.is_empty(), "{gone:?}");
    assert!(!gone.prefix_deleted);
    let c = cfg(&f);
    assert!(c.games.iter().all(|g| g.id != id));
    for sc in &c.sandboxes {
        assert!(!sc.hidden_games.contains(&id), "{sc:?}");
        assert_ne!(sc.autostart_game.as_ref(), Some(&id));
    }
    let rec = record(&f, "stream-a");
    assert!(rec.get("example-game").is_none(), "{rec}");
    assert!(rec.get("sample-quest").is_some(), "{rec}");
    assert!(!exists(&f.data().join("own/stream-b/example-game")));
    // Kept: the vault, the backup list, the sandbox's own prefix.
    assert!(exists(&f.data().join("saves/stream-b/example-game/marker")));
    assert!(exists(&f.game_dir("example-game").join("backups.json")));
    assert_eq!(marker(&own).as_deref(), Some("own"));
    let kept = games::leftover(&f.ctx(), local()).unwrap().games;
    assert_eq!(kept.len(), 1);
    assert_eq!((kept[0].vaults, kept[0].backups), (1, 1));
    let e = games::delete(&f.ctx(), local(), &id, GameDelete::default()).unwrap_err();
    assert_eq!(e.code, Code::NotFound);
}

#[test]
fn test_delete_prefix_refused_beside_a_session_that_shows_it() {
    covers!("F-GAC-05", "R-GAM-22", "T-GAM-32");
    let f = fix(&shared(EXAMPLE));
    let id = gid("example-game");
    make_prefix(&f.s("example-game"), "shared");
    put(&f.data().join("saves/_shared/example-game/marker"), "vault");
    f.session_runs("stream-a");
    let before = config_text(&f);
    let with = GameDelete {
        delete_prefix: true,
    };
    let e = games::delete(&f.ctx(), local(), &id, with.clone()).unwrap_err();
    assert_eq!(e.code, Code::SessionRunning, "{e:?}");
    assert_eq!(config_text(&f), before);
    assert_eq!(marker(&f.s("example-game")).as_deref(), Some("shared"));

    // Beside a session of a sandbox that hides the game it goes.
    games::set_membership(
        &f.ctx(),
        local(),
        &sid("stream-a"),
        &id,
        member(json!({"shown": false})),
    )
    .unwrap();
    let gone = games::delete(&f.ctx(), local(), &id, with).unwrap();
    assert!(gone.prefix_deleted, "{gone:?}");
    assert_eq!(gone.prefix_error, "");
    assert!(!exists(&f.s("example-game")));
    assert!(!exists(&f.data().join("saves/_shared/example-game")));
    assert!(cfg(&f).games.is_empty());
}
