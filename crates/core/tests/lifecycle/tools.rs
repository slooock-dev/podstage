//! A start without Steam links the desktop's custom compat tools into the
//! HOME, the one step of the provisioning its games need: the games list
//! names a custom Proton by its path there.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use podstage_core::config::SANDBOX_HOME;
use podstage_testkit::covers;

use super::scene::*;

const TOOL: &str = "GE-Proton9-20";
const TOOLS: &str = ".local/share/Steam/compatibilitytools.d";

/// A proton game with the custom tool [`TOOL`] in the config, `a` in the
/// entry of stream-a.
fn with_game(s: &Scene, a: &str) {
    let target = s.root().join("games/example/game.exe");
    put(&target, b"");
    let game = format!(
        "\n[[game]]\nid = \"example-game\"\nname = \"Example Game\"\nkind = \"proton\"\n\
         target = \"{}\"\nprefix_mode = \"shared\"\ncompat_tool = \"{TOOL}\"\n",
        target.display()
    );
    s.config_with(a, "", &game);
}

fn desktop_tools(s: &Scene) -> PathBuf {
    s.ctx.paths.home.clone().unwrap().join(TOOLS)
}

/// The games list's row of the game.
fn row(s: &Scene) -> serde_json::Value {
    s.games_json("stream-a")["games"][0].clone()
}

#[test]
fn test_a_start_without_steam_links_the_custom_tools() {
    covers!("F-SES-01", "R-PRV-06");
    // A sandbox without Steam, and one with Steam on podstage's surface.
    for (base, entry) in [
        (25400, ""),
        (26000, "steam = true\nsurface = \"podstage\"\n"),
    ] {
        let s = scene(base);
        let tool = desktop_tools(&s).join(TOOL);
        put(tool.join("proton"), b"");
        with_game(&s, entry);
        s.runs();
        s.start("stream-a").unwrap();
        let link = s.home("stream-a").join(TOOLS).join(TOOL);
        assert_eq!(
            fs::read_link(&link).ok(),
            Some(fs::canonicalize(&tool).unwrap())
        );
        // The Proton the game gets is a folder in the HOME.
        let row = row(&s);
        assert_eq!(row["reason"], "");
        let proton = row["proton"].as_str().unwrap();
        let below = proton.strip_prefix(&format!("{SANDBOX_HOME}/")).unwrap();
        assert!(s.home("stream-a").join(below).join("proton").is_file());
    }
}

#[test]
fn test_a_tool_removed_on_the_desktop_keeps_its_link_and_stops_the_game() {
    covers!("R-PRV-06");
    let s = scene(26600);
    fs::create_dir_all(desktop_tools(&s)).unwrap();
    let dst = s.home("stream-a").join(TOOLS);
    fs::create_dir_all(&dst).unwrap();
    let gone = desktop_tools(&s).join(TOOL);
    symlink(&gone, dst.join(TOOL)).unwrap();
    with_game(&s, "");
    s.runs();
    s.start("stream-a").unwrap();
    assert_eq!(fs::read_link(dst.join(TOOL)).unwrap(), gone);
    let reason = row(&s)["reason"].as_str().unwrap().to_owned();
    assert!(reason.contains("is not installed on the host"), "{reason}");
}

#[test]
fn test_without_a_desktop_steam_a_start_without_steam_links_nothing() {
    covers!("R-PRV-06");
    let s = scene(27200);
    with_game(&s, "");
    s.runs();
    s.start("stream-a").unwrap();
    assert!(!s.home("stream-a").join(TOOLS).exists());
}

#[test]
fn test_a_tools_folder_that_is_a_link_is_left_alone_and_the_session_starts() {
    covers!("R-PRV-06");
    let s = scene(27800);
    put(desktop_tools(&s).join(TOOL).join("proton"), b"");
    let elsewhere = s.root().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let dst = s.home("stream-a").join(TOOLS);
    fs::create_dir_all(dst.parent().unwrap()).unwrap();
    symlink(&elsewhere, &dst).unwrap();
    with_game(&s, "");
    s.runs();
    let lines = Lines::default();
    s.start_req(&req("stream-a"), &lines).unwrap();
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    assert!(
        lines
            .all()
            .iter()
            .any(|l| l.contains("compat tools skipped"))
    );
}
