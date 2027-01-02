//! The game a Big Picture session starts with (the one its start names, the
//! sandbox's own), and the one a ticket asks for in a running session.

use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use podstage_core::auth::devices::Device;
use podstage_core::error::Result;
use podstage_core::games::model::{self, Roots};
use podstage_core::locks;
use podstage_core::ops::play;
use podstage_core::run::Caller;
use podstage_core::session::lifecycle;
use podstage_proto::Code;
use podstage_proto::api::{StartRequest, StreamKind, StreamRequest, StreamTicket};
use podstage_proto::host::AppCommand;
use podstage_testkit::covers;
use podstage_testkit::fake_streamer::Streamer;

use super::scene::*;
use super::support::*;
use super::{AT, FROM, ask, restream, signed_in, ticket};

const NO_GAME: &str = "the session starts without";

/// stream-a on Big Picture with Steam signed in and `own` in its config;
/// Steam games 1234 and 999 on the host, 777 on its first download, own
/// games `demo-racer` and `gone-game`, whose file is missing.
fn steam_scene(base: u16, own: &str) -> Scene {
    let s = bare(base);
    s.w.sandbox("stream-a").logged_in("player_one");
    s.w.sandbox("stream-b");
    let steam = s.w.host_steam().app(1234, "Game A").app(999, "Game B");
    let steam = steam.app(777, "Game C");
    let manifest = steam.steam().join("steamapps/appmanifest_777.acf");
    let text = fs::read_to_string(&manifest).unwrap();
    let loading = text.replace("\"StateFlags\"\t\t\"4\"", "\"StateFlags\"\t\t\"1026\"");
    assert_ne!(loading, text);
    fs::write(&manifest, loading).unwrap();
    let root = s.root();
    put(root.join("games/racer/run.sh"), b"#!/bin/sh\n");
    let game = |id: &str, name: &str, dir: &str| {
        format!(
            "[[game]]\nid = \"{id}\"\nname = \"{name}\"\nkind = \"native\"\n\
             target = \"{}/games/{dir}/run.sh\"\nprefix_mode = \"none\"\n",
            root.display()
        )
    };
    let games = game("demo-racer", "Demo Racer", "racer") + &game("gone-game", "Gone", "gone");
    s.config_with(&format!("steam = true\n{own}\n"), "", &games);
    proven(&s);
    s.runs();
    s
}

fn with_game(game: Option<&str>) -> StartRequest {
    StartRequest {
        game: game.map(str::to_owned),
        ..req("stream-a")
    }
}

/// Starts stream-a for `caller` with `game`; what the start said.
fn start(s: &Scene, caller: Caller, game: Option<&str>) -> Vec<String> {
    let lines = Lines::default();
    lifecycle::start_on(&s.ctx, caller, &with_game(game), &lines, &s.host).unwrap();
    lines.0.lock().unwrap().clone()
}

/// What the record of stream-a queues, and whether it ends with it.
fn queued(s: &Scene) -> (Option<u64>, bool) {
    let record = s.record("stream-a").unwrap();
    (record.app, record.ends_with_app)
}

/// The shortcut id of own game `id` in stream-a.
fn id64(s: &Scene, id: &str) -> u64 {
    let cfg = podstage_core::config::load(&s.ctx).unwrap();
    let shown = model::shown(&cfg, &Roots::resolve(&s.ctx.paths), &sid("stream-a")).unwrap();
    shown.iter().find(|g| g.id.as_str() == id).unwrap().id64()
}

/// The id `app` launches once Steam is up, and whether it reports the end.
fn launches(app: Option<&AppCommand>) -> Option<(u64, bool)> {
    let script = app.expect("a launch sends its app").command.join(" ");
    let (_, rest) = script.split_once("launch-when-ready ")?;
    let (id, rest) = rest.split_at(rest.find(' ').unwrap());
    Some((id.parse().unwrap(), rest.starts_with(" --report-end")))
}

fn last(streamer: &Streamer) -> Option<(u64, bool)> {
    launches(streamer.prepares().last().expect("a prepare").app.as_ref())
}

