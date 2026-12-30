//! The pure rules of `session::admission`: every code with its trigger
//! and its answers, the gate set of a login, the foreign session, and
//! that no request field passes a rule between sessions.

use podstage_proto::host::CONTRACT;
use std::path::PathBuf;

use podstage_core::config::{self, Surface};
use podstage_core::run::Caller;
use podstage_core::session::{
    GameFolders, GameWrites, HostLock, Image, Kind, Listing, RESOLUTION_PRESETS, SessionInfo, gates,
};
use podstage_core::steam::Fact;
use podstage_proto::api::{BLOCKERS, StartAnswer};
use podstage_proto::{Code, Sid};
use podstage_testkit::{FakeProcs, covers};

use super::scene::{
    Case, Machine, every_answer, live, nothing_held, request, sandbox, sid, steam_id,
};
use crate::steam_fixture::ID_A;
use podstage_testkit::fake_run::ran;

use StartAnswer::{
    AlwaysCloseDesktopSteam, CloseSandboxSteam, ConfirmDesktopSteam, Force, LeaveOutTakenOver,
    Resolution,
};

/// One gate: the change that triggers it on a clear start of `stream-a`,
/// and the answers its blocker names for a play start.
struct Row {
    code: Code,
    trigger: fn(&mut Case),
    answers: &'static [StartAnswer],
    /// It holds for a streamed login too.
    login: bool,
}

const ROWS: &[Row] = &[
    Row {
        code: Code::NotSetUp,
        trigger: |c| c.facts.bootstrapped = Fact::No,
        answers: &[],
        login: false,
    },
    Row {
        code: Code::NoLogin,
        trigger: |c| c.facts.logged_in = Fact::No,
        answers: &[],
        login: false,
    },
    Row {
        code: Code::SteamOff,
        trigger: |c| sandbox(&mut c.cfg, "stream-a").steam = false,
        answers: &[],
        login: true,
    },
    Row {
        code: Code::LauncherImage,
        trigger: |c| {
            c.facts.surface = Surface::Podstage;
            c.facts.image = Image::Present {
                launcher: false,
                contract: CONTRACT.to_string(),
            };
        },
        answers: &[],
        login: false,
    },
    Row {
        code: Code::SandboxSteamOpen,
        trigger: |c| c.facts.sandbox_steam = Fact::Yes,
        answers: &[CloseSandboxSteam],
        login: true,
    },
    // A host login lease that waits for its Steam: no flag frees the HOME.
    Row {
        code: Code::SandboxSteamOpen,
        trigger: |c| c.facts.lease_waiting = Fact::Yes,
        answers: &[],
        login: true,
    },
    Row {
        code: Code::ResolutionNeeded,
        trigger: |c| sandbox(&mut c.cfg, "stream-a").resolution = "ask".into(),
        answers: &[Resolution],
        login: true,
    },
    Row {
        code: Code::HostLock,
        trigger: |c| c.facts.host_lock = HostLock::Read(vec!["Example Game".into()]),
        answers: &[Force],
        login: false,
    },
    Row {
        code: Code::DesktopSteam,
        trigger: |c| {
            c.facts.device = true;
            c.facts.desktop_steam = Fact::Yes;
        },
        answers: &[ConfirmDesktopSteam, AlwaysCloseDesktopSteam],
        login: true,
    },
    Row {
        code: Code::DesktopSteamAccount,
        trigger: |c| {
            c.cfg.host.close_desktop_steam = false;
            c.facts.taken_over = true;
            c.facts.desktop_account = Fact::Yes;
        },
        answers: &[ConfirmDesktopSteam, LeaveOutTakenOver],
        login: true,
    },
    Row {
        code: Code::GpuUnknown,
        trigger: |c| c.facts.gpu_known = false,
        answers: &[],
        login: true,
    },
    Row {
        code: Code::ImageMissing,
        trigger: |c| c.facts.image = Image::Missing,
        answers: &[],
        login: true,
    },
    Row {
        code: Code::OtherSession,
        trigger: |c| c.facts.listing = Listing::Answered { foreign: true },
        answers: &[],
        login: true,
    },
    Row {
        code: Code::MaxSessions,
        trigger: |c| {
            c.cfg.host.max_sessions = 1;
            c.running = vec![live("stream-b")];
        },
        answers: &[],
        login: true,
    },
    Row {
        code: Code::LibraryRwExclusive,
        trigger: |c| {
            sandbox(&mut c.cfg, "stream-a").library_rw = true;
            c.running = vec![live("stream-b")];
        },
        answers: &[],
        login: true,
    },
    Row {
        code: Code::SameAccount,
        trigger: |c| {
            c.running = vec![live("stream-b")];
            let b = c.facts.seats.get_mut(&sid("stream-b")).unwrap();
            b.accounts = Some(vec![steam_id(ID_A)]);
        },
        answers: &[],
        login: true,
    },
    Row {
        code: Code::SharedRwPath,
        trigger: |c| {
            // As stream-b started: its state names the folder.
            let mut b = live("stream-b");
            let nested = PathBuf::from("/srv/homes/stream-a/shared");
            let started = b.started_with.as_mut().unwrap();
            started.writes.as_mut().unwrap().push(nested);
            c.running = vec![b];
        },
        answers: &[],
        login: true,
    },
    Row {
        code: Code::NoAnswer,
        trigger: |c| c.facts.listing = Listing::NoAnswer("podman ps gave no answer".into()),
        answers: &[],
        login: true,
    },
    // Nobody read the games the desktop holds: a play start refuses.
    Row {
        code: Code::NoAnswer,
        trigger: |c| c.facts.host_lock = HostLock::NotRead,
        answers: &[],
        login: false,
    },
    // Nobody read the game mounts of the sandbox: every start refuses,
    // whether or not another session runs.
    Row {
        code: Code::NoAnswer,
        trigger: |c| games_not_read(c, "stream-a"),
        answers: &[],
        login: true,
    },
    Row {
        code: Code::Busy,
        trigger: |c| c.facts.busy = true,
        answers: &[],
        login: true,
    },
];

