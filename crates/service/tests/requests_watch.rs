//! The watch over `request.json` of running sessions (0.11 design 6.10):
//! a request is answered within two seconds, one at a time per sandbox,
//! and without a session nothing is read or run.

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use podstage_core::config::Surface;
use podstage_core::run::Caller;
use podstage_core::session::Kind;
use podstage_core::session::state::{self, Record};
use podstage_proto::api::Origin;
use podstage_proto::api::limits::STATE_CACHE_MS;
use podstage_proto::session_files::{AnswerFile, RequestOp};
use podstage_service::Running;
use podstage_service::tray::notices::{Notices, Told};
use podstage_testkit::{World, covers, sid, wait};

use crate::common::{opts, start_with};

const CONFIG: &str = "schema = 1\n\n\
    [[sandbox]]\nname = \"stream-a\"\nsteam = false\nport_base = 52000\n\n\
    [[sandbox]]\nname = \"stream-b\"\nsteam = false\nport_base = 52300\n";

fn id(n: u8) -> String {
    format!("{n:064x}")
}

struct Scene {
    w: World,
}

impl Scene {
    fn new() -> Scene {
        let w = World::new();
        w.config(CONFIG);
        w.sandbox("stream-a");
        w.sandbox("stream-b");
        fs::create_dir_all(w.paths().locks_dir()).unwrap();
        let name = w.paths().session_image();
        w.run().podman().image("image-a").name(&name).add();
        Scene { w }
    }

    fn home(&self, name: &str) -> PathBuf {
        self.w.paths().data_dir.join("homes").join(name)
    }

    /// `name`'s session since 100, with its container.
    fn plant(&self, name: &str, container: &str) {
        self.plant_kept(name, container, Vec::new());
    }

    /// [`Scene::plant`] with the games the session kept.
    fn plant_kept(&self, name: &str, container: &str, kept: Vec<String>) {
        let ctx = self.w.ctx();
        self.w
            .run()
            .podman()
            .container(&ctx.paths.container_name(&sid(name)))
            .id(container)
            .state("running")
            .image("image-a")
            .session(name)
            .add();
        let record = Record {
            owner: "owner".to_owned(),
            started: 100,
            origin: Origin::Surface,
            kind: Kind::Play,
            surface: Surface::Podstage,
            resolution: "1920x1080@60".to_owned(),
            container: Some(container.to_owned()),
            home: self.home(name),
            library_rw: false,
            writes: Some(vec![self.home(name)]),
            prefixes: Vec::new(),
            kept,
            app: None,
            ends_with_app: false,
            mouse_keyboard: true,
            lan: None,
        };
        state::save(&ctx, &sid(name), &record).unwrap();
    }

    fn file(&self, name: &str, file: &str) -> PathBuf {
        self.home(name).join(".cache/podstage").join(file)
    }

