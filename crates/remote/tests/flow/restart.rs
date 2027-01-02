//! A running stream this device cannot take over: the restart it offers, who
//! is asked, and what a yes ends.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard};

use podstage_remote::flow::{self, Outcome, Question, Reply, Status, Ui};
use podstage_remote::stream::Codec;
use podstage_testkit::covers;
use serde_json::{Value, json};

use super::support::*;
use super::{HANDSHAKE_500, RANGE_REFUSAL, Script, request};

const ONE: &str = r#"["h264"]"#;
const BOTH: &str = r#"["h264","hevc"]"#;
const STOP: &str = "/api/v1/session/stop";
const START: &str = "/api/v1/session/start";
const LOGIN: &str = "/api/v1/session/login";
const STREAM: &str = "/api/v1/session/stream";

/// What the host runs. A stop of its start ends it, a start runs it anew.
struct World {
    running: bool,
    since: u64,
    login: bool,
    game: Value,
    stream: Value,
    allowed: bool,
    /// Answers the ticket of a running stream.
    ticket: Option<Answer>,
    /// Answers a stop.
    stop: Option<Answer>,
}

fn hevc(phase: &str, device: &str, since: u64) -> Value {
    json!({"state": phase, "device": device, "since": since, "codec": "hevc",
           "mode": {"width": 1280, "height": 800, "fps": 60}})
}

impl World {
    /// A game runs, its stream is `phase`.
    fn new(phase: &str) -> World {
        World {
            running: true,
            since: 7,
            login: false,
            game: json!({"name": "Game A", "appid": null, "game": null}),
            stream: hevc(phase, "tablet", 8),
            allowed: true,
            ticket: None,
            stop: None,
        }
    }

    fn answer(&mut self, r: &Req) -> Answer {
        let job = || reply(202, json!({"job": "j1"}));
        match r.path.as_str() {
            "/api/v1/state" => {
                let mut entry = session("stream-a");
                entry["since"] = json!(self.since);
                entry["login"] = json!(self.login);
                entry["game"] = self.game.clone();
                entry["stream"] = self.stream.clone();
                let sessions = if self.running { vec![entry] } else { vec![] };
                let own = sandbox("stream-a", self.allowed, json!([]));
                ok(state(sessions, vec![own]))
            }
            STOP => match self.stop.take() {
                Some(refused) => refused,
                None => {
                    // `since` names the start: another one is left alone.
                    if r.body["since"] == self.since {
                        (self.running, self.stream) = (false, Value::Null);
                    }
                    job()
                }
            },
            START | LOGIN => {
                (self.running, self.since) = (true, self.since + 1);
                self.login = r.path == LOGIN;
                job()
            }
            STREAM if !self.stream.is_null() => match self.ticket.take() {
                Some(refused) => refused,
                None => ok(ticket()),
            },
            CHECK if self.login => ok(check(false)),
            FINISH => refuse(
                409,
                "blocked",
                json!({"blockers": [{"code": "no_login", "detail": "", "answers": []}]}),
            ),
            _ => plain(true)(r),
        }
    }
}

/// Answers the offered restart.
struct User<'a> {
    script: Script,
    yes: bool,
    offered: Vec<(Status, Option<String>)>,
    /// What happens while the question waits.
    meanwhile: &'a dyn Fn(),
    left: bool,
}

impl Ui for User<'_> {
    fn status(&mut self, status: Status) {
        self.script.status(status);
    }
    fn ask(&mut self, question: Question) -> Reply {
        self.script.ask(question)
    }
    fn pick_resolution(&mut self, _: Vec<String>) -> Option<String> {
        None
    }
    fn decode_ms(&mut self, _: f64) {}
    fn restart(&mut self, why: &Status, game: Option<&str>) -> bool {
        self.offered.push((why.clone(), game.map(str::to_owned)));
        (self.meanwhile)();
        self.yes
    }
    fn cancelled(&self) -> bool {
        self.left && !self.offered.is_empty()
    }
}

struct Ended {
    outcome: Outcome,
    seen: Vec<Status>,
    offered: Vec<(Status, Option<String>)>,
}

struct Run {
    host: FakeHost,
    home: Home,
    world: Arc<Mutex<World>>,
}

