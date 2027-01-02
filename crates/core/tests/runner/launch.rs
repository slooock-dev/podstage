//! `launch-when-ready` against Steam logs that grow on a script: the
//! clock's sleep moves the time and appends the lines due, so the role
//! runs its whole wait in no time. The logs start as the fixture files of
//! `runner/steam_logs` (a Steam run before the role's start).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use podstage_core::run::Ctx;
use podstage_core::runner::launch::{self, Queued};
use podstage_core::sys::Clock;
use podstage_testkit::{FakeProcs, FakeRun, FixedClock, World, covers};

#[path = "launch/end.rs"]
mod end;

const UI: &str = "steamui_html.txt";
const CONSOLE: &str = "console_log.txt";
/// The sandbox's first process, whose end ends a watch.
const SESSION_PID: u32 = 1;
/// The simulated time after which the session ends: a watch that never
/// ends fails the test instead of holding it.
const SESSION_END: Duration = Duration::from_secs(900);

/// When a scripted line is due.
#[derive(Clone, Copy)]
enum Due {
    /// Seconds after the role's start.
    At(u64),
    /// Seconds after launch `n` (1 for the first).
    AfterLaunch(usize, u64),
}

/// A scripted line appended to a log of `logs`, or a file put in place
/// whole (the old text kept in [`Script::replaced`]).
enum Put {
    Append(&'static str),
    Replace(PathBuf),
}

struct Line {
    due: Due,
    to: Put,
    text: String,
    done: bool,
}

/// The fixture's line `n` (from 0) of `log`.
fn fixture(log: &str, n: usize) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/runner/steam_logs")
        .join(log);
    let text = fs::read_to_string(path).unwrap();
    text.lines().nth(n).unwrap().to_owned()
}

/// A clock that moves on each sleep and appends the lines then due.
struct Script {
    inner: FixedClock,
    start: Instant,
    logs: PathBuf,
    run: Arc<FakeRun>,
    procs: Arc<FakeProcs>,
    lines: Mutex<Vec<Line>>,
    launches: Mutex<Vec<Duration>>,
    replaced: Mutex<Option<String>>,
}

impl Script {
    fn elapsed(&self) -> Duration {
        self.inner.monotonic() - self.start
    }

    fn steam_calls(&self) -> usize {
        self.run
            .calls()
            .iter()
            .filter(|c| c.program == "steam")
            .count()
    }

    fn tick(&self) {
        let now = self.elapsed();
        let mut launches = self.launches.lock().unwrap();
        while launches.len() < self.steam_calls() {
            launches.push(now);
        }
        let mut lines = self.lines.lock().unwrap();
        for line in lines.iter_mut().filter(|l| !l.done) {
            let at = match line.due {
                Due::At(s) => Some(Duration::from_secs(s)),
                Due::AfterLaunch(n, s) => launches.get(n - 1).map(|t| *t + Duration::from_secs(s)),
            };
            if !at.is_some_and(|at| at <= now) {
                continue;
            }
            match &line.to {
                Put::Append(log) => {
                    let mut f = OpenOptions::new()
                        .append(true)
                        .create(true)
                        .open(self.logs.join(log))
                        .unwrap();
                    writeln!(f, "{}", line.text).unwrap();
                }
                Put::Replace(path) => {
                    *self.replaced.lock().unwrap() = fs::read_to_string(path).ok();
                    fs::write(path, &line.text).unwrap();
                }
            }
            line.done = true;
        }
        if now >= SESSION_END {
            self.procs.remove(SESSION_PID);
        }
        assert!(now < SESSION_END * 2, "the role still runs after {now:?}");
    }
}

impl Clock for Script {
    fn now(&self) -> SystemTime {
        self.inner.now()
    }

    fn monotonic(&self) -> Instant {
        self.inner.monotonic()
    }

    fn sleep(&self, d: Duration) {
        self.tick();
        self.inner.sleep(d);
        self.tick();
    }
}

struct Scene {
    /// Holds the temporary root.
    _world: World,
    ctx: Ctx,
    clock: Arc<Script>,
    at: Queued,
}

