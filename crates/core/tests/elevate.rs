//! Root lines run through `pkexec` for a local caller (F-SET-06): the line
//! is the one the core staged, `pkexec`'s own answers have their codes,
//! and the output, capped, is read as `setup.applied` reads it. No real
//! program runs: `pkexec` is the testkit's runner.

use std::fs;
use std::path::PathBuf;

use podstage_core::doctor::{FIREWALL_OPEN, Host, Report, Row, UDEV_INSTALL};
use podstage_core::lease;
use podstage_core::ops;
use podstage_core::run::{Caller, Cmd, Ctx, Outcome};
use podstage_core::setup::{elevate, fix, udev, uninstall};
use podstage_proto::api::{
    AppliedRequest, CheckGroup, CheckStatus, FixRun, SidList, UninstallRequest,
};
use podstage_proto::{Code, Sid};
use podstage_testkit::{Quiet, World, covers};

const CONFIG: &str = "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n";

fn host(w: &World) -> Host {
    Host::under(&w.root().join("host"))
}

fn ctx(w: &World) -> Ctx {
    let mut ctx = w.ctx();
    let appimage = w
        .root()
        .join("home/Downloads/podstage-0.10.5-x86_64.AppImage");
    fs::create_dir_all(appimage.parent().unwrap()).unwrap();
    fs::write(&appimage, b"appimage bytes").unwrap();
    ctx.paths.appimage = Some(appimage);
    ctx.paths.exe = Some(w.root().join("mount/usr/bin/podstage"));
    ctx
}

/// podman's group map, and firewalld running with nothing open.
fn machine(w: &World) {
    w.config(CONFIG);
    w.run()
        .on("podman", ["info", "--format", "json"])
        .ok(&podstage_testkit::fake_podman::info().to_string());
    w.run().on("firewall-cmd", ["--state"]).ok("running\n");
    w.run().on("firewall-cmd", ["--list-ports"]).ok("\n");
    w.run()
        .on("firewall-cmd", ["--query-service=mdns"])
        .ran(1, "no\n", "");
}

fn row(id: &str, fix: podstage_core::doctor::Fix) -> Row {
    Row {
        id: id.to_owned(),
        group: CheckGroup::Host,
        name: id.to_owned(),
        status: CheckStatus::Warn,
        detail: String::new(),
        fix: Some(fix),
    }
}

/// Three root items: the udev checks, then each firewall check.
fn root_rows() -> Report {
    Report {
        rows: vec![
            row("udev-rules", UDEV_INSTALL),
            row("uinput", UDEV_INSTALL),
            row("cuse", UDEV_INSTALL),
            row("mdns-firewall", FIREWALL_OPEN),
            row("stream-firewall", FIREWALL_OPEN),
        ],
        finished: 0,
    }
}

fn nonce(line: &str) -> String {
    let start = line.find("@@podstage-fix-").unwrap() + "@@podstage-fix-".len();
    line[start..].chars().take(8).collect()
}

fn marker(n: &str, item: usize, status: i32) -> String {
    format!("@@podstage-fix-{n} {item} {status}\n")
}

/// The calls of `program` so far.
fn calls_of(w: &World, program: &str) -> Vec<Cmd> {
    w.run()
        .calls()
        .into_iter()
        .filter(|c| c.program == program)
        .collect()
}

