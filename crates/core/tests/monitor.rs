//! The session monitor and the journal reader (F-MON-01 to F-MON-07, the
//! session_died detail): real state and session files
//! against podman's table, a fake process table, a fake host tree and a
//! scripted journal.

use std::fs;
use std::os::unix::fs::symlink;
use std::time::Duration;

use podstage_core::config::Surface;
use podstage_core::monitor::{self, Monitor};
use podstage_core::ops::play;
use podstage_core::podman::calls::{Inspect, PsRow};
use podstage_core::run::Caller;
use podstage_core::session::Kind;
use podstage_proto::Code;
use podstage_proto::api::{PreviewQuery, PreviewState};
use podstage_testkit::{Facet, covers};

#[path = "monitor/files.rs"]
mod files;
#[path = "monitor/host.rs"]
mod host;
#[path = "monitor/journal.rs"]
mod journal;
#[path = "monitor/launch.rs"]
mod launch;
#[path = "monitor/scene.rs"]
pub(crate) mod scene;

use scene::*;

#[test]
fn test_snapshot_without_sessions_calls_no_program() {
    covers!("F-MON-01", "F-MON-03");
    let s = scene();
    let snap = monitor::snapshot(&s.ctx, &s.config());
    assert!(snap.sessions.is_empty(), "{snap:?}");
    assert!(snap.load.is_none());
    assert!(s.w.run().calls().is_empty(), "{:?}", s.w.run().calls());
    // A state whose container is gone is no running session: no probe, no
    // load, no perf.
    s.plant("stream-a", Kind::Play, Surface::Podstage, 1);
    s.perf("stream-a", &perf_json(STARTED + 1, 60, "60.0"), 0);
    let mut m = Monitor::at(&s.root());
    let snap = s.snap(&mut m);
    let a = session(&snap, "stream-a");
    assert_eq!(a.running, Inspect::Absent);
    assert_eq!((a.kind, a.started), (Some(Kind::Play), Some(STARTED)));
    assert!(a.perf.is_none() && a.game.is_none());
    assert!(snap.load.is_none());
}

#[test]
fn test_snapshot_keeps_a_session_podman_is_silent_about() {
    covers!("F-MON-01");
    let s = scene();
    s.plant("stream-a", Kind::Play, Surface::Podstage, 1);
    s.w.run()
        .on(
            "podman",
            [
                "ps",
                "-a",
                "--filter",
                "name=^podstage-session-",
                "--filter",
                "name=^podstage-runtime$",
                "--format",
                "json",
            ],
        )
        .no_answer();
    assert_eq!(s.one("stream-a").running, Inspect::NoAnswer);
}

#[test]
fn test_active_game_needs_matching_start_time() {
    covers!("F-MON-02", "T-MON-01");
    let s = scene();
    s.running("stream-a", Surface::Podstage, 1);
    s.playing("stream-a", &playing_json());
    // Host pid 4100 is pid 7 in the container; 4200 has another start.
    s.w.procs()
        .add_complete(4100, "podstage")
        .start(500)
        .inner_pid(7);
    s.w.procs()
        .add_complete(4200, "podstage")
        .start(501)
        .inner_pid(7);
    let game = s.one("stream-a").game.unwrap();
    assert_eq!(game.name, "Demo Racer");
    assert_eq!(game.appid, None);
    assert_eq!(game.game.unwrap().to_string(), "0123456789abcdef");

    // The same start time under another container pid is no runner.
    s.w.procs().remove(4100);
    s.w.procs()
        .add_complete(4100, "podstage")
        .start(500)
        .inner_pid(8);
    let mut m = Monitor::at(&s.root());
    assert!(session(&s.snap(&mut m), "stream-a").game.is_none());
    // A runner found gone is not looked for again.
    s.w.procs().remove(4100);
    s.w.procs()
        .add_complete(4100, "podstage")
        .start(500)
        .inner_pid(7);
    assert!(session(&s.snap(&mut m), "stream-a").game.is_none());
    assert!(s.one("stream-a").game.is_some());
}

