//! Start gates and admission: the pure rules over the facts and the
//! running sessions (`session::admission`), the reads that fill the facts
//! (`session::gates`), the admission step under the real lock in two
//! processes, and the answers a start remembers.
//!
//! podman never runs and `/proc` is never read here: a scripted runner
//! and a scripted process table (`support/`) answer in their place.

#[path = "support/fake_procs.rs"]
mod fake_procs;
#[path = "support/podman.rs"]
mod fixtures;
#[path = "gates/reads.rs"]
mod reads;
#[path = "gates/rules.rs"]
mod rules;
#[path = "gates/scene.rs"]
mod scene;
#[path = "support/steam_fixture.rs"]
mod steam_fixture;
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use fixtures::session_row;
use podstage_core::config::{self, Surface};
use podstage_core::locks;
use podstage_core::paths::Paths;
use podstage_core::podman::calls::Inspect;
use podstage_core::run::{Caller, Ctx, Outcome};
use podstage_core::session::{Kind, Listing, SessionInfo, gates};
use podstage_core::steam::Fact;
use podstage_proto::{ApiError, Code};
use podstage_testkit::covers;
use scene::{Case, Machine, live, nothing_held, request, reserved, sid};
use support::ran;

#[test]
fn test_silent_podman_refuses_and_never_counts_zero_sessions() {
    covers!("F-SES-06");
    // The listing is silent.
    let machine = Machine::new();
    machine.expect_image();
    machine.fake.expect(fixtures::PS, Outcome::NoAnswer);
    let ctx = machine.ctx(Vec::new());
    let req = request("stream-a");
    let check = || gates::check_with(&ctx, Caller::Local, &req, nothing_held).unwrap();
    let blockers = check();
    let codes: Vec<Code> = blockers.iter().map(|b| b.code).collect();
    assert_eq!(codes, [Code::NoAnswer]);
    assert_eq!(blockers[0].answers, []);
    machine.fake.finish();
    // Silent about the image.
    machine.fake.expect(
        &["podman", "image", "exists", fixtures::IMAGE],
        Outcome::NoAnswer,
    );
    machine.expect_listing(ran(0, "[]"));
    let blockers = check();
    let codes: Vec<Code> = blockers.iter().map(|b| b.code).collect();
    assert_eq!(codes, [Code::NoAnswer]);
    machine.fake.finish();
    // The listing alone: silence is no list of zero sessions.
    machine.fake.expect(fixtures::PS, Outcome::NoAnswer);
    let (sessions, listing) = gates::listing(&ctx);
    assert!(sessions.is_empty());
    assert!(matches!(listing, Listing::NoAnswer(_)), "{listing:?}");
    machine.fake.finish();
    // A listing that answers names the container by its id.
    machine.expect_listing(ran(
        0,
        &fixtures::ps_json(&[session_row("1f2e3d", "c-b", "running", "stream-b", "")]),
    ));
    let (sessions, listing) = gates::listing(&ctx);
    assert_eq!(listing, Listing::Answered { foreign: false });
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].sid, sid("stream-b"));
    assert_eq!(sessions[0].container.as_deref(), Some("1f2e3d"));
    assert_eq!(sessions[0].running, Inspect::Running);
    machine.fake.finish();

    // A session podman is silent about counts, as a reserved one does; a
    // dead or absent one without a held reservation does not.
    let at_limit = |s: SessionInfo| {
        let mut case = Case::new();
        case.cfg.host.max_sessions = 1;
        case.running = vec![s];
        case.codes(Kind::Play)
    };
    let silent = SessionInfo {
        running: Inspect::NoAnswer,
        ..live("stream-b")
    };
    assert_eq!(at_limit(silent), [Code::MaxSessions]);
    assert_eq!(at_limit(reserved("stream-b")), [Code::MaxSessions]);
    for gone in [Inspect::Dead, Inspect::Absent] {
        let stale = SessionInfo {
            running: gone,
            ..live("stream-b")
        };
        assert_eq!(at_limit(stale), []);
    }
    // Nobody listed: refused like silence.
    let mut case = Case::new();
    case.facts.listing = Listing::NotListed;
    assert_eq!(case.codes(Kind::Play), [Code::NoAnswer]);
}