    fn ask(&self, name: &str, text: &str) {
        let path = self.file(name, "request.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// The answer of `name`, waited for.
    fn answer(&self, name: &str) -> AnswerFile {
        let path = self.file(name, "answer.json");
        wait::until("an answer", || path.exists());
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    /// The answer of `name` within [`PERIODS`].
    fn answer_soon(&self, name: &str) -> AnswerFile {
        let path = self.file(name, "answer.json");
        within_periods("an answer", || path.exists());
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn start(&self) -> Running {
        start_with(&self.w, opts())
    }
}

/// The watcher looks once a second. Five periods tell that from a slow
/// look: a period of 5 s or more fails, and a loaded machine keeps four
/// periods of slack. This bound is what the latency tests check; raised
/// to the liveness bound, a watcher that looks every 30 s passes them.
const PERIODS: Duration = Duration::from_secs(5);

/// Returns once `done` holds; fails after [`PERIODS`].
fn within_periods(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + PERIODS;
    while !done() {
        assert!(Instant::now() < end, "no {what} within {PERIODS:?}");
        sleep(Duration::from_millis(20));
    }
}

fn looks(service: &Running) -> u64 {
    service.shared().request_looks.load(Ordering::SeqCst)
}

const STOP: &str = r#"{"op": "stop", "started": 100}"#;
const FOREIGN: &str = r#"{"op": "stop", "started": 99}"#;

#[test]
fn test_request_is_answered_within_five_periods() {
    covers!("F-SES-04");
    let s = Scene::new();
    let service = s.start();
    // Started after the service, as a start from the CLI is.
    s.plant("stream-a", &id(1));
    s.ask("stream-a", STOP);
    let answer = s.answer_soon("stream-a");
    assert!(answer.ok, "{answer:?}");
    assert_eq!(answer.op, Some(RequestOp::Stop));
    assert!(state::load(&s.w.ctx(), &sid("stream-a")).unwrap().is_none());
    assert!(!s.file("stream-a", "request.json").exists());
    service.stop().unwrap();
}

#[test]
fn test_nothing_polls_without_a_session() {
    covers!("F-SES-04");
    let s = Scene::new();
    let service = s.start();
    let before = s.w.run().calls().len();
    s.ask("stream-a", STOP);
    // As long as a look with a session may take: a look without one
    // would have come.
    sleep(PERIODS);
    assert_eq!(looks(&service), 0, "no session, no look");
    assert_eq!(s.w.run().calls().len(), before, "no program ran");
    assert!(s.file("stream-a", "request.json").exists());
    assert!(!s.file("stream-a", "answer.json").exists());

    // With a session the same service looks.
    s.plant("stream-b", &id(2));
    within_periods("look", || looks(&service) > 0);
    assert!(s.file("stream-a", "request.json").exists());
    service.stop().unwrap();
}

#[test]
fn test_answer_written_atomically() {
    covers!("F-SES-04");
    let s = Scene::new();
    s.plant("stream-a", &id(1));
    let answer = s.file("stream-a", "answer.json");
    fs::create_dir_all(answer.parent().unwrap()).unwrap();
    fs::write(&answer, "old").unwrap();
    // A second name of the old file: it keeps the old bytes only when the
    // answer replaces the file instead of writing into it.
    let witness = s.w.root().join("witness");
    fs::hard_link(&answer, &witness).unwrap();
    let service = s.start();
    s.ask("stream-a", FOREIGN);
    wait::until("a new answer", || {
        fs::read(&answer).is_ok_and(|b| b != b"old")
    });
    let written: AnswerFile = serde_json::from_slice(&fs::read(&answer).unwrap()).unwrap();
    assert!(!written.ok, "{written:?}");
    assert_eq!(fs::read(&witness).unwrap(), b"old");
    let names: Vec<_> = fs::read_dir(answer.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["answer.json"], "no temporary file stays");
    service.stop().unwrap();
}

#[test]
fn test_requests_of_one_sandbox_run_one_at_a_time() {
    covers!("F-SES-04");
    let s = Scene::new();
    s.plant("stream-a", &id(1));
    let (release, held) = mpsc::channel::<()>();
    let held = Mutex::new(held);
    let (entered, stopping) = mpsc::channel::<()>();
    let entered = Mutex::new(entered);
    s.w.run()
        .on("podman", ["stop", "-t"])
        .answer_with(move |_| {
            entered.lock().unwrap().send(()).unwrap();
            // A test that failed before releasing must not hang.
            let _ = held.lock().unwrap().recv_timeout(wait::LIVENESS);
            podstage_core::run::Outcome::Ran {
                status: 0,
                out: String::new(),
                err: String::new(),
                truncated: false,
            }
        });
    let service = s.start();
    s.ask("stream-a", STOP);
    stopping.recv_timeout(wait::LIVENESS).unwrap();

    // While the stop of stream-a runs, its next request waits, and another
    // sandbox is answered.
    s.ask("stream-a", FOREIGN);
    s.plant("stream-b", &id(2));
    s.ask("stream-b", FOREIGN);
    let other = s.answer("stream-b");
    assert!(!other.ok, "{other:?}");
    sleep(Duration::from_millis(1500));
    assert!(s.file("stream-a", "request.json").exists());
    assert!(!s.file("stream-a", "answer.json").exists());

    release.send(()).unwrap();
    let answer = s.answer("stream-a");
    assert_eq!(answer.started, Some(100), "{answer:?}");
    service.stop().unwrap();
}

#[test]
fn test_stop_from_inside_is_not_told_as_an_end() {
    covers!("F-SES-04");
    let s = Scene::new();
    s.plant("stream-a", &id(1));
    // The state of a running session samples the host's load.
    s.w.run().on("nvidia-smi", Vec::<String>::new()).not_found();
    let service = s.start();
    let shared = service.shared();
    let mut notices = Notices::new();
    let mut observe = |at: Instant| -> Vec<Told> {
        // Past the state's cache: every look builds anew, as the tray's
        // rebuild after a held end does.
        s.w.advance(Duration::from_millis(STATE_CACHE_MS + 1));
        let state = shared
            .snapshot
            .for_reader(&shared.ctx, &shared.jobs, Some(&Caller::Local))
            .unwrap();
        notices.observe(&state, at, &shared.stops, &|_| None, "en")
    };
    let now = Instant::now();
    assert!(observe(now).is_empty());
    s.ask("stream-a", STOP);
    assert!(s.answer("stream-a").ok);
    // The note follows the answer file by a moment.
    sleep(Duration::from_millis(200));
    assert!(observe(now).is_empty());
    assert!(observe(now + Duration::from_secs(60)).is_empty());
    service.stop().unwrap();
}

const GAME: &str = "\n[[game]]\nid = \"example-game\"\nname = \"Example Game\"\n\
    kind = \"native\"\ntarget = \"/srv/games/example/start.sh\"\nprefix_mode = \"none\"\n\
    [[game.saves]]\nhost = \"~/.local/share/example-game\"\n";

/// The service asks the session of a game that left a process behind for an
/// interim save sync, and no other session.
#[test]
fn test_a_game_that_left_a_process_behind_gets_its_interim_sync() {
    covers!("R-SAV-34");
    let s = Scene::new();
    s.w.config(&format!("{CONFIG}{GAME}"));
    s.w.run()
        .on("podman", ["exec"])
        .ok("2027-01-15T08:00:00Z interim pair 0: sandbox -> host\n");
    let execs = || -> Vec<String> {
        let calls = s.w.run().calls();
        let podman = calls.iter().map(|c| c.display());
        podman.filter(|c| c.contains(" saves ")).collect()
    };
    let game = || vec!["example-game".to_owned()];
    for (name, n, tree) in [
        ("stream-a", 1, r#", "tree": [{"pid": 95, "start": "9"}]"#),
        ("stream-b", 2, ""),
    ] {
        let dir = s.w.paths().saves_dir().join(name).join("example-game");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("lock"), "").unwrap();
        fs::write(dir.join("pairs.json"), "[]\n").unwrap();
        let marker = format!(r#"{{"game": "example-game", "pid": 90, "since": 1.0{tree}}}"#);
        let state = format!(r#"{{"pairs": {{}}, "running": {marker}}}"#);
        fs::write(dir.join("state.json"), state).unwrap();
        s.plant_kept(name, &id(n), game());
    }
    let service = s.start();
    within_periods("interim sync", || !execs().is_empty());
    // Not at every look: the next one is half a minute away.
    sleep(Duration::from_secs(3));
    let execs = execs();
    assert_eq!(execs.len(), 1, "{execs:#?}");
    assert!(execs[0].contains(&id(1)), "{execs:#?}");
    assert!(execs[0].contains(" saves interim "), "{execs:#?}");
    service.stop().unwrap();
}