/// The codes of the admission rules between sessions.
const ADMISSION: &[Code] = &[
    Code::OtherSession,
    Code::MaxSessions,
    Code::LibraryRwExclusive,
    Code::SameAccount,
    Code::SharedRwPath,
    Code::NoAnswer,
    Code::Busy,
];

fn games_not_read(case: &mut Case, name: &str) {
    case.facts.seats.get_mut(&sid(name)).unwrap().games = GameWrites::NotRead;
}

fn triggered(row: &Row) -> Case {
    let mut case = Case::new();
    (row.trigger)(&mut case);
    case
}

/// A change to a clear case.
type Change = fn(&mut Case);

#[test]
fn test_every_code_with_its_trigger_and_its_answers() {
    covers!("F-SES-05", "F-SES-06");
    let clear = Case::new();
    assert_eq!(clear.blockers(Kind::Play), []);
    assert_eq!(clear.blockers(Kind::Login), []);
    // Every code of the contract's table has a row.
    for (code, _) in BLOCKERS {
        assert!(ROWS.iter().any(|r| r.code == *code), "{code:?} has no row");
    }
    for row in ROWS {
        let case = triggered(row);
        let all = case.blockers(Kind::Play);
        assert_eq!(all.len(), 1, "{:?} alone: {all:?}", row.code);
        let blocker = &all[0];
        assert_eq!(blocker.code, row.code);
        assert_eq!(blocker.answers, row.answers, "{:?}", row.code);
        assert!(!blocker.detail.is_empty());
        // An answer it names clears it; a request with every other flag
        // does not.
        for answer in row.answers {
            let mut answered = case.clone();
            answered.facts.answers = vec![*answer];
            assert_eq!(answered.blockers(Kind::Play), [], "{answer:?}");
        }
        let mut others = case.clone();
        others.facts.answers = every_answer()
            .into_iter()
            .filter(|a| !row.answers.contains(a))
            .collect();
        assert_eq!(others.codes(Kind::Play), [row.code]);
    }
    let ask = triggered(&ROWS[6]).one(Kind::Play, Code::ResolutionNeeded);
    let presets: Vec<String> = RESOLUTION_PRESETS.iter().map(|p| p.0.to_owned()).collect();
    assert_eq!(ask.choices, Some(presets));
    // A fact that cannot be read is in the way, as `Yes` is; the desktop
    // account is the one exception: not known is not the same
    // account, and that gate guards no data.
    let unknown: &[(Change, &[Code])] = &[
        (|c| c.facts.bootstrapped = Fact::Unknown, &[Code::NotSetUp]),
        (|c| c.facts.logged_in = Fact::Unknown, &[Code::NoLogin]),
        (
            |c| c.facts.sandbox_steam = Fact::Unknown,
            &[Code::SandboxSteamOpen],
        ),
        (
            |c| c.facts.lease_waiting = Fact::Unknown,
            &[Code::SandboxSteamOpen],
        ),
        (
            |c| {
                c.facts.device = true;
                c.facts.desktop_steam = Fact::Unknown;
            },
            &[Code::DesktopSteam],
        ),
        (
            |c| {
                c.cfg.host.close_desktop_steam = false;
                c.facts.taken_over = true;
                c.facts.desktop_account = Fact::Unknown;
            },
            &[],
        ),
        (
            |c| c.facts.image = Image::Unreadable("podman failed".into()),
            &[Code::ImageMissing],
        ),
        (|c| c.facts.listing = Listing::NotListed, &[Code::NoAnswer]),
        (
            |c| {
                c.running = vec![live("stream-b")];
                c.facts.seats.get_mut(&sid("stream-b")).unwrap().accounts = None;
            },
            &[Code::SameAccount],
        ),
        (
            |c| {
                let mut b = live("stream-b");
                b.started_with.as_mut().unwrap().writes = None;
                c.running = vec![b];
            },
            &[Code::SharedRwPath],
        ),
        // A running session without a state: what it started with is not
        // known, never read from the config.
        (
            |c| {
                let mut b = live("stream-b");
                b.started_with = None;
                c.running = vec![b];
            },
            &[Code::LibraryRwExclusive, Code::SharedRwPath],
        ),
        (
            |c| {
                c.running = vec![live("stream-b")];
                c.facts.seats.remove(&sid("stream-a"));
            },
            &[Code::SameAccount, Code::SharedRwPath],
        ),
        // A session of a sandbox the config does not know: judged by its
        // state; its account cannot be read.
        (|c| c.running = vec![live("stream-x")], &[Code::SameAccount]),
        (
            |c| {
                let mut x = live("stream-x");
                x.started_with = None;
                c.running = vec![x];
            },
            &[
                Code::LibraryRwExclusive,
                Code::SameAccount,
                Code::SharedRwPath,
            ],
        ),
    ];
    for (change, codes) in unknown {
        let mut case = Case::new();
        change(&mut case);
        assert_eq!(case.codes(Kind::Play), *codes, "{:?}", case.facts);
    }
    // The waiting lease offers no answer, an unknown Steam of the HOME the
    // close.
    let mut lease = Case::new();
    lease.facts.lease_waiting = Fact::Unknown;
    lease.facts.sandbox_steam = Fact::Yes;
    assert_eq!(lease.one(Kind::Play, Code::SandboxSteamOpen).answers, []);
    let mut open = Case::new();
    open.facts.sandbox_steam = Fact::Unknown;
    let answers = open.one(Kind::Play, Code::SandboxSteamOpen).answers;
    assert_eq!(answers, [CloseSandboxSteam]);
}