#[test]
fn test_remembered_answers() {
    covers!("F-SES-08");
    let machine = Machine::new();
    machine.write_config("\n[[sandbox]]\nname = \"stream-d\"\nport_base = 51000\nsteam = false\n");
    let ctx = machine.ctx(Vec::new());
    let before = machine.config_bytes();
    // Nothing to remember: the file stays as it is.
    let cfg = config::load(&ctx).unwrap();
    gates::remember(&ctx, &cfg, Kind::Play, &request("stream-a")).unwrap();
    assert_eq!(machine.config_bytes(), before);
    // An explicit surface is the sandbox's from now on.
    let mut req = request("stream-a");
    req.surface = Some(podstage_proto::api::Surface::Podstage);
    gates::remember(&ctx, &cfg, Kind::Play, &req).unwrap();
    let cfg = config::load(&ctx).unwrap();
    let surface = |cfg: &config::Config, name: &str| {
        cfg.sandboxes
            .iter()
            .find(|s| s.name.as_str() == name)
            .unwrap()
            .surface
    };
    assert_eq!(surface(&cfg, "stream-a"), Surface::Podstage);
    // Not for a sandbox without Steam, not from a login.
    let mut steamless = request("stream-d");
    steamless.surface = Some(podstage_proto::api::Surface::Podstage);
    gates::remember(&ctx, &cfg, Kind::Play, &steamless).unwrap();
    let mut login = request("stream-b");
    login.surface = Some(podstage_proto::api::Surface::Podstage);
    gates::remember(&ctx, &cfg, Kind::Login, &login).unwrap();
    let cfg = config::load(&ctx).unwrap();
    assert_eq!(surface(&cfg, "stream-d"), Surface::Bigpicture);
    assert_eq!(surface(&cfg, "stream-b"), Surface::Bigpicture);
    assert!(!cfg.host.close_desktop_steam_remote);
    // "Always close" is the standing answer for every later device start,
    // a login's too.
    let mut always = request("stream-b");
    always.always_close_desktop_steam = true;
    gates::remember(&ctx, &cfg, Kind::Login, &always).unwrap();
    let cfg = config::load(&ctx).unwrap();
    assert!(cfg.host.close_desktop_steam_remote);
    assert_eq!(surface(&cfg, "stream-b"), Surface::Bigpicture);
    let mut case = Case::new();
    case.cfg = cfg;
    case.facts.device = true;
    case.facts.desktop_steam = Fact::Yes;
    assert_eq!(case.codes(Kind::Play), []);
    assert_eq!(case.codes(Kind::Login), []);
}

const HELPER_ENV: &str = "PODSTAGE_TEST_ADMISSION_HELPER";

/// The reservations of the race, one file per admitted start.
fn reserved_dir(root: &Path) -> PathBuf {
    root.join("reserved")
}

fn reservations(root: &Path) -> Vec<SessionInfo> {
    let mut out = Vec::new();
    for entry in fs::read_dir(reserved_dir(root)).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        out.push(reserved(&name));
    }
    out
}

/// A start in a second process: the session lock of its sandbox, then
/// `ready-<sandbox>`, then, once the `go` file exists, the admission step
/// with a listing that reads the reservations and takes 300 ms, the window
/// in which two starts without the admission lock would both count none.
/// Writes `admitted` or the refusal's code and blocker codes to
/// `result-<sandbox>`. Run only that way; a no-op without its variable.
#[test]
#[ignore = "a helper process of the admission race test"]
fn admission_helper_process() {
    let Some(spec) = std::env::var_os(HELPER_ENV) else {
        return;
    };
    let spec = spec.into_string().unwrap();
    let lines: Vec<&str> = spec.lines().collect();
    let [root, name, go] = lines[..] else {
        panic!("bad helper spec {spec:?}");
    };
    let root = Path::new(root);
    let ctx = Ctx::system(Paths::under(root));
    let mut case = Case::new();
    case.cfg.host.max_sessions = 1;
    case.sid = sid(name);
    let _lock = locks::sandbox(&ctx, &case.sid, Duration::from_secs(10)).unwrap();
    fs::write(root.join(format!("ready-{name}")), name).unwrap();
    wait_for(&[Path::new(go).to_path_buf()]);
    let admitted = gates::admit(
        &ctx,
        &case.cfg,
        &case.sid,
        Kind::Play,
        case.facts.clone(),
        || {
            let sessions = reservations(root);
            thread::sleep(Duration::from_millis(300));
            Ok((sessions, Listing::Answered { foreign: false }))
        },
        || {
            fs::write(reserved_dir(root).join(name), name).unwrap();
            Ok(())
        },
    );
    let result = match admitted {
        Ok(()) => "admitted".to_owned(),
        Err(e) => {
            let api = ApiError::from(e);
            let codes: Vec<&str> = api
                .blockers
                .unwrap_or_default()
                .iter()
                .map(|b| b.code.as_str())
                .collect();
            format!("{} {}", api.code.as_str(), codes.join(","))
        }
    };
    fs::write(root.join(format!("result-{name}")), result).unwrap();
}