#[test]
fn test_an_unreadable_process_is_not_a_dead_runner() {
    covers!("F-MON-02", "T-MON-01");
    for facet in [Facet::Stat, Facet::InnerPid] {
        let s = scene();
        s.running("stream-a", Surface::Podstage, 1);
        s.playing("stream-a", &playing_json());
        let runner = || {
            s.w.procs()
                .add_complete(4100, "podstage")
                .start(500)
                .inner_pid(7)
        };
        runner().unreadable(facet);
        let mut m = Monitor::at(&s.root());
        assert!(session(&s.snap(&mut m), "stream-a").game.is_none());
        // Read again, it is the runner: the same monitor finds it.
        s.w.procs().remove(4100);
        runner();
        let found = session(&s.snap(&mut m), "stream-a").game.is_some();
        assert!(found, "{facet:?}");
    }
}

#[test]
fn test_snapshot_names_the_games_the_desktop_holds() {
    covers!("F-MON-01");
    let game = |id: &str, name: &str, exe: &str| {
        format!(
            "\n[[game]]\nid = \"{id}\"\nname = \"{name}\"\nkind = \"proton\"\n\
             target = \"/srv/games/{exe}\"\nprefix_mode = \"shared\"\n\
             compat_tool = \"GE-Proton9-20\"\nhost_lock = \"{exe}\"\n"
        )
    };
    let tail = game("demo-racer", "Demo Racer", "Racer.exe")
        + &game("sample-quest", "Sample Quest", "Quest.exe");
    let s = scene_with(&tail);
    s.running("stream-a", Surface::Podstage, 1);
    s.w.run()
        .on(
            "podman",
            ["container", "inspect", "--format", "{{.State.Pid}}"],
        )
        .ok("3000\n");
    assert!(s.one("stream-a").desktop_games.is_empty());
    s.w.procs()
        .add_complete(2100, "wine64")
        .cmdline(["wine", "Racer.exe"]);
    assert_eq!(s.one("stream-a").desktop_games, ["Demo Racer"]);
}