/// The fixture logs in place, `lines` scripted, `steam` answering.
fn scene(lines: Vec<(Due, &'static str, String)>) -> Scene {
    scene_with(lines, |_| Vec::new())
}

/// [`scene`] with the scripted writes `more` makes from the share dir.
fn scene_with(
    lines: Vec<(Due, &'static str, String)>,
    more: impl FnOnce(&Path) -> Vec<(Due, PathBuf, String)>,
) -> Scene {
    let world = World::new();
    let logs = world.root().join("home/.local/share/Steam/logs");
    let share = world.root().join("share");
    fs::create_dir_all(&logs).unwrap();
    fs::create_dir_all(&share).unwrap();
    for log in [UI, CONSOLE] {
        let from = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/runner/steam_logs")
            .join(log);
        fs::copy(from, logs.join(log)).unwrap();
    }
    let run = Arc::new(FakeRun::new());
    run.on("steam", ["steam://rungameid/1234"]).spawns(4000);
    let procs = Arc::new(FakeProcs::new());
    procs.add_complete(SESSION_PID, "bwrap");
    let inner = FixedClock::new();
    let clock = Arc::new(Script {
        start: inner.monotonic(),
        inner,
        logs: logs.clone(),
        run: run.clone(),
        procs: procs.clone(),
        lines: Mutex::new(
            lines
                .into_iter()
                .map(|(due, log, text)| (due, Put::Append(log), text))
                .chain(
                    more(&share)
                        .into_iter()
                        .map(|(due, path, text)| (due, Put::Replace(path), text)),
                )
                .map(|(due, to, text)| Line {
                    due,
                    to,
                    text,
                    done: false,
                })
                .collect(),
        ),
        launches: Mutex::new(Vec::new()),
        replaced: Mutex::new(None),
    });
    let ctx = Ctx {
        paths: world.paths(),
        run,
        procs,
        clock: clock.clone(),
    };
    let at = Queued {
        logs,
        share,
        session_pid: SESSION_PID,
    };
    Scene {
        _world: world,
        ctx,
        clock,
        at,
    }
}

/// Steam's two browsers come up `at` seconds after the role's start.
fn browsers_at(at: u64) -> Vec<(Due, &'static str, String)> {
    vec![
        (Due::At(at), UI, fixture(UI, 2)),
        (Due::At(at), UI, fixture(UI, 4)),
    ]
}

/// Steam names its startup time `at` seconds after the role's start, its
/// browsers up 9 s before.
fn ready_at(at: u64) -> Vec<(Due, &'static str, String)> {
    let mut lines = browsers_at(at.saturating_sub(9));
    lines.push((Due::At(at), CONSOLE, fixture(CONSOLE, 0)));
    lines
}

impl Scene {
    fn launch(&self) -> i32 {
        launch::run(&self.ctx, &self.at, "1234", false)
    }

    fn launches(&self) -> Vec<Duration> {
        self.clock.tick();
        self.clock.launches.lock().unwrap().clone()
    }

    fn hold(&self) -> Option<String> {
        fs::read_to_string(self.at.share.join("launch.json")).ok()
    }
}

#[test]
fn launch_when_ready_launches_at_most_twice_within_300_s() {
    covers!("F-IMG-04", "T-IMG-02");
    // Steam never takes the launch: two launches, the second after the
    // first's 30 s, then the role gives up. The lines of the run before in
    // the fixture do not count, nor do the browsers 9 s earlier.
    let s = scene(ready_at(20));
    assert_eq!(s.launch(), 0);
    let launches = s.launches();
    assert_eq!(launches.len(), 2, "{launches:?}");
    assert_eq!(launches[0], Duration::from_secs(25), "ready plus 5 s");
    assert_eq!(launches[1] - launches[0], Duration::from_secs(30));
    assert!(s.clock.elapsed() <= Duration::from_secs(300));

    // A LaunchApp after the first launch: Steam took it, no second one.
    let mut lines = ready_at(5);
    lines.push((Due::AfterLaunch(1, 2), CONSOLE, fixture(CONSOLE, 3)));
    let s = scene(lines);
    assert_eq!(s.launch(), 0);
    assert_eq!(s.launches().len(), 1);

    // Steam's UI comes up late: the first launch's 30 s pass 300 s.
    let s = scene(ready_at(280));
    assert_eq!(s.launch(), 0);
    assert_eq!(s.launches().len(), 1);
    assert!(s.clock.elapsed() <= Duration::from_secs(301));

    // Never ready: no launch at all, and the role ends at 300 s.
    let s = scene(Vec::new());
    assert_eq!(s.launch(), 0);
    assert!(s.launches().is_empty());
    assert!(s.clock.elapsed() <= Duration::from_secs(301));

    // An id that is no Steam id runs nothing.
    let s = scene(ready_at(1));
    assert_eq!(launch::run(&s.ctx, &s.at, "12a4", false), 2);
    assert_eq!(
        launch::run(&s.ctx, &s.at, "123456789012345678901", false),
        2
    );
    assert!(s.launches().is_empty());
}

/// A Steam that no longer writes its startup time still gets the game: the
/// browsers' lines count once the startup line is 30 s overdue.
#[test]
fn launch_when_ready_falls_back_to_the_browsers() {
    covers!("F-IMG-04", "T-IMG-02");
    let mut lines = browsers_at(20);
    lines.push((Due::AfterLaunch(1, 1), CONSOLE, fixture(CONSOLE, 7)));
    let s = scene(lines);
    assert_eq!(s.launch(), 0);
    assert_eq!(s.launches(), [Duration::from_secs(50)]);

    // One browser alone is no sign.
    let s = scene(vec![(Due::At(20), UI, fixture(UI, 2))]);
    assert_eq!(s.launch(), 0);
    assert!(s.launches().is_empty());
}

#[test]
fn launch_when_ready_clears_the_hold_at_creating_process() {
    covers!("F-IMG-04", "T-IMG-02");
    let mut lines = ready_at(5);
    lines.extend([
        (Due::AfterLaunch(1, 1), CONSOLE, fixture(CONSOLE, 3)),
        (Due::AfterLaunch(1, 3), CONSOLE, fixture(CONSOLE, 5)),
        // Another game starting leaves the hold.
        (Due::AfterLaunch(1, 50), CONSOLE, fixture(CONSOLE, 6)),
        (Due::AfterLaunch(1, 300), CONSOLE, fixture(CONSOLE, 7)),
    ]);
    let s = scene(lines);
    assert_eq!(s.launch(), 0);
    // Held: one launch only, never a second one.
    assert_eq!(s.launches().len(), 1);
    assert_eq!(s.hold(), None, "the hold is removed at CreatingProcess");
    let ended = s.clock.elapsed();
    assert!(
        ended >= Duration::from_secs(8 + 300) && ended < SESSION_END,
        "the watch ended at {ended:?}"
    );
}

#[test]
fn launch_when_ready_writes_the_hold_and_keeps_a_replaced_one() {
    covers!("F-IMG-04");
    // The hold as the service reads it, written while Steam holds.
    let mut lines = ready_at(5);
    lines.push((Due::AfterLaunch(1, 3), CONSOLE, fixture(CONSOLE, 5)));
    let replaced = r#"{"app": "999", "state": "interstitial", "since": 1}"#;
    let s = scene_with(lines, |share| {
        vec![(
            Due::AfterLaunch(1, 20),
            share.join("launch.json"),
            replaced.to_owned(),
        )]
    });
    let start = s
        .clock
        .now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert_eq!(s.launch(), 0);
    // The watch saw its file replaced at its next look and ended leaving it.
    assert_eq!(s.hold().as_deref(), Some(replaced));
    assert!(s.clock.elapsed() < SESSION_END);
    let seen = s
        .clock
        .replaced
        .lock()
        .unwrap()
        .clone()
        .expect("the hold was written");
    assert!(seen.ends_with("}\n"), "{seen:?}");
    let v: serde_json::Value = serde_json::from_str(seen.trim_end()).unwrap();
    assert_eq!(v["app"], "1234");
    assert_eq!(v["state"], "interstitial");
    let since = v["since"].as_u64().unwrap();
    assert!(
        since >= start,
        "since {since} before the role's start {start}"
    );

    // The session ends: the watch ends and leaves the hold.
    let mut lines = ready_at(5);
    lines.push((Due::AfterLaunch(1, 3), CONSOLE, fixture(CONSOLE, 5)));
    let s = scene(lines);
    assert_eq!(s.launch(), 0);
    assert!(s.hold().is_some());
    assert!(s.clock.elapsed() >= SESSION_END);
}