/// Polls until every one of `files` exists.
fn wait_for(files: &[PathBuf]) {
    let deadline = podstage_testkit::wait::deadline();
    while !files.iter().all(|f| f.exists()) {
        assert!(Instant::now() < deadline, "never there: {files:?}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn starter(root: &Path, name: &str, go: &Path) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "admission_helper_process",
            "--include-ignored",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env(
            HELPER_ENV,
            format!("{}\n{name}\n{}", root.display(), go.display()),
        )
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn test_admission_race_admits_exactly_one() {
    covers!("F-SES-07", "R-SES-05");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(reserved_dir(root)).unwrap();
    let go = root.join("go");
    let names = ["stream-a", "stream-b"];
    let children: Vec<Child> = names.iter().map(|n| starter(root, n, &go)).collect();
    // Both hold their session lock and wait at the barrier: neither has
    // started its admission before the other is ready.
    let ready: Vec<PathBuf> = names
        .iter()
        .map(|n| root.join(format!("ready-{n}")))
        .collect();
    wait_for(&ready);
    fs::write(&go, "go").unwrap();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    let mut results: Vec<String> = names
        .iter()
        .map(|n| fs::read_to_string(root.join(format!("result-{n}"))).unwrap())
        .collect();
    results.sort();
    assert_eq!(results, ["admitted", "blocked max_sessions"]);
    assert_eq!(reservations(root).len(), 1);
}

#[test]
fn test_admission_refuses_before_anything_is_written() {
    covers!("R-SES-05", "F-SES-07");
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::system(Paths::under(dir.path()));
    let case = Case::new();
    let listed = || Ok((vec![live("stream-a")], Listing::Answered { foreign: false }));
    // Outside the session lock of the sandbox: a defect of the caller.
    let outside = gates::admit(
        &ctx,
        &case.cfg,
        &case.sid,
        Kind::Play,
        case.facts.clone(),
        listed,
        || -> podstage_core::error::Result<()> { panic!("reserved outside the lock") },
    )
    .unwrap_err();
    assert_eq!(outside.code, Code::Internal);
    let _lock = locks::sandbox(&ctx, &case.sid, locks::SESSION_WAIT).unwrap();
    // The sandbox runs already: refused, nothing reserved.
    let refused = gates::admit(
        &ctx,
        &case.cfg,
        &case.sid,
        Kind::Play,
        case.facts.clone(),
        listed,
        || -> podstage_core::error::Result<()> { panic!("reserved while blocked") },
    )
    .unwrap_err();
    assert_eq!(refused.code, Code::Blocked);
    let api = ApiError::from(refused);
    assert_eq!(api.code, Code::Blocked);
    let blockers = api.blockers.unwrap();
    assert_eq!(blockers.len(), 1);
    assert_eq!(blockers[0].code, Code::Busy);
    // A listing that fails fails the admission with its error.
    let failed = gates::admit(
        &ctx,
        &case.cfg,
        &case.sid,
        Kind::Play,
        case.facts.clone(),
        || {
            Err(podstage_core::error::Error::new(
                Code::Internal,
                "state unreadable",
            ))
        },
        || -> podstage_core::error::Result<()> { panic!("reserved without a listing") },
    )
    .unwrap_err();
    assert_eq!(failed.detail, "state unreadable");
    // Nothing in the way: reserved once, the lock released after.
    let mut calls = 0;
    gates::admit(
        &ctx,
        &case.cfg,
        &case.sid,
        Kind::Play,
        case.facts.clone(),
        || Ok((Vec::new(), Listing::Answered { foreign: false })),
        || {
            calls += 1;
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(calls, 1);
    let again = locks::admission(&ctx, Duration::ZERO).unwrap();
    drop(again);
    // A blocked error always carries its blockers.
    let mut foreign = case.clone();
    foreign.facts.listing = Listing::Answered { foreign: true };
    let e = gates::blocked(&case.sid, foreign.blockers(Kind::Play));
    assert_eq!(e.code, Code::Blocked);
    assert!(ApiError::from(e).blockers.is_some_and(|b| !b.is_empty()));
}
