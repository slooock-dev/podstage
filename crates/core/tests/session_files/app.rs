//! The app a session runs: the command of each surface, in `session.json`
//! and in a launch.

use std::fs;

use podstage_core::config::Surface;
use podstage_core::session::Kind;
use podstage_core::session::files::{self, App, Queued};
use podstage_proto::session_files::SessionFile;
use podstage_testkit::covers;
use serde_json::json;

use super::fix::fix;

/// The target is the whole command. Steam controls the compositor, for the
/// sign-in too; the launcher's window would never show under Steam's
/// control. The launcher names its app id there: without it a Wayland game
/// stays behind the launcher, or the launcher behind an X11 game.
#[test]
fn test_app_command_per_surface() {
    covers!("F-GAM-09", "F-IMG-03", "F-IMG-06");
    let f = fix();
    f.set(Vec::new(), |_| {});
    let steam = json!(["steam", "-gamepadui"]);
    let launcher = json!([
        "/usr/local/bin/podstage-entrypoint",
        "launcher",
        "SteamLaunch",
        format!("AppId={}", files::LAUNCHER_APP),
    ]);
    let (big, own) = (Surface::Bigpicture, Surface::Podstage);
    for (kind, surface, title, command) in [
        (Kind::Play, big, "Steam Big Picture", &steam),
        (Kind::Login, big, "Steam sign-in", &steam),
        (Kind::Login, own, "Steam sign-in", &steam),
        (Kind::Play, own, "podstage", &launcher),
    ] {
        let app = App::of(kind, surface);
        let mut games = f.games(&[]);
        games.app = app;
        f.write(&games);
        let file = fs::read(f.share().join("session.json")).unwrap();
        let session: SessionFile = serde_json::from_slice(&file).unwrap();
        assert_eq!(
            serde_json::to_value(&session.app).unwrap(),
            json!({
                "title": title, "command": command, "steam_integration": command == &steam,
            })
        );
        assert_eq!(
            session.app,
            files::app_command(app, None),
            "session.json and a prepare's app agree"
        );
    }
}

/// The queued app starts beside Big Picture alone: without Steam nothing
/// launches it, and a sign-in has no account yet.
#[test]
fn test_the_queued_app_starts_beside_big_picture() {
    covers!("F-IMG-04");
    let queued = |reports_end| {
        Some(Queued {
            app: 1234,
            reports_end,
        })
    };
    let app = |app| files::app_command(app, queued(false));
    assert_eq!(
        app(App::BigPicture).command,
        [
            "/bin/sh",
            "-c",
            "\"/run/podstage-bin/podstage\" launch-when-ready 1234 &\nexec \"$@\"",
            "podstage-app",
            "steam",
            "-gamepadui",
        ]
    );
    for other in [App::Launcher, App::Login] {
        assert_eq!(app(other), files::app_command(other, None));
    }
    // A session that ends with the game alone keeps the helper for its end.
    assert_eq!(
        files::app_command(App::BigPicture, queued(true)).command[2],
        "\"/run/podstage-bin/podstage\" launch-when-ready 1234 --report-end &\nexec \"$@\""
    );
}