fn args(cmd: &Cmd) -> Vec<String> {
    cmd.args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

/// `pkexec` answers what the line would print: every item's marker with
/// status 0, read from the line it was given.
fn pkexec_runs_it(w: &World) {
    w.run().on("pkexec", [""; 0]).answer_with(|cmd: &Cmd| {
        let line = cmd.args[2].to_string_lossy().into_owned();
        let n = nonce(&line);
        let items = line.matches("@@podstage-fix-").count();
        let out: String = (0..items).map(|i| marker(&n, i, 0)).collect();
        Outcome::Ran {
            status: 0,
            out,
            err: String::new(),
            truncated: false,
        }
    });
}

#[test]
fn test_root_line_is_the_staged_one() {
    covers!("F-SET-06", "R-SET-04");
    // A request names a check, never a line.
    for body in [
        r#"{"check": "stream-firewall", "line": "id"}"#,
        r#"{"root_shell": "id"}"#,
        r#"{"commands": ["id"]}"#,
    ] {
        assert!(serde_json::from_str::<FixRun>(body).is_err(), "{body}");
    }
    let w = World::new();
    machine(&w);
    let ctx = ctx(&w);
    let host = host(&w);

    // One check: the line setup.fix_plan hands out for it.
    let plan = fix::plan(&ctx, &host, "stream-firewall").unwrap();
    let staged = fix::staged(&ctx, &host, Some("stream-firewall"), &Quiet).unwrap();
    assert_eq!(Some(staged.line()), plan.root_shell.as_deref());
    // Fix all: the line setup.fix_all hands out for the same rows.
    let all = fix::all_of(&ctx, &host, Caller::Local, &root_rows()).unwrap();
    let every = fix::staged_of(&ctx, &host, &root_rows()).unwrap();
    assert_eq!(Some(every.line()), all.root_shell.as_deref());

    pkexec_runs_it(&w);
    let run = elevate::run(&ctx, &staged).unwrap();
    assert!(run.ok, "{run:?}");
    assert_eq!(run.done, ["stream-firewall"]);
    let run = elevate::run(&ctx, &every).unwrap();
    assert_eq!(
        run.done,
        [
            "udev-rules",
            "uinput",
            "cuse",
            "mdns-firewall",
            "stream-firewall"
        ]
    );
    // pkexec got each line as one argument of `/bin/sh -c`, bounded.
    let pkexec = calls_of(&w, "pkexec");
    assert_eq!(pkexec.len(), 2);
    for (call, line) in pkexec.iter().zip([staged.line(), every.line()]) {
        assert_eq!(args(call), ["/bin/sh", "-c", line]);
        assert_eq!(call.timeout, elevate::TIMEOUT);
        assert_eq!(call.max_output, elevate::OUTPUT_MAX);
    }

    // A check whose fix runs without root, and an id no check has, are
    // refused before a doctor run; so is a check that is fine.
    let asked = w.run().calls().len();
    for id in ["linger", "no-such-check"] {
        let e = fix::check_staged(&ctx, &host, Some(id)).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{id}: {e}");
    }
    assert_eq!(w.run().calls().len(), asked);
    assert!(fix::check_staged(&ctx, &host, None).is_ok());
    let fine = World::new();
    fine.config(CONFIG);
    fine.run().on("firewall-cmd", [""; 0]).not_found();
    let e = fix::staged(&ctx_of(&fine), &host, Some("stream-firewall"), &Quiet).unwrap_err();
    assert_eq!(e.code, Code::NothingToFix, "{e}");
    let empty = Report {
        rows: Vec::new(),
        finished: 0,
    };
    let e = fix::staged_of(&ctx, &host, &empty).unwrap_err();
    assert_eq!(e.code, Code::NothingToFix, "{e}");
}

fn ctx_of(w: &World) -> Ctx {
    w.ctx()
}

#[test]
fn test_uninstall_root_part_is_the_hand_off_line() {
    covers!("F-SET-06", "F-SET-07");
    let w = World::new();
    w.config(CONFIG);
    w.run().on("firewall-cmd", [""; 0]).not_found();
    w.run().podman();
    let systemctl = ["--user", "is-active"];
    w.run()
        .on("systemctl", systemctl)
        .ran(3, "inactive\ninactive\n", "");
    // The unit's own answers, longer than the rule above, win over it.
    let unit = ["--user", "is-active", "podstage-uninstall.timer"];
    let ctx = ctx(&w);
    let host = host(&w);
    let keep = UninstallRequest::default();
    // Nothing of the root part is installed: nothing to run.
    let e = uninstall::staged(&ctx, &host, &keep).unwrap_err();
    assert_eq!(e.code, Code::NothingToFix, "{e}");

    let rule: PathBuf = host.path(udev::SESSION_RULE);
    fs::create_dir_all(rule.parent().unwrap()).unwrap();
    fs::write(&rule, "# owner rule\n").unwrap();
    w.run().on("systemd-run", [""; 0]).ok("");
    uninstall::check_root(&ctx, &host, &keep).unwrap();
    let handoff = uninstall::hand_off(&ctx, &host, &keep).unwrap();
    let chain = handoff.root_shell.unwrap();
    let staged = uninstall::staged(&ctx, &host, &keep).unwrap();
    let n = nonce(staged.line());
    assert_eq!(
        staged.line(),
        format!("( {chain} ) 2>&1; printf '\\n@@podstage-fix-{n} 0 %d\\n' \"$?\"")
    );

    w.run().on("pkexec", [""; 0]).once().ok(&marker(&n, 0, 0));
    w.run().on("pkexec", [""; 0]).once().ok(&marker(&n, 0, 1));
    let run = elevate::run(&ctx, &staged).unwrap();
    assert!(
        run.ok && run.done.is_empty() && run.failed.is_empty(),
        "{run:?}"
    );
    let run = elevate::run(&ctx, &staged).unwrap();
    assert!(!run.ok, "{run:?}");

    // Scheduled already, or the user manager silent: refused before a job,
    // and again by the job before its line is staged.
    w.run().on("systemctl", unit).once().ok("active\n");
    let e = uninstall::check_root(&ctx, &host, &keep).unwrap_err();
    assert_eq!(e.code, Code::UninstallScheduled, "{e}");
    w.run().on("systemctl", unit).once().no_answer();
    let e = uninstall::check_root(&ctx, &host, &keep).unwrap_err();
    assert_eq!(e.code, Code::NoAnswer, "{e}");
    w.run().on("systemctl", unit).once().ok("active\n");
    let e = uninstall::staged(&ctx, &host, &keep).unwrap_err();
    assert_eq!(e.code, Code::UninstallScheduled, "{e}");
    let sandboxes = UninstallRequest {
        sandboxes: true,
        ..UninstallRequest::default()
    };
    let e = uninstall::check_root(&ctx, &host, &sandboxes).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");
}

/// A refusal the hand-off would give for a confirmed sandbox comes before
/// the root part runs, not after it removed the rules: the route's check
/// and the job's staging both ask the sandbox guard.
#[test]
fn test_root_run_never_starts_when_the_sandbox_guard_refuses() {
    covers!("F-SET-06", "F-SET-07");
    let w = World::new();
    w.config(
        "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\n\
         [[sandbox]]\nname = \"stream-b\"\nport_base = 48289\n",
    );
    w.run().on("firewall-cmd", [""; 0]).not_found();
    w.run().podman();
    w.run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\ninactive\n", "");
    w.run()
        .on("pkexec", [""; 0])
        .answer_with(|_| panic!("pkexec ran"));
    let ctx = ctx(&w);
    let host = host(&w);
    let rule: PathBuf = host.path(udev::SESSION_RULE);
    fs::create_dir_all(rule.parent().unwrap()).unwrap();
    fs::write(&rule, "# owner rule\n").unwrap();
    // The login lease of stream-b cannot be read: its Steam may start, and
    // its removal is refused.
    let lease = lease::path(&ctx, &Sid::parse("stream-b").unwrap());
    fs::create_dir_all(lease.parent().unwrap()).unwrap();
    fs::write(&lease, "{").unwrap();
    let both = UninstallRequest {
        sandboxes: true,
        shared: false,
        sandbox_ids: Some(SidList(vec![
            Sid::parse("stream-a").unwrap(),
            Sid::parse("stream-b").unwrap(),
        ])),
    };
    let e = uninstall::check_root(&ctx, &host, &both).unwrap_err();
    assert_eq!(e.code, Code::SandboxSteamOpen, "{e}");
    let e = uninstall::staged(&ctx, &host, &both).unwrap_err();
    assert_eq!(e.code, Code::SandboxSteamOpen, "{e}");
    let e = ops::setup::uninstall(&ctx, Caller::Local, both.clone()).unwrap_err();
    assert_eq!(e.code, Code::SandboxSteamOpen, "the hand-off's answer: {e}");
    assert!(w.run().calls().iter().all(|c| c.program != "pkexec"));
    assert!(rule.exists());
    // Without the sandboxes the root part runs: the guard asks only for
    // what the request removes.
    let keep = UninstallRequest::default();
    uninstall::check_root(&ctx, &host, &keep).unwrap();
}

#[test]
fn test_pkexec_missing_and_dismissed_have_their_codes() {
    covers!("F-SET-06");
    type Reply = fn(&World);
    let cases: [(&str, Reply, Code); 5] = [
        (
            "missing",
            |w| w.run().on("pkexec", [""; 0]).not_found(),
            Code::NoAgent,
        ),
        (
            "no agent",
            |w| {
                w.run().on("pkexec", [""; 0]).ran(
                    127,
                    "",
                    "Error executing command as another user: No authentication agent found.\n",
                )
            },
            Code::NoAgent,
        ),
        (
            "dismissed",
            |w| {
                w.run().on("pkexec", [""; 0]).ran(
                    126,
                    "",
                    "Error executing command as another user: Request dismissed\n",
                )
            },
            Code::Dismissed,
        ),
        (
            "silent",
            |w| w.run().on("pkexec", [""; 0]).no_answer(),
            Code::NoAnswer,
        ),
        (
            "no marker",
            |w| {
                w.run()
                    .on("pkexec", [""; 0])
                    .ran(1, "sh: syntax error\n", "")
            },
            Code::FixFailed,
        ),
    ];
    for (name, reply, code) in cases {
        let w = World::new();
        machine(&w);
        let ctx = ctx(&w);
        let host = host(&w);
        let staged = fix::staged(&ctx, &host, Some("stream-firewall"), &Quiet).unwrap();
        reply(&w);
        let e = elevate::run(&ctx, &staged).unwrap_err();
        assert_eq!(e.code, code, "{name}: {e}");
        // The line stays pending: run by hand, its output is reported.
        let n = nonce(staged.line());
        let req = AppliedRequest {
            check: None,
            output: Some(marker(&n, 0, 0)),
        };
        let applied = fix::applied(&ctx, &host, &req).unwrap();
        assert_eq!(applied.done, ["stream-firewall"], "{name}");
    }

    // An exit of 126 or 127 after the line's markers is the line's, and
    // its markers are read.
    let w = World::new();
    machine(&w);
    let ctx = ctx(&w);
    let host = host(&w);
    let staged = fix::staged(&ctx, &host, Some("stream-firewall"), &Quiet).unwrap();
    let n = nonce(staged.line());
    w.run()
        .on("pkexec", [""; 0])
        .ran(126, &marker(&n, 0, 126), "");
    let run = elevate::run(&ctx, &staged).unwrap();
    assert!(!run.ok, "{run:?}");
    assert_eq!(run.failed, ["stream-firewall"]);
    // Reported once: the same line again names no pending line.
    let e = elevate::run(&ctx, &staged).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");
}

#[test]
fn test_output_is_capped_and_reaches_applied() {
    covers!("F-SET-06", "R-SET-04");
    let w = World::new();
    machine(&w);
    let ctx = ctx(&w);
    let host = host(&w);
    let staged = fix::staged_of(&ctx, &host, &root_rows()).unwrap();
    let n = nonce(staged.line());
    // Item 0's marker first, then more than the cap, then the markers of
    // items 1 and 2: those are cut off and their items count as failed.
    let noise = "x".repeat(elevate::OUTPUT_MAX);
    let out = format!(
        "{}{noise}\n{}{}",
        marker(&n, 0, 0),
        marker(&n, 1, 0),
        marker(&n, 2, 0)
    );
    w.run().on("pkexec", [""; 0]).once().ran(0, &out, "");
    let run = elevate::run(&ctx, &staged).unwrap();
    assert!(
        run.output.len() <= elevate::OUTPUT_MAX,
        "{}",
        run.output.len()
    );
    assert!(run.output.starts_with(&marker(&n, 0, 0)));
    assert!(!run.ok);
    assert_eq!(run.done, ["udev-rules", "uinput", "cuse"]);
    assert_eq!(run.failed, ["mdns-firewall", "stream-firewall"]);
    // The output went to setup.applied's reading: the line is taken.
    let req = AppliedRequest {
        check: None,
        output: Some(run.output.clone()),
    };
    let e = fix::applied(&ctx, &host, &req).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");

    // Standard output and error together: cut at the cap, on a character.
    let staged = fix::staged_of(&ctx, &host, &root_rows()).unwrap();
    let n = nonce(staged.line());
    let out = format!("{}{}", marker(&n, 0, 0), "y".repeat(40 * 1024));
    let err = "\u{e4}".repeat(20 * 1024);
    w.run().on("pkexec", [""; 0]).once().ran(0, &out, &err);
    let run = elevate::run(&ctx, &staged).unwrap();
    assert!(
        run.output.len() <= elevate::OUTPUT_MAX,
        "{}",
        run.output.len()
    );
    assert!(run.output.len() > elevate::OUTPUT_MAX - 4);
    assert!(run.output.ends_with('\u{e4}'));
    assert_eq!(run.done, ["udev-rules", "uinput", "cuse"]);
}