impl Run {
    /// A device that decodes `decoders`; `play` is its `podstage-play`.
    fn new(world: World, decoders: &str, play: &str) -> Run {
        let world = Arc::new(Mutex::new(world));
        let seen = world.clone();
        let home = Home::new(&format!("echo \"$@\" >> \"$dir/args\"\n{play}"));
        std::fs::write(
            home.run().join("decoders.sh"),
            format!("echo '{{\"event\":\"decoders\",\"codecs\":{decoders}}}'\n"),
        )
        .expect("decoders script");
        Run {
            host: FakeHost::start(move |r: &Req| seen.lock().expect("world").answer(r)),
            home,
            world,
        }
    }

    fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().expect("world")
    }

    /// How the connect ended, with a user who answers `yes` after
    /// `meanwhile`, or who `left` then.
    fn connect(&self, yes: bool, meanwhile: &dyn Fn(), left: bool) -> Ended {
        let mut ui = User {
            script: Script::default(),
            yes,
            offered: Vec::new(),
            meanwhile,
            left,
        };
        let (client, player, quit) = (
            self.host.client(),
            self.home.player(),
            AtomicBool::new(false),
        );
        let end = flow::connect(&client, &player, &request(false), &mut ui, &quit);
        Ended {
            outcome: end.expect("no call error"),
            seen: ui.script.seen,
            offered: ui.offered,
        }
    }

    /// Stops, starts, Steam logins and tickets the host was asked for.
    fn calls(&self) -> [usize; 4] {
        [STOP, START, LOGIN, STREAM].map(|path| self.host.count(path))
    }
}

/// Every refusal of a running stream, and the status it has today.
fn refusals() -> Vec<(&'static str, Run, Status)> {
    let user = ends("user");
    let locked = Status::CodecLocked(Codec::Hevc);
    let first = format!(
        "if [ ! -e \"$dir/second\" ]; then\n: > \"$dir/second\"\n{HANDSHAKE_500}fi\n{user}"
    );
    let refused = World {
        ticket: Some(refuse(500, "internal", json!({"detail": RANGE_REFUSAL}))),
        ..World::new("grace")
    };
    let range = json!({"detail": "hdr: another range", "fields": {"hdr": "another range"}});
    let in_hdr = World {
        ticket: Some(refuse(400, "invalid", range)),
        ..World::new("grace")
    };
    vec![
        (
            "its dynamic range, by its field",
            Run::new(in_hdr, BOTH, &user),
            Status::OtherRange,
        ),
        (
            "its codec, in the grace",
            Run::new(World::new("grace"), ONE, &user),
            locked.clone(),
        ),
        (
            "its codec, streaming",
            Run::new(World::new("streaming"), ONE, &user),
            locked,
        ),
        (
            "its dynamic range",
            Run::new(refused, BOTH, &user),
            Status::ResumeRefused,
        ),
        (
            "at the handshake",
            Run::new(World::new("grace"), BOTH, &first),
            Status::ResumeRefused,
        ),
    ]
}

#[test]
fn test_a_yes_restarts_the_session_in_what_the_device_needs() {
    covers!("F-RMT-11", "F-CLT-06");
    for (what, run, why) in refusals() {
        let end = run.connect(true, &|| {}, false);
        assert_eq!(end.outcome, Outcome::Returned, "{what}: {:?}", end.seen);
        assert_eq!(end.offered, [(why, Some("Game A".to_owned()))], "{what}");
        let last = [
            Status::Stopping,
            Status::Starting,
            Status::Connecting,
            Status::Streaming,
        ];
        assert!(end.seen.ends_with(&last), "{what}: {:?}", end.seen);
        assert_eq!(run.calls()[..3], [1, 1, 0], "{what}");
        let stop = run.host.last(STOP).body;
        assert_eq!(stop["since"], 7, "{what}: only the session asked about");
        // The new stream is no longer bound to the codec of the old one.
        let args = run.home.read("args");
        let last = args.lines().last().expect("a stream");
        assert!(!last.contains("hevc"), "{what}: {last}");
    }
}