#[test]
fn test_login_kind_gate_set() {
    covers!("F-SES-06");
    for row in ROWS {
        let case = triggered(row);
        let codes = case.codes(Kind::Login);
        if row.login {
            assert_eq!(codes, [row.code], "{:?}", row.code);
        } else {
            assert_eq!(codes, [], "{:?} is no gate of a login", row.code);
        }
    }
    // A login writes no shortcuts: the desktop Steam with the same account
    // has no answer there.
    let account = ROWS
        .iter()
        .find(|r| r.code == Code::DesktopSteamAccount)
        .unwrap();
    let blocker = triggered(account).one(Kind::Login, Code::DesktopSteamAccount);
    assert_eq!(blocker.answers, []);
    // A login is Big Picture's: a podstage surface asked for does not
    // lift the Steam gates.
    let mut podstage = triggered(&ROWS[8]);
    podstage.facts.surface = Surface::Podstage;
    assert_eq!(podstage.codes(Kind::Play), []);
    assert_eq!(podstage.codes(Kind::Login), [Code::DesktopSteam]);

    // Everything at once, in the order of the contract's table.
    let mut all = Case::new();
    all.facts.bootstrapped = Fact::No;
    all.facts.logged_in = Fact::No;
    all.facts.sandbox_steam = Fact::Yes;
    sandbox(&mut all.cfg, "stream-a").resolution = "ask".into();
    all.facts.host_lock = podstage_core::session::HostLock::Read(vec!["Demo Racer".into()]);
    all.facts.device = true;
    all.facts.desktop_steam = Fact::Yes;
    all.facts.gpu_known = false;
    all.facts.image = Image::NoAnswer("podman image exists gave no answer".into());
    all.facts.listing = Listing::Answered { foreign: true };
    all.cfg.host.max_sessions = 1;
    sandbox(&mut all.cfg, "stream-a").library_rw = true;
    all.running = vec![live("stream-b")];
    let b = all.facts.seats.get_mut(&sid("stream-b")).unwrap();
    b.accounts = Some(vec![steam_id(ID_A)]);
    let started = all.running[0].started_with.as_mut().unwrap();
    started.writes = Some(vec![PathBuf::from("/srv/homes/stream-a")]);
    all.facts.busy = true;
    use Code::*;
    assert_eq!(
        all.codes(Kind::Play),
        [
            NotSetUp,
            NoLogin,
            SandboxSteamOpen,
            ResolutionNeeded,
            HostLock,
            DesktopSteam,
            GpuUnknown,
            OtherSession,
            MaxSessions,
            LibraryRwExclusive,
            SameAccount,
            SharedRwPath,
            NoAnswer,
            Busy,
        ]
    );
    assert_eq!(
        all.codes(Kind::Login),
        [
            SandboxSteamOpen,
            ResolutionNeeded,
            DesktopSteam,
            GpuUnknown,
            OtherSession,
            MaxSessions,
            LibraryRwExclusive,
            SameAccount,
            SharedRwPath,
            NoAnswer,
            Busy,
        ]
    );
}