/// The start of a device goes straight into the game it names, and the
/// session ends with it; the one of this PC goes into it alone.
#[test]
fn test_a_start_with_a_game_queues_it() {
    covers!("F-SES-12", "F-SES-13");
    let s = steam_scene(56000, "autostart_app = 999");
    let deck = signed_in(&s, "steamdeck");
    let device = || Caller::Device(deck.id.clone());
    start(&s, device(), Some("steam:1234"));
    assert_eq!(queued(&s), (Some(1234), true), "before the autostart");
    let streamer = restream(&s, |o| o);
    ticket(&s, &deck, ask("stream-a")).unwrap();
    assert_eq!(last(&streamer), Some((1234, true)));
    // The next app run of the session starts none.
    drop(streamer);
    let streamer = restream(&s, |o| o);
    ticket(&s, &deck, ask("stream-a")).unwrap();
    assert_eq!(last(&streamer), None);
    drop(streamer);

    let again = |caller, game| {
        assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), None).unwrap());
        start(&s, caller, game)
    };
    again(Caller::Local, Some("steam:1234"));
    assert_eq!(queued(&s), (Some(1234), false));
    // An own game by its shortcut.
    again(device(), Some("demo-racer"));
    assert_eq!(queued(&s), (Some(id64(&s, "demo-racer")), true));
    // No game asked: the sandbox's own, which ends nothing.
    again(device(), None);
    assert_eq!(queued(&s), (Some(999), false));
}

/// The sandbox's own game, and what is not there: the start goes on without
/// it and says so once.
#[test]
fn test_the_game_a_sandbox_starts_with_is_queued_if_it_is_there() {
    covers!("F-SES-13");
    for (n, own, want) in [
        (0, "autostart_app = 1234", Some(1234)),
        (1, "autostart_app = 5678", None),
        (2, "autostart_app = 1234\napps = [999]", None),
        (3, "autostart_game = \"gone-game\"", None),
        (
            4,
            "autostart_game = \"demo-racer\"\nhidden_games = [\"demo-racer\"]",
            None,
        ),
        (5, "autostart_app = 777", None),
    ] {
        let s = steam_scene(56600 + n * 600, own);
        let said = start(&s, Caller::Local, None);
        assert_eq!(queued(&s), (want, false), "{own}");
        let missing = said.iter().filter(|l| l.contains(NO_GAME)).count();
        assert_eq!(missing, usize::from(want.is_none()), "{own}: {said:?}");
    }
    let s = steam_scene(59600, "autostart_game = \"demo-racer\"");
    start(&s, Caller::Local, None);
    assert_eq!(queued(&s), (Some(id64(&s, "demo-racer")), false));
}

/// Without any of it a start and its launch are what they were: nothing
/// queued, no helper, no key in the state.
#[test]
fn test_a_start_without_a_game_is_as_before() {
    covers!("F-SES-13");
    let s = steam_scene(60200, "");
    let deck = signed_in(&s, "steamdeck");
    let said = start(&s, Caller::Device(deck.id.clone()), None);
    assert!(!said.iter().any(|l| l.contains(NO_GAME)), "{said:?}");
    let state = fs::read_to_string(s.state_file("stream-a")).unwrap();
    assert!(!state.contains("\"app\"") && !state.contains("ends_with_app"));
    let streamer = restream(&s, |o| o);
    ticket(&s, &deck, ask("stream-a")).unwrap();
    let app = streamer.prepares()[0].app.clone().unwrap();
    assert_eq!(app.command, ["steam", "-gamepadui"]);
}

/// On podstage's surface the launcher's autostart is the way, and a Steam
/// game none.
#[test]
fn test_the_launcher_takes_no_steam_game() {
    covers!("F-SES-13");
    let s = steam_scene(
        60800,
        "surface = \"podstage\"\nautostart_game = \"demo-racer\"",
    );
    for (game, autostart) in [(None, "demo-racer"), (Some("steam:1234"), "demo-racer")] {
        start(&s, Caller::Local, game);
        assert_eq!(s.games_json("stream-a")["autostart"], autostart);
        assert_eq!(queued(&s), (None, false));
        assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), None).unwrap());
    }
}

fn into(game: &str) -> StreamRequest {
    StreamRequest {
        game: Some(game.to_owned()),
        ..ask("stream-a")
    }
}

/// The running Steam of stream-a: what its pipe got, its console log.
struct Steam {
    pipe: fs::File,
    log: PathBuf,
}

