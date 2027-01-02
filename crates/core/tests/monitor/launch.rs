//! The first frame and the launch hold of a session (F-MON-06).

use std::os::unix::fs::symlink;

use podstage_core::config::Surface;
use podstage_core::games::model::{self, Roots};
use podstage_core::monitor::Monitor;
use podstage_core::ops::play;
use podstage_core::run::Caller;
use podstage_core::session::files::{LAUNCHER, LAUNCHER_ARGS};
use podstage_proto::api::LaunchHold;
use podstage_proto::session_files::LaunchState;
use podstage_testkit::covers;

use super::scene::*;

/// `launch.json` of `name`'s share dir, in its app folder.
fn launch_file(s: &Scene, name: &str, text: &str) {
    put(
        s.w.paths().share_dir(&sid(name)).join("app/launch.json"),
        text.as_bytes(),
    );
}

fn hold(app: &str, since: u64) -> String {
    format!(r#"{{"app": "{app}", "state": "interstitial", "since": {since}}}"#)
}

/// A game of the sandbox's shortcuts runs in the Big Picture session of
/// `stream-a` (container init 3000).
fn game_runs(s: &Scene) {
    s.w.run()
        .on(
            "podman",
            ["container", "inspect", "--format", "{{.State.Pid}}"],
        )
        .ok("3000\n");
    s.w.procs().add_complete(3000, "catatonit");
    s.w.procs().add_child(3100, 3000, "steam");
    s.w.procs().add_child(3300, 3100, "reaper").cmdline([
        "/x/reaper",
        "SteamLaunch",
        "AppId=1234",
        "--",
    ]);
}

/// The launcher has the arguments and the name of a Steam reaper, for its compositor: it is no game, and hides none.
#[test]
fn test_the_launchers_app_id_is_no_running_game() {
    covers!("F-MON-02");
    let s = scene();
    s.w.host_steam().app(1234, "Example Game");
    s.running("stream-a", Surface::Bigpicture, 1);
    s.running("stream-b", Surface::Podstage, 2);
    let args = [LAUNCHER.as_slice(), LAUNCHER_ARGS.as_slice()].concat();
    // Below the init of the Big Picture session, and first in pid order.
    s.w.procs().add_child(3050, 3000, "reaper").cmdline(args);
    assert!(s.one("stream-a").game.is_none());
    assert!(s.one("stream-b").game.is_none());
    game_runs(&s);
    let game = s.one("stream-a").game.unwrap();
    assert_eq!(game.appid, Some(1234));
    assert!(s.one("stream-b").game.is_none());
}

#[test]
fn test_first_frame_only_after_started() {
    covers!("F-MON-06");
    let s = scene_with("preview_interval_s = 0\n");
    s.running("stream-a", Surface::Podstage, 1);
    s.running("stream-b", Surface::Podstage, 2);
    assert_eq!(s.one("stream-a").first_frame, Some(false));
    // A frame of the run before is no frame of this one.
    s.thumb("stream-a", b"png", STARTED - 1);
    assert_eq!(s.one("stream-a").first_frame, Some(false));
    s.thumb("stream-a", b"png", STARTED);
    assert_eq!(s.one("stream-a").first_frame, Some(true));
    // Stale is still caught: the frame came after the start.
    s.w.advance(std::time::Duration::from_secs(3600));
    assert_eq!(s.one("stream-a").first_frame, Some(true));
    // The preview off: nothing to wait for.
    s.thumb("stream-b", b"png", NOW);
    assert_eq!(s.one("stream-b").first_frame, None);
    // The state carries it.
    let mut monitor = Monitor::at(&s.root());
    let state = play::state_with(&s.ctx, Caller::Local, Vec::new(), &mut monitor).unwrap();
    let first = |name: &str| {
        let e = state.sessions.iter().find(|e| e.sandbox == Some(sid(name)));
        e.unwrap().first_frame
    };
    assert_eq!((first("stream-a"), first("stream-b")), (Some(true), None));
}

#[test]
fn test_launch_hold_hidden_while_a_game_runs() {
    covers!("F-MON-06");
    let s = scene_with(
        "\n[[game]]\nid = \"example-game\"\nname = \"Example Game\"\nkind = \"proton\"\n\
         target = \"/srv/games/Game.exe\"\nprefix_mode = \"shared\"\n\
         compat_tool = \"GE-Proton9-20\"\n",
    );
    s.w.host_steam().app(1234, "Example Game");
    s.running("stream-a", Surface::Bigpicture, 1);
    assert_eq!(s.one("stream-a").launch, None);

    launch_file(&s, "stream-a", &hold("1234", STARTED + 10));
    assert_eq!(
        s.one("stream-a").launch,
        Some(LaunchHold {
            app: "1234".into(),
            state: LaunchState::Interstitial.into(),
            since: STARTED + 10,
            name: None,
        })
    );
    // A shortcut of the sandbox is named.
    let shown = model::shown(&s.config(), &Roots::resolve(&s.ctx.paths), &sid("stream-a")).unwrap();
    let id64 = shown[0].id64().to_string();
    launch_file(&s, "stream-a", &hold(&id64, STARTED));
    let named = s.one("stream-a").launch.unwrap();
    assert_eq!((named.app, named.name), (id64, Some("Example Game".into())));

    // So is it while it runs, with the game's own id.
    s.w.run()
        .on(
            "podman",
            ["container", "inspect", "--format", "{{.State.Pid}}"],
        )
        .ok("3000\n");
    s.w.procs().add_complete(3000, "catatonit");
    for (appid, name, own) in [
        (shown[0].appid(), "Example Game", Some("example-game")),
        (0x8000_0001, "2147483649", None),
    ] {
        let appid_arg = format!("AppId={appid}");
        let args = ["/x/reaper", "SteamLaunch", &appid_arg, "--"];
        s.w.procs().add_child(3400, 3000, "reaper").cmdline(args);
        let game = s.one("stream-a").game.unwrap();
        assert_eq!((game.name.as_str(), game.appid), (name, Some(appid)));
        assert_eq!(game.game.as_ref().map(|id| id.as_str()), own);
        s.w.procs().remove(3400);
    }

    // What does not read as a hold of this start is none.
    for text in [
        hold("1234", STARTED - 1),
        hold("12a4", STARTED),
        hold("", STARTED),
        hold("123456789012345678901", STARTED),
        r#"{"app": "1234", "state": "interstitial", "since": true}"#.into(),
        r#"{"app": "1234", "state": "confirm", "since": 1799999990}"#.into(),
        r#"{"app": 1234, "state": "interstitial", "since": 1799999990}"#.into(),
        "{".into(),
    ] {
        launch_file(&s, "stream-a", &text);
        assert_eq!(s.one("stream-a").launch, None, "{text}");
    }
    // A link there is not followed.
    let share = s.w.paths().share_dir(&sid("stream-a")).join("app");
    let elsewhere = s.w.root().join("elsewhere.json");
    put(&elsewhere, hold("1234", STARTED).as_bytes());
    std::fs::remove_file(share.join("launch.json")).unwrap();
    symlink(&elsewhere, share.join("launch.json")).unwrap();
    assert_eq!(s.one("stream-a").launch, None);
    std::fs::remove_file(share.join("launch.json")).unwrap();

    // Held, then the game runs: the hold is hidden.
    launch_file(&s, "stream-a", &hold("1234", STARTED + 10));
    assert!(s.one("stream-a").launch.is_some());
    // The state shows a hold while a stream of this start runs.
    put(
        s.w.paths().share_dir(&sid("stream-a")).join("stream.json"),
        format!(r#"{{"state": "streaming", "device": null, "app_id": null, "since": {STARTED}, "mode": null, "codec": null}}"#).as_bytes(),
    );
    game_runs(&s);
    let seen = s.one("stream-a");
    assert!(seen.game.is_some());
    assert_eq!(seen.launch, None);
    let mut monitor = Monitor::at(&s.root());
    let state = play::state_with(&s.ctx, Caller::Local, Vec::new(), &mut monitor).unwrap();
    assert_eq!(state.sessions[0].launch, None);
    s.w.procs().remove(3300);
    let state = play::state_with(&s.ctx, Caller::Local, Vec::new(), &mut monitor).unwrap();
    assert_eq!(
        state.sessions[0].launch.as_ref().map(|l| l.since),
        Some(STARTED + 10)
    );
}