#[test]
fn test_foreign_session_blocks_every_start() {
    covers!("F-SES-06", "R-SES-05");
    for name in ["stream-a", "stream-b", "stream-c"] {
        for kind in [Kind::Play, Kind::Login] {
            let mut case = Case::new();
            case.sid = sid(name);
            case.cfg.host.max_sessions = 10;
            case.facts.listing = Listing::Answered { foreign: true };
            case.facts.answers = every_answer();
            let blocker = case.one(kind, Code::OtherSession);
            assert_eq!(blocker.answers, []);
            assert!(blocker.detail.contains("podstage-runtime"), "{blocker:?}");
            assert!(blocker.detail.contains("older"), "{blocker:?}");
        }
    }
    // The runtime session blocks every start, with a detail of its own,
    // and starts only while nothing runs.
    let foreign = {
        let mut case = Case::new();
        case.facts.listing = Listing::Answered { foreign: true };
        case.one(Kind::Play, Code::OtherSession).detail
    };
    let mut case = Case::new();
    case.running = vec![SessionInfo {
        sid: Sid::RUNTIME,
        ..live("stream-c")
    }];
    let runtime = case.one(Kind::Play, Code::OtherSession);
    assert!(runtime.detail.contains("runtime"), "{runtime:?}");
    assert_ne!(runtime.detail, foreign);
    let mut runtime = Case::new();
    runtime.sid = Sid::RUNTIME;
    assert_eq!(runtime.codes(Kind::Play), []);
    runtime.running = vec![live("stream-b")];
    assert_eq!(runtime.codes(Kind::Play), [Code::OtherSession]);
    runtime.running.clear();
    runtime.facts.listing = Listing::Answered { foreign: true };
    assert_eq!(runtime.codes(Kind::Play), [Code::OtherSession]);

    // The reads: the old container is live.
    let machine = Machine::new();
    machine.expect_image();
    machine.expect_listing(ran(
        0,
        &crate::fixtures::ps_json(&[crate::fixtures::ps_row(
            "old",
            "podstage-runtime",
            "running",
            serde_json::json!({}),
        )]),
    ));
    let ctx = machine.ctx(FakeProcs::new());
    let req = request("stream-a");
    let blockers = gates::check_with(&ctx, Caller::Local, &req, nothing_held).unwrap();
    let codes: Vec<Code> = blockers.iter().map(|b| b.code).collect();
    assert_eq!(codes, [Code::OtherSession]);
    machine.fake.finish();
}