#[test]
fn test_a_no_leaves_the_session_and_the_line_of_today() {
    covers!("F-RMT-11", "F-CLT-06");
    for (what, run, why) in refusals() {
        let end = run.connect(false, &|| {}, false);
        assert_eq!(end.outcome, Outcome::Failed, "{what}");
        assert_eq!(end.offered.len(), 1, "{what}");
        assert_eq!(end.seen.last(), Some(&why), "{what}");
        assert_eq!(run.calls()[..3], [0, 0, 0], "{what}");
    }
}

#[test]
fn test_a_device_that_may_not_stop_it_is_not_asked() {
    covers!("F-RMT-11");
    for (what, run, why) in refusals() {
        run.world().allowed = false;
        let end = run.connect(true, &|| {}, false);
        assert_eq!(end.outcome, Outcome::Failed, "{what}");
        assert_eq!(end.offered, [], "{what}");
        assert_eq!(end.seen.last(), Some(&why), "{what}");
        assert_eq!(run.calls()[..3], [0, 0, 0], "{what}");
    }
    // Allowed, but the host refuses the stop after all.
    let world = World {
        stop: Some(refuse(403, "forbidden", json!({}))),
        ..World::new("grace")
    };
    let run = Run::new(world, ONE, &ends("user"));
    let end = run.connect(true, &|| {}, false);
    assert_eq!(end.outcome, Outcome::Failed);
    let why = Status::CodecLocked(Codec::Hevc);
    assert_eq!(end.seen.last(), Some(&why));
    assert_eq!(run.calls()[..3], [1, 0, 0]);
}

#[test]
fn test_a_stream_this_device_can_show_is_never_offered_a_restart() {
    covers!("F-RMT-11", "F-RMT-09");
    let run = Run::new(World::new("grace"), BOTH, &ends("user"));
    let end = run.connect(true, &|| {}, false);
    assert_eq!(end.outcome, Outcome::Returned);
    assert_eq!(end.offered, []);
    assert_eq!(run.calls(), [0, 0, 0, 1]);
}

#[test]
fn test_a_device_that_took_the_stream_over_meanwhile_keeps_it() {
    covers!("F-RMT-11", "F-RMT-05");
    let run = Run::new(World::new("grace"), ONE, &ends("user"));
    let taken = || {
        let mut world = run.world();
        world.stream = hevc("streaming", "laptop", 20);
        world.ticket = Some(refuse(409, "busy", json!({"in_use_by": "laptop"})));
    };
    let end = run.connect(true, &taken, false);
    assert_eq!(end.outcome, Outcome::Blocked);
    let in_use = Status::InUse("laptop".to_owned());
    assert_eq!(end.seen.last(), Some(&in_use));
    assert_eq!(run.calls(), [0, 0, 0, 1]);
}

#[test]
fn test_a_session_started_anew_meanwhile_is_not_ended() {
    covers!("F-RMT-11");
    let run = Run::new(World::new("grace"), ONE, &ends("user"));
    let anew = || {
        let mut world = run.world();
        (world.since, world.stream) = (30, Value::Null);
    };
    let end = run.connect(true, &anew, false);
    assert_eq!(end.outcome, Outcome::Returned);
    assert_eq!(end.offered.len(), 1);
    assert_eq!(run.calls()[1..], [0, 0, 1], "streamed, not started");
    assert_eq!(run.world().since, 30);
}

#[test]
fn test_leaving_at_the_question_ends_nothing() {
    covers!("F-RMT-11");
    let run = Run::new(World::new("grace"), ONE, &ends("user"));
    let end = run.connect(false, &|| {}, true);
    assert_eq!(end.outcome, Outcome::Cancelled);
    assert_eq!(run.calls(), [0, 0, 0, 0]);
}

#[test]
fn test_a_steam_login_is_restarted_as_one() {
    covers!("F-RMT-11", "F-RMT-06");
    let world = World {
        login: true,
        game: Value::Null,
        ..World::new("grace")
    };
    let run = Run::new(world, ONE, &ends("user"));
    let end = run.connect(true, &|| {}, false);
    assert_eq!(end.offered[0].1, None, "no game is named");
    assert!(end.seen.contains(&Status::LoggingIn));
    assert_eq!(run.calls()[..3], [1, 0, 1]);
}