impl Steam {
    fn up(s: &Scene) -> Steam {
        let home = s.home("stream-a");
        let dot = home.join(".steam");
        fs::create_dir_all(&dot).unwrap();
        let path = dot.join("steam.pipe");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &path,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_raw_mode(0o600),
            0,
        )
        .unwrap();
        let pipe = rustix::fs::OFlags::RDWR | rustix::fs::OFlags::NONBLOCK;
        let pipe = rustix::fs::open(&path, pipe, rustix::fs::Mode::empty()).unwrap();
        let steam = Steam {
            pipe: pipe.into(),
            log: home.join(".local/share/Steam/logs/console_log.txt"),
        };
        steam.logs("Client version: 1\nSystem startup time: 9.50 seconds\n");
        steam
    }

    fn logs(&self, text: &str) {
        put(&self.log, text.as_bytes());
    }

    fn got(&mut self) -> String {
        let mut text = String::new();
        let _ = self.pipe.read_to_string(&mut text);
        text
    }
}

const LINE: &str = "'~/.steam/root/ubuntu12_32/steam' 'steam://rungameid/1234'\n";

fn page(s: &Scene, device: &Device, game: &str) -> Result<StreamTicket> {
    let req = StreamRequest {
        kind: StreamKind::Browser,
        ..into(game)
    };
    play::stream_ticket(&s.ctx, Caller::Device(device.id.clone()), req, AT, FROM)
}

/// A launch carries the game asked for in place of the one still queued; a
/// Steam that runs gets it through its pipe, from a browser's ticket too.
#[test]
fn test_a_ticket_brings_its_game_into_the_running_session() {
    covers!("F-SES-13");
    let s = steam_scene(61400, "autostart_app = 999");
    let deck = signed_in(&s, "steamdeck");
    start(&s, Caller::Local, None);
    let mut steam = Steam::up(&s);
    let streamer = restream(&s, |o| o);
    ticket(&s, &deck, into("steam:1234")).unwrap();
    assert_eq!(last(&streamer), Some((1234, false)), "ends nothing");
    assert_eq!(steam.got(), "", "the launch brings it");
    // The device's stream is resumed: Steam runs.
    ticket(&s, &deck, into("steam:1234")).unwrap();
    assert_eq!(steam.got(), LINE);
    ticket(&s, &deck, ask("stream-a")).unwrap();
    assert_eq!(steam.got(), "", "none asked");
    drop(streamer);

    let streamer = restream(&s, |o| o);
    page(&s, &deck, "steam:1234").unwrap();
    let app = streamer.browsers()[0].app.clone();
    assert_eq!(launches(app.as_ref()), Some((1234, false)));
    assert_eq!(steam.got(), "");
    page(&s, &deck, "steam:1234").unwrap();
    assert_eq!(steam.got(), LINE);
}

/// The game of a start that is asked for again keeps its end.
#[test]
fn test_the_queued_game_asked_again_still_ends_its_session() {
    covers!("F-SES-13");
    let s = steam_scene(62000, "");
    let deck = signed_in(&s, "steamdeck");
    start(&s, Caller::Device(deck.id.clone()), Some("steam:1234"));
    let streamer = restream(&s, |o| o);
    ticket(&s, &deck, into("steam:1234")).unwrap();
    assert_eq!(last(&streamer), Some((1234, true)));
}

/// A game that runs is left alone, and so is a Steam that still starts or
/// that reads no pipe: the ticket is the same.
#[test]
fn test_a_busy_steam_gets_no_game() {
    covers!("F-SES-13");
    let s = steam_scene(62600, "");
    let deck = signed_in(&s, "steamdeck");
    start(&s, Caller::Local, None);
    let _streamer = restream(&s, |o| o);
    ticket(&s, &deck, ask("stream-a")).unwrap();
    // No pipe at all: Steam does not run.
    ticket(&s, &deck, into("steam:1234")).unwrap();
    let mut steam = Steam::up(&s);
    let ready = "Client version: 1\nSystem startup time: 9.50 seconds\n";
    for (log, got) in [
        (format!("{ready}Client version: 2\n"), ""),
        (format!("Client version: 0\n{ready}"), LINE),
        ("a long session\n".to_owned(), LINE),
    ] {
        steam.logs(&log);
        ticket(&s, &deck, into("steam:1234")).unwrap();
        assert_eq!(steam.got(), got, "{log}");
    }
    ticket(&s, &deck, into("steam:777")).unwrap();
    assert_eq!(steam.got(), "", "Steam would open its install");
    // The streamer's init is this process ([`proven`]).
    let init = std::process::id();
    let game = ["/x/reaper", "SteamLaunch", "AppId=999", "--"];
    s.procs.add_child(3100, init, "reaper").cmdline(game);
    ticket(&s, &deck, into("steam:1234")).unwrap();
    assert_eq!(steam.got(), "", "a game runs");
    // A link in the pipe's place is not followed.
    s.procs.remove(3100);
    let pipe = s.home("stream-a").join(".steam/steam.pipe");
    fs::rename(&pipe, pipe.with_extension("real")).unwrap();
    std::os::unix::fs::symlink(pipe.with_extension("real"), &pipe).unwrap();
    ticket(&s, &deck, into("steam:1234")).unwrap();
    assert_eq!(steam.got(), "");
}

