//! What another game claims stays where it is (R-PFX-07): umu-run's default
//! folder that a journal keeps or another game of the config computes, and a
//! listed backup another game runs in, which a set-aside neither renames nor
//! drops from the list.

use podstage_testkit::covers;
use serde_json::json;

use super::support::*;

/// sample-quest as a umu game per sandbox, with `gameid` as its GAMEID.
fn umu_quest(gameid: &str) -> String {
    let env = if gameid.is_empty() {
        String::new()
    } else {
        format!("\n[game.env]\nGAMEID = \"{gameid}\"\n")
    };
    format!(
        "\n[[game]]\nid = \"sample-quest\"\nname = \"Sample Quest\"\nkind = \"umu\"\n\
         target = \"/srv/games/quest/Quest.exe\"\nprefix_mode = \"parallel\"\n{env}"
    )
}

const UMU_RACER: &str = r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "umu"
target = "/srv/games/racer/Racer.exe"
prefix_mode = "parallel"
"#;

/// A to_shared of sample-quest as 0.10 left it at the move, its source
/// stream-a's `Games/umu/<folder>`, and a prefix there.
fn stopped_at_u(f: &Fix, folder: &str) -> std::path::PathBuf {
    let u = f.home("stream-a").join("Games/umu").join(folder);
    make_prefix(&u, "umu-run's");
    let root = format!("/home/player/Games/umu/{folder}");
    let vault = |sid: &str| f.data().join("saves").join(sid).join("sample-quest");
    f.plant(
        "sample-quest",
        &json!({
            "op": "to_shared", "game": "sample-quest", "sandbox": "stream-a",
            "source": u, "method": "rename", "step": "move",
            "stamp": "20270115T080000Z", "replaced": "", "vault_replaced": "",
            "others": {}, "kept": {}, "kept_why": {},
            "vaults": {"stream-a": vault("stream-a"), "stream-b": vault("stream-b")},
            "roots": {"stream-a": root, "stream-b": root},
            "new_root": f.s("sample-quest").join("pfx"),
            "pin": "", "kind": "umu", "count": 1,
            "at": "2027-01-15T08:00:00+00:00"
        }),
    );
    u
}

/// The rerun of the stopped switch refuses the move and `u` stays.
fn stays(f: &Fix, u: &std::path::Path) {
    let e = to_shared_of(f, "sample-quest").unwrap_err();
    assert!(e.detail.contains("not this game's alone"), "{}", e.detail);
    assert_eq!(marker(u).as_deref(), Some("umu-run's"));
    assert_eq!(marker(&f.s("sample-quest")), None);
}

#[test]
fn test_a_refused_finished_journal_keeps_umu_runs_default_folder() {
    covers!("R-PFX-07");
    for claimed in [false, true] {
        let f = fix(&format!("{EXAMPLE}{}", umu_quest("")));
        let u = stopped_at_u(&f, "umu-default");
        if claimed {
            f.plant(
                "example-game",
                &json!({"step": "done", "sandbox": "stream-x", "kept": {"stream-x": u}}),
            );
            stays(&f, &u);
        } else {
            // Unclaimed, the same journal moves the folder.
            to_shared_of(&f, "sample-quest").unwrap();
            assert_eq!(marker(&f.s("sample-quest")).as_deref(), Some("umu-run's"));
        }
    }
}

#[test]
fn test_the_default_folder_of_another_umu_game_stays() {
    covers!("R-PFX-07");
    // Neither sets GAMEID: both compute umu-default.
    let f = fix(&format!("{}{UMU_RACER}", umu_quest("")));
    let u = stopped_at_u(&f, "umu-default");
    stays(&f, &u);
}

#[test]
fn test_another_games_own_prefix_stays() {
    covers!("R-PFX-07");
    let f = fix(&format!("{}{UMU_RACER}", umu_quest("podstage-demo-racer")));
    let u = stopped_at_u(&f, "podstage-demo-racer");
    stays(&f, &u);
}

#[test]
fn test_an_aside_name_of_another_games_prefix_stays() {
    covers!("R-PFX-07");
    let folder = "podstage-demo-racer.backup-20270101T000000Z";
    let f = fix(&format!("{}{UMU_RACER}", umu_quest(folder)));
    let u = stopped_at_u(&f, folder);
    stays(&f, &u);
}

#[test]
fn test_a_backup_another_game_runs_in_stays_listed() {
    covers!("R-PFX-01", "R-PFX-07");
    let shared = EXAMPLE.replace("\"parallel\"", "\"shared\"");
    let f = fix(&shared);
    let appid = f.game("example-game").appid();
    // sample-quest's env names example-game's own folder.
    f.write_config(&format!(
        "{shared}{QUEST}\n[game.env]\nSTEAM_COMPAT_DATA_PATH = \
         \"${{SANDBOX_HOME}}/.local/share/Steam/steamapps/compatdata/{appid}\"\n"
    ));
    make_prefix(&f.s("example-game"), "shared");
    let a = f.p("stream-a", "example-game");
    make_prefix(&a, "sample-quest runs here");
    let entries = json!([{"path": a, "sandbox": "stream-a", "why": "not chosen",
                          "size": 64, "measured": "2027-01-15T08:00:00+00:00"}]);
    put(
        f.game_dir("example-game").join("backups.json"),
        entries.to_string(),
    );
    to_parallel_of(&f, "example-game", true).unwrap();
    assert_eq!(marker(&a).as_deref(), Some("sample-quest runs here"));
    assert_eq!(serde_json::Value::Array(f.backups("example-game")), entries);
}