#[test]
fn test_strict_types_in_playing_json() {
    covers!("F-MON-02");
    let s = scene();
    s.running("stream-a", Surface::Podstage, 1);
    s.w.procs()
        .add_complete(4100, "podstage")
        .start(500)
        .inner_pid(7);
    let good = playing_json();
    s.playing("stream-a", &good);
    assert!(s.one("stream-a").game.is_some());
    let other = STARTED - 1;
    for bad in [
        good.replace(r#""pid":7"#, r#""pid":true"#),
        good.replace(r#""pid":7"#, r#""pid":"7""#),
        good.replace(r#""pid_start":500"#, r#""pid_start":null"#),
        good.replace(&STARTED.to_string(), "true"),
        good.replace(&STARTED.to_string(), &other.to_string()),
        good.replace(r#""since":"x""#, r#""since":"x","more":1"#),
        good.replace("0123456789abcdef", ""),
        "[]".to_owned(),
    ] {
        s.playing("stream-a", &bad);
        assert!(s.one("stream-a").game.is_none(), "{bad}");
    }
    // A link planted at the file is not followed.
    let file = s.home("stream-a").join(".cache/podstage/playing.json");
    let outside = s.w.root().join("outside.json");
    put(&outside, good.as_bytes());
    fs::remove_file(&file).unwrap();
    symlink(&outside, &file).unwrap();
    assert!(s.one("stream-a").game.is_none());
}

#[test]
fn test_big_picture_game_is_the_one_below_its_container() {
    covers!("F-MON-02");
    let s = scene();
    s.w.host_steam().app(1234, "Example Game");
    s.running("stream-a", Surface::Bigpicture, 1);
    s.w.run()
        .on(
            "podman",
            ["container", "inspect", "--format", "{{.State.Pid}}"],
        )
        .ok("3000\n");
    s.w.procs().add_complete(3000, "catatonit");
    let reaper = |app: &str| {
        vec![
            "/x/reaper".to_owned(),
            "SteamLaunch".to_owned(),
            format!("AppId={app}"),
            "--".to_owned(),
        ]
    };
    // The desktop's own game, first in pid order, is not the session's.
    s.w.procs()
        .add_child(2000, 1, "reaper")
        .cmdline(reaper("999"));
    s.w.procs().add_child(3100, 3000, "steam");
    s.w.procs()
        .add_child(3200, 3100, "reaper")
        .cmdline(reaper("0"));
    assert!(s.one("stream-a").game.is_none());
    s.w.procs()
        .add_child(3300, 3100, "reaper")
        .cmdline(reaper("1234"));
    let game = s.one("stream-a").game.unwrap();
    assert_eq!(
        (game.name.as_str(), game.appid),
        ("Example Game", Some(1234))
    );
    assert!(game.game.is_none());
    s.w.procs().remove(3300);
    s.w.procs()
        .add_child(3300, 3100, "reaper")
        .cmdline(reaper("5678"));
    assert_eq!(s.one("stream-a").game.unwrap().name, "5678");
}

#[test]
fn test_big_picture_game_takes_the_init_from_the_listing() {
    // The state poll hands its listing's rows over: the init pid podman
    // listed is taken, no second question per poll.
    covers!("F-MON-02");
    let s = scene();
    s.w.host_steam().app(1234, "Example Game");
    s.running("stream-a", Surface::Bigpicture, 1);
    s.w.procs().add_complete(3000, "catatonit");
    s.w.procs().add_child(3100, 3000, "steam");
    s.w.procs().add_child(3300, 3100, "reaper").cmdline([
        "/x/reaper",
        "SteamLaunch",
        "AppId=1234",
        "--",
    ]);
    let rows = [PsRow {
        id: container_id(1),
        name: "podstage-session-stream-a".to_owned(),
        sid: sid("stream-a"),
        state: "running".to_owned(),
        pid: Some(3000),
    }];
    let mut m = Monitor::at(&s.root());
    let snap = m.snapshot_with(&s.ctx, &s.config(), Some(&rows));
    let a = session(&snap, "stream-a");
    assert_eq!(a.running, Inspect::Running);
    assert_eq!(a.game.as_ref().unwrap().name, "Example Game");
    assert!(s.w.run().calls().iter().all(|c| c.program != "podman"));
    // podman silent on the listing: the session counts as running.
    let snap = m.snapshot_with(&s.ctx, &s.config(), None);
    assert_eq!(session(&snap, "stream-a").running, Inspect::NoAnswer);
    // A listing without the container: not running, nothing probed.
    let snap = m.snapshot_with(&s.ctx, &s.config(), Some(&[]));
    assert_eq!(session(&snap, "stream-a").running, Inspect::Absent);
}

fn perf_json(ts: u64, samples: i64, fps: &str) -> String {
    format!(
        r#"{{"schema":1,"source":"ferriscope","ts":{ts},"app_id":1,"samples":{samples},"fps":{fps},"later":1}}"#
    )
}

#[test]
fn test_perf_needs_a_fresh_file_of_this_session() {
    covers!("F-MON-04");
    let s = scene();
    s.running("stream-a", Surface::Bigpicture, 1);
    assert!(s.one("stream-a").perf.is_none());
    s.perf("stream-a", &perf_json(STARTED + 1, 60, "59.9"), 6);
    let perf = s.one("stream-a").perf.unwrap();
    assert_eq!((perf.samples, perf.fps), (60, Some(59.9)));
    s.perf("stream-a", &perf_json(STARTED + 1, 0, "0"), 0);
    let perf = s.one("stream-a").perf.unwrap();
    assert_eq!((perf.samples, perf.fps), (0, None));
    for (json, ago) in [
        (perf_json(STARTED + 1, 60, "60"), 7),
        (perf_json(STARTED - 1, 60, "60"), 0),
        (perf_json(STARTED + 1, -1, "60"), 0),
        (perf_json(STARTED + 1, 60, "true"), 0),
        ("{".to_owned(), 0),
    ] {
        s.perf("stream-a", &json, ago);
        assert!(s.one("stream-a").perf.is_none(), "{json} {ago} s old");
    }
}

/// Nothing measures the launcher's games: the stream's rate stands in,
/// there alone.
#[test]
fn test_the_launcher_shows_the_streams_rate() {
    covers!("F-MON-04");
    let fps = |surface: Surface, fps: f64, extra: &str| {
        let s = scene_with(extra);
        s.running("stream-a", surface, 1);
        let at = s.ctx.unix_secs();
        put(
            s.w.paths().share_dir(&sid("stream-a")).join("stats.json"),
            stats_json(at, fps).as_bytes(),
        );
        let seen = s.one("stream-a");
        assert_eq!(seen.quality.map(|q| q.fps), Some(fps));
        seen.perf.map(|p| (p.fps, p.samples))
    };
    let launcher = Surface::Podstage;
    assert_eq!(fps(launcher, 41.0, ""), Some((Some(41.0), 41)));
    // The picture of a still screen, sent again once a second.
    assert_eq!(fps(launcher, 1.0, ""), None);
    assert_eq!(fps(launcher, 0.0, ""), None);
    let off = "\n[host]\nperf_metrics = false\n";
    assert_eq!(fps(launcher, 41.0, off), None);
    // The probe measures Steam's games; its missing file is no reason to
    // guess.
    assert_eq!(fps(Surface::Bigpicture, 41.0, ""), None);
}

/// `stats.json` of a stream at 60 fps that sent `fps` pictures.
fn stats_json(at: u64, fps: f64) -> String {
    serde_json::json!({
        "at": at, "fps": fps, "bitrate_kbps": 20000.0, "encode_ms": 3.0,
        "gpu_encode_ms": null, "frames_total": 100, "key_frames_total": 1,
        "round_trip_ms": 2.0, "loss_percent": 0.0,
        "stream": {
            "width": 1920, "height": 1080, "fps": 60, "bitrate": 20_000_000,
            "codec": "hevc", "dynamic_range": "sdr", "chroma": "yuv420",
        },
    })
    .to_string()
}

#[test]
fn test_preview_is_this_sessions_fresh_frame() {
    covers!("F-MON-05");
    let s = scene_with("\n[host]\npreview_keep_last = false\n");
    let a = sid("stream-a");
    // No session: a frame of an earlier run is not shown.
    s.thumb("stream-a", b"png", NOW);
    assert_eq!(monitor::preview(&s.ctx, &a), None);
    s.running("stream-a", Surface::Podstage, 1);
    assert_eq!(monitor::preview(&s.ctx, &a).as_deref(), Some(&b"png"[..]));
    let shown = s.one("stream-a");
    assert_eq!(shown.preview, PreviewState::Ready);
    assert!(shown.preview_age.unwrap() < Duration::from_secs(1));
    // Written before this start.
    s.thumb("stream-a", b"png", STARTED - 1);
    assert_eq!(monitor::preview(&s.ctx, &a), None);
    assert_eq!(s.one("stream-a").preview, PreviewState::Waiting);
    // Stale at max(45, 3 * 10) s; the snapshots above took under 1 s.
    s.thumb("stream-a", b"png", NOW - 43);
    assert!(monitor::preview(&s.ctx, &a).is_some());
    s.thumb("stream-a", b"png", NOW - 45);
    assert_eq!(monitor::preview(&s.ctx, &a), None);
    // A link planted at the frame is not followed.
    let file = s.home("stream-a").join(".cache/podstage/thumb.png");
    fs::remove_file(&file).unwrap();
    let secret = s.w.root().join("secret");
    put_at(&secret, b"secret", NOW);
    symlink(&secret, &file).unwrap();
    assert_eq!(monitor::preview(&s.ctx, &a), None);
    // Past the limit of the route.
    fs::remove_file(&file).unwrap();
    s.thumb("stream-a", &vec![0; 8 * 1024 * 1024 + 1], NOW);
    assert_eq!(monitor::preview(&s.ctx, &a), None);
    assert_eq!(s.one("stream-a").preview, PreviewState::Waiting);
}

#[test]
fn test_preview_interval_zero_is_off_and_keep_last_never_stale() {
    covers!("F-MON-05");
    let s = scene_with("preview_interval_s = 0\n\n[host]\npreview_keep_last = true\n");
    s.running("stream-a", Surface::Podstage, 1);
    s.running("stream-b", Surface::Podstage, 2);
    s.thumb("stream-b", b"png", NOW);
    // A kept frame never comes from before this start.
    s.thumb("stream-a", b"png", STARTED - 1);
    assert_eq!(monitor::preview(&s.ctx, &sid("stream-a")), None);
    s.thumb("stream-a", b"png", STARTED + 1);
    assert!(monitor::preview(&s.ctx, &sid("stream-a")).is_some());
    s.w.advance(Duration::from_secs(3600));
    assert!(monitor::preview(&s.ctx, &sid("stream-a")).is_some());
    assert_eq!(monitor::preview(&s.ctx, &sid("stream-b")), None);
    assert_eq!(s.one("stream-b").preview, PreviewState::Off);
    let e = play::preview(
        &s.ctx,
        Caller::Local,
        PreviewQuery {
            sandbox: sid("stream-b"),
        },
    )
    .unwrap_err();
    assert_eq!(e.code, Code::NoPreview);
    let png = play::preview(
        &s.ctx,
        Caller::Local,
        PreviewQuery {
            sandbox: sid("stream-a"),
        },
    )
    .unwrap();
    assert_eq!(png, b"png");
}

#[test]
fn test_snapshot_shows_the_desktop_beside_a_session() {
    covers!("F-MON-01");
    let s = scene();
    s.w.host_steam().logged_in("player_one");
    let mine = s.home("stream-a").join(".local/share/Steam/config");
    let host = s.w.paths().home.unwrap().join(".local/share/Steam/config");
    fs::create_dir_all(&mine).unwrap();
    fs::copy(host.join("loginusers.vdf"), mine.join("loginusers.vdf")).unwrap();
    s.running("stream-a", Surface::Bigpicture, 1);
    s.w.run()
        .on(
            "podman",
            ["container", "inspect", "--format", "{{.State.Pid}}"],
        )
        .ok("3000\n");
    assert!(!s.one("stream-a").desktop_steam);
    s.w.procs()
        .add_complete(2000, "steamwebhelper")
        .cmdline(["/x/steamwebhelper"])
        .home("/h");
    assert!(s.one("stream-a").desktop_steam);
    // No Steam account runs in a podstage session to clash with.
    s.plant("stream-a", Kind::Play, Surface::Podstage, 1);
    assert!(!s.one("stream-a").desktop_steam);
}

#[test]
fn test_login_session_says_when_the_login_landed() {
    covers!("F-MON-01");
    let s = scene();
    s.plant("stream-a", Kind::Login, Surface::Bigpicture, 1);
    s.pod
        .container("podstage-session-stream-a")
        .id(&container_id(1))
        .state("running")
        .image(IMAGE)
        .session("stream-a")
        .add();
    assert!(!s.one("stream-a").logged_in);
    let mine = s.home("stream-a").join(".local/share/Steam/config");
    put(
        mine.join("loginusers.vdf"),
        b"\"users\"\n{\n\"76561198000000001\"\n{\n\"AccountName\" \"player_one\"\n}\n}\n",
    );
    assert!(s.one("stream-a").logged_in);
}
