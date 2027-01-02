//! The compat tool mappings the sync writes (R-GAM-20): the podstage pin,
//! the sandbox default, and a choice made in the sandbox Steam's picker.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use podstage_core::config::{GameKind, PrefixMode};
use podstage_core::games::model::{Game, Roots};
use podstage_core::games::shortcuts;
use podstage_core::sandbox::compat;
use podstage_testkit::covers;
use serde_json::json;

use super::scene::Scene;
use super::shortcuts::{fresh, from_recording, raw, refs};

const SANDBOX_CFG: &str = "sessions/stream-a/.local/share/Steam/config/config.vdf";

#[test]
fn test_unpinned_maps_to_the_default_and_native_drops_its_mapping() {
    covers!("T-GAM-09", "R-GAM-20");
    let (s, games) = fresh();
    let racer = games[1].appid();
    let mut wanted = std::collections::BTreeMap::new();
    wanted.insert(racer, "GE-Proton9-20".to_owned());
    compat::set_mappings(&s.home(), &wanted, &Default::default()).unwrap();
    let got = shortcuts::sync(&s.ctx(), &s.home(), &refs(&games), &Default::default()).unwrap();
    assert!(got.problems.is_empty(), "{:?}", got.problems);
    let cfg = String::from_utf8(fs::read(s.at(SANDBOX_CFG)).unwrap()).unwrap();
    assert!(!cfg.contains(&format!("\"{racer}\"")), "{cfg}");
    // The sandbox's own global tool.
    let example = games[0].appid();
    let at = cfg.find(&format!("\"{example}\"")).unwrap();
    assert!(cfg[at..].contains("\"proton_experimental\""), "{cfg}");

    // A tool the sandbox lacks: mapped, and named.
    let mut pinned = from_recording(&json!({
        "id": "example-game", "name": "Example Game", "kind": "proton",
        "target": "/fix/games/Example Game/game.exe", "compat_tool": "GE-Proton8-1"
    }));
    pinned.proton_drift_ok = false;
    let pinned = Game::parse(&pinned, &Roots::resolve(&s.paths)).unwrap();
    let got = shortcuts::sync(&s.ctx(), &s.home(), &[&pinned], &Default::default()).unwrap();
    assert_eq!(
        got.problems,
        [
            "example-game: compat tool 'GE-Proton8-1' is not in the sandbox, Steam falls back to \
          running the exe"
        ]
    );
}

/// The recorded world with `proton_experimental` as the sandbox's default.
fn world() -> Scene {
    let (s, _) = fresh();
    pick(&s, 0, "proton_experimental");
    s
}

/// Picks `tool` for `appid` as the sandbox Steam's picker does; appid 0 is
/// the sandbox's default.
fn pick(s: &Scene, appid: u32, tool: &str) {
    let choice = BTreeMap::from([(appid, tool.to_owned())]);
    compat::set_mappings(&s.home(), &choice, &BTreeSet::new()).unwrap();
}

fn mapped(s: &Scene, appid: u32) -> String {
    compat::mapped_tools(&s.home()).unwrap()[&appid].clone()
}

/// A proton game on a shared prefix, pinned to `tool` ("" for none).
fn game(s: &Scene, tool: &str) -> Game {
    let mut r = raw(
        "example-game",
        "Example Game",
        GameKind::Proton,
        "/fix/games/Example Game/game.exe",
        PrefixMode::Shared,
    );
    r.proton_drift_ok = true;
    r.compat_tool = tool.to_owned();
    Game::parse(&r, &Roots::resolve(&s.paths)).unwrap()
}

fn sync(s: &Scene, g: &Game) {
    shortcuts::sync(&s.ctx(), &s.home(), &[g], &Default::default()).unwrap();
}

#[test]
fn test_a_cleared_pin_reaches_the_mapping_podstage_wrote() {
    covers!("T-GAM-09", "R-GAM-20");
    let s = world();
    let (pinned, unpinned) = (game(&s, "proton_9"), game(&s, ""));
    sync(&s, &pinned);
    assert_eq!(mapped(&s, pinned.appid()), "proton_9");
    sync(&s, &unpinned);
    assert_eq!(mapped(&s, unpinned.appid()), "proton_experimental");
}

#[test]
fn test_a_changed_default_reaches_the_mapping_podstage_wrote() {
    covers!("T-GAM-09", "R-GAM-20");
    let s = world();
    let g = game(&s, "");
    sync(&s, &g);
    assert_eq!(mapped(&s, g.appid()), "proton_experimental");
    pick(&s, 0, "proton_9");
    sync(&s, &g);
    assert_eq!(mapped(&s, g.appid()), "proton_9");
}

#[test]
fn test_a_tool_picked_in_the_sandbox_steam_stays() {
    covers!("T-GAM-09", "R-GAM-20");
    let s = world();
    let g = game(&s, "");
    sync(&s, &g);
    pick(&s, g.appid(), "proton_9");
    sync(&s, &g);
    assert_eq!(mapped(&s, g.appid()), "proton_9");
    // It stays when the default moves, onto the picked tool and on.
    for default in ["proton_9", "proton_experimental"] {
        pick(&s, 0, default);
        sync(&s, &g);
        assert_eq!(mapped(&s, g.appid()), "proton_9", "{default}");
    }
    // One the sandbox cannot run gives way to the default, and that
    // mapping is podstage's again.
    pick(&s, g.appid(), "GE-Gone1-1");
    sync(&s, &g);
    assert_eq!(mapped(&s, g.appid()), "proton_experimental");
    pick(&s, 0, "proton_9");
    sync(&s, &g);
    assert_eq!(mapped(&s, g.appid()), "proton_9");
}