#[test]
fn test_a_ticket_refuses_a_game_the_sandbox_does_not_hold() {
    covers!("F-SES-13");
    let s = steam_scene(63200, "apps = [1234]");
    let deck = signed_in(&s, "steamdeck");
    start(&s, Caller::Local, None);
    let streamer = restream(&s, |o| o);
    let mut beside = into("steam:1234");
    beside.beside = Some(podstage_proto::host::Sends::Watch);
    for req in [into("steam:999"), into("no-such-game"), into(""), beside] {
        let e = ticket(&s, &deck, req).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{e}");
        assert!(e.extra["fields"]["game"].is_string(), "{e}");
    }
    assert!(streamer.prepares().is_empty());
}

/// A session that ends with its game no longer does once a ticket brings
/// another one into it, and only then.
#[test]
fn test_another_game_takes_the_end_from_its_session() {
    covers!("F-SES-13");
    let s = steam_scene(49400, "");
    let deck = signed_in(&s, "steamdeck");
    start(&s, Caller::Device(deck.id.clone()), Some("steam:1234"));
    let _streamer = restream(&s, |o| o);
    ticket(&s, &deck, ask("stream-a")).unwrap();
    let mut steam = Steam::up(&s);
    ticket(&s, &deck, into("steam:1234")).unwrap();
    assert_eq!(
        (steam.got().as_str(), queued(&s)),
        (LINE, (Some(1234), true))
    );
    // A start or stop holds the session: no order, and the end stays.
    let other = LINE.replace("1234", "999");
    let held = locks::sandbox(&s.ctx, &sid("stream-a"), Duration::ZERO).unwrap();
    std::thread::scope(|t| {
        let asks = || ticket(&s, &deck, into("steam:999")).unwrap();
        t.spawn(asks).join().unwrap();
    });
    assert_eq!((steam.got().as_str(), queued(&s)), ("", (Some(1234), true)));
    drop(held);
    ticket(&s, &deck, into("steam:999")).unwrap();
    assert_eq!((steam.got(), queued(&s)), (other, (Some(1234), false)));
}

/// Whether a game runs is not known without an answer of /proc or podman:
/// nothing is started beside one that may.
#[test]
fn test_no_answer_starts_no_game() {
    covers!("F-SES-13");
    let s = steam_scene(29000, "");
    let deck = signed_in(&s, "steamdeck");
    start(&s, Caller::Local, None);
    let _streamer = restream(&s, |o| o);
    ticket(&s, &deck, ask("stream-a")).unwrap();
    let mut steam = Steam::up(&s);
    s.procs.fail_listing(true);
    ticket(&s, &deck, into("steam:1234")).unwrap();
    assert_eq!(steam.got(), "", "/proc is not listed");
    s.procs.fail_listing(false);

    let me = std::process::id();
    let game = ["/x/reaper", "SteamLaunch", "AppId=999", "--"];
    s.procs.add_child(3100, me, "reaper").cmdline(game);
    let asks = ["container", "inspect", "--format", "{{.State.Pid}}"];
    // The proof of the streamer asks first.
    s.w.run().on("podman", asks).once().ok(&format!("{me}\n"));
    s.w.run().on("podman", asks).no_answer();
    ticket(&s, &deck, into("steam:1234")).unwrap();
    assert_eq!(steam.got(), "", "podman is silent");
}