#[test]
fn test_no_request_field_overrides_an_admission_code() {
    covers!("F-SES-06", "R-SES-05");
    for row in ROWS.iter().filter(|r| ADMISSION.contains(&r.code)) {
        assert!(row.answers.is_empty(), "{:?} names answers", row.code);
        let kinds = [Kind::Play, Kind::Login];
        for kind in kinds.into_iter().filter(|k| row.login || *k == Kind::Play) {
            let mut case = triggered(row);
            case.facts.answers = every_answer();
            case.facts.device = true;
            let blocker = case.one(kind, row.code);
            assert_eq!(blocker.answers, [], "{:?}", row.code);
        }
    }
    // A request with every field set reaches the facts as answers, and the
    // admission code still holds.
    let machine = Machine::new();
    machine.expect_image();
    let ctx = machine.ctx(FakeProcs::new());
    let cfg = config::load(&ctx).unwrap();
    let mut req = request("stream-a");
    req.resolution = Some("1080p60".into());
    req.surface = Some(podstage_proto::api::Surface::Bigpicture);
    req.force = true;
    req.close_sandbox_steam = true;
    req.confirm_desktop_steam = true;
    req.always_close_desktop_steam = true;
    req.leave_out_taken_over = true;
    let device = podstage_testkit::device();
    let mut facts = gates::facts(&ctx, &cfg, &sid("stream-a"), &req, device).unwrap();
    machine.fake.finish();
    nothing_held(&cfg, &mut facts).unwrap();
    let mut answers = facts.answers.clone();
    answers.sort_by_key(|a| a.as_str());
    let mut every = every_answer();
    every.sort_by_key(|a| a.as_str());
    assert_eq!(answers, every);
    facts.busy = true;
    facts.listing = Listing::Answered { foreign: true };
    let codes: Vec<Code> = podstage_core::session::admission::blockers(
        &cfg,
        &sid("stream-a"),
        Kind::Play,
        &[live("stream-b")],
        &facts,
    )
    .iter()
    .map(|b| b.code)
    .collect();
    assert_eq!(codes, [Code::OtherSession, Code::Busy]);
}

#[test]
fn test_only_one_prefix_both_sessions_write_is_left_to_its_lock() {
    // A prefix folder both sessions write has one prefix lock: one game at
    // a time runs in it (exit 75 for the other). Every other pair of
    // folders that nest refuses, a prefix against a plain mount too: a
    // plain mount writes without the lock.
    covers!("F-SES-06");
    let prefix = PathBuf::from("/srv/games/umu/x");
    let with = |mine: (&[&str], &[&str]), theirs: (&[&str], &[&str])| {
        let paths = |l: &[&str]| l.iter().map(PathBuf::from).collect::<Vec<_>>();
        let mut c = Case::new();
        let a = c.facts.seats.get_mut(&sid("stream-a")).unwrap();
        a.writes.as_mut().unwrap().extend(paths(mine.0));
        a.games = GameWrites::Read(GameFolders {
            mounts: Vec::new(),
            prefixes: paths(mine.1),
        });
        let mut b = live("stream-b");
        let started = b.started_with.as_mut().unwrap();
        started.writes.as_mut().unwrap().extend(paths(theirs.0));
        started.prefixes = paths(theirs.1);
        c.running = vec![b];
        c.codes(Kind::Play)
    };
    let p = prefix.to_str().unwrap();
    let refused = [Code::SharedRwPath];
    // One prefix on both sides: its lock decides.
    assert_eq!(with((&[], &[p]), (&[], &[p])), []);
    // A plain mount around or inside the other's prefix, either side.
    assert_eq!(with((&["/srv/games"], &[]), (&[], &[p])), refused);
    assert_eq!(with((&[], &[p]), (&["/srv/games"], &[])), refused);
    assert_eq!(
        with((&[], &[p]), (&["/srv/games/umu/x/drive_c"], &[])),
        refused
    );
    // Two prefixes that nest have two locks.
    assert_eq!(with((&[], &["/srv/games/umu"]), (&[], &[p])), refused);
    // Apart: nothing in common.
    assert_eq!(
        with((&["/srv/other"], &[p]), (&[], &["/srv/games/umu/y"])),
        []
    );
}