/// A game left out of a start keeps its mapping, a tool picked in the
/// sandbox Steam and podstage's own alike: the second still follows the
/// default once the game is back. A removed game's goes.
#[test]
fn test_a_game_left_out_keeps_its_mapping() {
    covers!("T-GAM-09", "R-GAM-20");
    let s = world();
    let g = game(&s, "");
    let away = BTreeSet::from([g.appid()]);
    let without = |away: &BTreeSet<u32>| {
        shortcuts::sync(&s.ctx(), &s.home(), &[], away).unwrap();
    };
    sync(&s, &g);
    without(&away);
    assert_eq!(mapped(&s, g.appid()), "proton_experimental");
    pick(&s, 0, "proton_9");
    sync(&s, &g);
    assert_eq!(mapped(&s, g.appid()), "proton_9");
    pick(&s, g.appid(), "GE-Proton9-20");
    without(&away);
    without(&away);
    sync(&s, &g);
    assert_eq!(mapped(&s, g.appid()), "GE-Proton9-20");
    without(&BTreeSet::new());
    let left = compat::mapped_tools(&s.home()).unwrap();
    assert_eq!(left.get(&g.appid()), None);
}

#[test]
fn test_without_a_record_a_mapping_equal_to_the_default_is_podstages() {
    covers!("T-GAM-09", "R-GAM-20");
    let s = world();
    let ours = game(&s, "");
    let mut r = raw(
        "sample-quest",
        "Sample Quest",
        GameKind::Proton,
        "/fix/games/Sample Quest/quest.exe",
        PrefixMode::Shared,
    );
    r.proton_drift_ok = true;
    let picked = Game::parse(&r, &Roots::resolve(&s.paths)).unwrap();
    // As an earlier version left the sandbox: mappings, no record.
    pick(&s, ours.appid(), "proton_experimental");
    pick(&s, picked.appid(), "GE-Proton9-20");
    let both = [&ours, &picked];
    shortcuts::sync(&s.ctx(), &s.home(), &both, &Default::default()).unwrap();
    pick(&s, 0, "proton_9");
    shortcuts::sync(&s.ctx(), &s.home(), &both, &Default::default()).unwrap();
    assert_eq!(mapped(&s, ours.appid()), "proton_9");
    assert_eq!(mapped(&s, picked.appid()), "GE-Proton9-20");
    // A sync that wrote nothing keeps a record too: the pick stays one
    // when the default moves onto it and on.
    let s = world();
    let g = game(&s, "");
    pick(&s, g.appid(), "proton_9");
    for default in ["proton_experimental", "proton_9", "GE-Proton9-20"] {
        pick(&s, 0, default);
        sync(&s, &g);
        assert_eq!(mapped(&s, g.appid()), "proton_9", "{default}");
    }
}

#[test]
fn test_a_tool_maps_by_the_name_in_its_compatibilitytool_vdf() {
    covers!("T-GAM-09", "R-GAM-20", "R-PRV-08");
    use podstage_testkit::World;
    let s = world();
    // A tool of the desktop linked in, and one of the sandbox's own: each
    // folder named apart from the tool its vdf declares and from the name
    // it shows.
    let desktop = World::new();
    let host =
        desktop
            .host_steam()
            .compat_tool_named("ge-custom-build", "GE-Custom-10", "GE Custom 10");
    let tools = s.home().join(".local/share/Steam/compatibilitytools.d");
    std::os::unix::fs::symlink(
        host.steam().join("compatibilitytools.d/ge-custom-build"),
        tools.join("ge-custom-build"),
    )
    .unwrap();
    fs::create_dir_all(tools.join("own-build")).unwrap();
    fs::write(
        tools.join("own-build/compatibilitytool.vdf"),
        "\"compatibilitytools\"\n{\n\t\"compat_tools\"\n\t{\n\t\t\"Own-Proton-2\"\n\t\t{\n\
         \t\t\t\"install_path\"\t\".\"\n\t\t\t\"display_name\"\t\"Own Proton 2\"\n\t\t}\n\t}\n}\n",
    )
    .unwrap();
    let usable = compat::usable_tools(&s.home()).unwrap();
    for (tool, ok) in [
        ("GE-Custom-10", true),
        ("Own-Proton-2", true),
        ("ge-custom-build", false),
        ("own-build", false),
        ("GE Custom 10", false),
        // A folder without a vdf counts by its name.
        ("GE-Proton9-20", true),
    ] {
        assert_eq!(compat::tool_usable(tool, &usable), ok, "{tool}: {usable:?}");
    }
    // Pinned by its vdf name: mapped, no problem named.
    let pinned = game(&s, "GE-Custom-10");
    let got = shortcuts::sync(&s.ctx(), &s.home(), &[&pinned], &Default::default()).unwrap();
    assert!(got.problems.is_empty(), "{:?}", got.problems);
    assert_eq!(mapped(&s, pinned.appid()), "GE-Custom-10");
    // A choice in the sandbox Steam's picker of the other tool stays.
    let unpinned = game(&s, "");
    sync(&s, &unpinned);
    pick(&s, unpinned.appid(), "Own-Proton-2");
    sync(&s, &unpinned);
    assert_eq!(mapped(&s, unpinned.appid()), "Own-Proton-2");
}
