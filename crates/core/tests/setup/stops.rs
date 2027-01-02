//! The stop of every session an uninstall makes before it removes
//! anything: through the session's own stop with its final save reconcile,
//! before the run's user part and before a local caller's root part; a
//! stop that fails, or whose reconcile fails, refuses with nothing removed.

use std::fs;

use podstage_core::ops;
use podstage_core::run::{Caller, Ctx, Outcome};
use podstage_core::saves::reconcile::{VaultResult, results_line};
use podstage_core::session::state::{self, Record};
use podstage_core::setup::{udev, uninstall, unit};
use podstage_proto::Code;
use podstage_proto::api::UninstallRequest;
use podstage_testkit::{PodmanFake, World, covers};

use super::guard::{CONFIG, IMAGE_ID, in_place, installed, keep, run, with_sandboxes};
use super::{Quiet, host, lines, system_file};

pub(crate) const CONTAINER: &str = "podstage-session-stream-a";
const CONTAINER_ID: &str = "5e5000000001";

/// A game whose saves sync: the final reconcile runs for it.
pub(crate) const RACER: &str = r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer.sh"
prefix_mode = "none"
[[game.saves]]
host = "~/.local/share/demo-racer"
"#;

/// The session of stream-a runs with demo-racer kept: its state names the
/// container, so its stop runs the final save reconcile.
pub(crate) fn racing(w: &World, ctx: &Ctx, p: &PodmanFake) {
    w.config(&format!("{CONFIG}{RACER}"));
    p.container(CONTAINER)
        .id(CONTAINER_ID)
        .state("running")
        .image(IMAGE_ID)
        .session("stream-a")
        .add();
    kept_state(ctx);
}

/// The state of a session of stream-a in its container with demo-racer
/// kept.
pub(crate) fn kept_state(ctx: &Ctx) {
    kept_state_with(ctx, &["demo-racer"]);
}

/// The state of a session of stream-a in its container with `kept`.
pub(crate) fn kept_state_with(ctx: &Ctx, kept: &[&str]) {
    let home = ctx.paths.data_dir.join("homes/stream-a");
    let record = Record {
        owner: "a-owner".to_owned(),
        started: 100,
        origin: podstage_proto::api::Origin::Surface,
        kind: podstage_core::session::Kind::Play,
        surface: podstage_core::config::Surface::Podstage,
        resolution: "1920x1080@60".to_owned(),
        container: Some(CONTAINER_ID.to_owned()),
        home: home.clone(),
        library_rw: false,
        writes: Some(vec![home]),
        prefixes: Vec::new(),
        kept: kept.iter().map(|k| (*k).to_owned()).collect(),
        app: None,
        ends_with_app: false,
        mouse_keyboard: true,
        lan: None,
    };
    let sid = podstage_proto::Sid::parse("stream-a").unwrap();
    state::save(ctx, &sid, &record).unwrap();
}

/// The vault of `game` in stream-a's session, as the final pass spells it.
pub(crate) fn vault(ctx: &Ctx, game: &str) -> std::path::PathBuf {
    ctx.paths.saves_dir().join("stream-a").join(game)
}

/// The output of a final pass that exits 0: its results line, then a log
/// line.
pub(crate) fn final_pass(results: &[VaultResult]) -> String {
    format!(
        "{}\n2026-12-26 10:00:00 reconcile pair 0: sandbox -> host\n",
        results_line(results)
    )
}

/// A final pass that synced demo-racer.
pub(crate) fn racer_synced(ctx: &Ctx) -> String {
    final_pass(&[VaultResult::synced(&vault(ctx, "demo-racer"))])
}

pub(crate) fn failed(err: &str) -> Outcome {
    Outcome::Ran {
        status: 1,
        out: String::new(),
        err: err.to_owned(),
        truncated: false,
    }
}

fn position(calls: &[String], prefix: &str) -> usize {
    calls
        .iter()
        .position(|l| l.starts_with(prefix))
        .unwrap_or_else(|| panic!("no {prefix}: {calls:?}"))
}

#[test]
fn test_the_run_stops_the_sessions_of_this_instance_first() {
    covers!("F-SET-07", "R-SET-07");
    for req in [keep(), with_sandboxes()] {
        let w = World::new();
        let (ctx, p) = installed(&w);
        racing(&w, &ctx, &p);
        w.run().on("podman", ["exec"]).ok(&racer_synced(&ctx));
        w.run()
            .on("systemctl", ["--user", "is-active"])
            .ran(3, "inactive\ninactive\n", "");
        // Through the session's own stop, before the unit goes: the final
        // save reconcile, then `podman stop`, then the unit that serves it.
        uninstall::run(&ctx, &host(&w), &req, &Quiet).unwrap();
        assert_eq!(p.state_of(CONTAINER).as_deref(), Some("exited"));
        let calls = lines(&w);
        let exec = position(&calls, "podman exec");
        let line = &calls[exec];
        assert!(line.contains(&format!("-- {CONTAINER_ID} ")), "{line}");
        assert!(
            line.contains("saves reconcile") && line.ends_with("--final"),
            "{line}"
        );
        let stop = position(&calls, &format!("podman stop -t 20 -- {CONTAINER_ID}"));
        let unit = position(&calls, "systemctl --user disable --now");
        assert!(exec < stop && stop < unit, "{calls:?}");
        assert!(!unit::path(&ctx.paths).unwrap().exists());
        let homes = ctx.paths.data_dir.join("homes");
        assert_eq!(homes.join("stream-a").is_dir(), !req.sandboxes);
    }
}

#[test]
fn test_a_session_that_does_not_stop_refuses_and_names_its_sandbox() {
    covers!("F-SET-07", "R-SET-07");
    for req in [keep(), with_sandboxes()] {
        let w = World::new();
        let (ctx, p) = installed(&w);
        p.container(CONTAINER)
            .id(CONTAINER_ID)
            .state("running")
            .image(IMAGE_ID)
            .session("stream-a")
            .add();
        w.run()
            .on("podman", ["stop", "-t"])
            .ran(125, "", "Error: refused\n");
        let err = run(&w, &ctx, &req);
        assert_eq!(err.code, Code::SessionRunning, "{err}");
        assert_eq!(err.extra["sandboxes"], serde_json::json!(["stream-a"]));
        assert!(err.detail.contains("stream-a"), "{err}");
        assert!(
            err.detail.contains("nothing of the user part was removed"),
            "{err}"
        );
        in_place(&w, &ctx, &p);
    }
}

#[test]
fn test_a_failed_final_reconcile_refuses_and_keeps_the_home() {
    covers!("F-SET-07", "R-SET-07", "R-SAV-30");
    // The session stopped, but its saves may not be on the host: its HOME
    // never goes, nor anything else.
    let w = World::new();
    let (ctx, p) = installed(&w);
    racing(&w, &ctx, &p);
    w.run()
        .on("podman", ["exec"])
        .answer(failed("the vault is locked\n"));
    let err = run(&w, &ctx, &with_sandboxes());
    assert_eq!(err.code, Code::SavePending, "{err}");
    assert_eq!(err.extra["sandboxes"], serde_json::json!(["stream-a"]));
    assert!(err.detail.contains("final save reconcile"), "{err}");
    assert!(err.detail.contains("the vault is locked"), "{err}");
    assert_eq!(p.state_of(CONTAINER).as_deref(), Some("exited"));
    in_place(&w, &ctx, &p);
    assert!(ctx.paths.data_dir.join("homes/stream-a").is_dir());
    // The stop cleared the session's state; the record refuses the retry.
    let sid = podstage_proto::Sid::parse("stream-a").unwrap();
    assert!(ctx.paths.saves_pending(&sid).is_file());
    let err = run(&w, &ctx, &with_sandboxes());
    assert_eq!(err.code, Code::SavePending, "{err}");
    assert_eq!(err.extra["sandboxes"], serde_json::json!(["stream-a"]));
    in_place(&w, &ctx, &p);
}

#[test]
fn test_the_hand_off_lets_a_running_session_pass() {
    covers!("F-SET-07");
    // The run stops it; the sandbox's own checks still hold.
    let w = World::new();
    let (ctx, p) = installed(&w);
    p.container(CONTAINER)
        .id(CONTAINER_ID)
        .state("running")
        .image(IMAGE_ID)
        .session("stream-a")
        .add();
    w.run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\ninactive\n", "");
    w.run().on("systemd-run", [""; 0]).ok("");
    ops::setup::uninstall(&ctx, Caller::Local, with_sandboxes()).unwrap();
    assert!(lines(&w).iter().any(|l| l.starts_with("systemd-run")));
    assert_eq!(p.state_of(CONTAINER).as_deref(), Some("running"));
}

/// A root part to run: the owner rule and a ufw port of this install, and
/// the head running beside the session.
fn with_root_part(w: &World, ctx: &Ctx, p: &PodmanFake) -> (String, String) {
    let rule = system_file(w, udev::SESSION_RULE, "rule\n");
    system_file(w, "/usr/sbin/ufw", "");
    system_file(w, "/etc/ufw/ufw.conf", "ENABLED=yes\n");
    let ports = "*filter\n-A ufw-user-input -p tcp --dport 47989 -j ACCEPT\n";
    let rules = system_file(w, "/etc/ufw/user.rules", ports);
    fs::write(
        ctx.paths.data_dir.join("ufw-fix.json"),
        r#"{"stream firewall": ["47989/tcp"]}"#,
    )
    .unwrap();
    p.container(&ctx.paths.head_container())
        .id("head0001")
        .head()
        .image(IMAGE_ID)
        .state("running")
        .add();
    (
        rule.to_string_lossy().into_owned(),
        rules.to_string_lossy().into_owned(),
    )
}

#[test]
fn test_the_root_part_runs_only_once_every_session_stopped() {
    covers!("F-SET-07", "R-SET-07");
    let req = UninstallRequest::default();

    // The route's check lets a running session pass: the job stops it. A
    // stop that fails refuses before any root step: rules, ports, unit and
    // head stay, and no pkexec ran.
    let w = World::new();
    let (ctx, p) = installed(&w);
    let (rule, ufw) = with_root_part(&w, &ctx, &p);
    p.container(CONTAINER)
        .id(CONTAINER_ID)
        .state("running")
        .image(IMAGE_ID)
        .session("stream-a")
        .add();
    w.run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\ninactive\n", "");
    uninstall::check_root(&ctx, &host(&w), &req).unwrap();
    w.run()
        .on("podman", ["stop", "-t"])
        .ran(125, "", "Error: refused\n");
    let err = uninstall::root_run(&ctx, &host(&w), &req, &Quiet).unwrap_err();
    assert_eq!(err.code, Code::SessionRunning, "{err}");
    assert_eq!(err.extra["sandboxes"], serde_json::json!(["stream-a"]));
    assert!(err.detail.ends_with("nothing was removed"), "{err}");
    let calls = lines(&w);
    assert!(!calls.iter().any(|l| l.starts_with("pkexec")), "{calls:?}");
    assert_eq!(fs::read_to_string(&rule).unwrap(), "rule\n");
    assert!(fs::read_to_string(&ufw).unwrap().contains("47989"));
    assert!(unit::path(&ctx.paths).unwrap().exists());
    let head = ctx.paths.head_container();
    assert_eq!(p.state_of(&head).as_deref(), Some("running"));
    in_place(&w, &ctx, &p);

    // A local uninstall beside one running session: the route's check
    // passes, the job stops the session, then the dialog runs the root
    // part.
    let w = World::new();
    let (ctx, p) = installed(&w);
    with_root_part(&w, &ctx, &p);
    racing(&w, &ctx, &p);
    w.run().on("podman", ["exec"]).ok(&racer_synced(&ctx));
    w.run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\ninactive\n", "");
    w.run().on("pkexec", [""; 0]).ok("");
    uninstall::check_root(&ctx, &host(&w), &req).unwrap();
    // The fake line prints no marker: what the dialog's run answered is
    // elevate's to judge, not this test's.
    let _ = uninstall::root_run(&ctx, &host(&w), &req, &Quiet);
    assert_eq!(p.state_of(CONTAINER).as_deref(), Some("exited"));
    let calls = lines(&w);
    let stop = position(&calls, &format!("podman stop -t 20 -- {CONTAINER_ID}"));
    let pkexec = position(&calls, "pkexec");
    assert!(stop < pkexec, "{calls:?}");

    // A failed final reconcile refuses before any root step too.
    let w = World::new();
    let (ctx, p) = installed(&w);
    let (rule, _) = with_root_part(&w, &ctx, &p);
    racing(&w, &ctx, &p);
    w.run()
        .on("podman", ["exec"])
        .answer(failed("the vault is locked\n"));
    w.run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\ninactive\n", "");
    let err = uninstall::root_run(&ctx, &host(&w), &req, &Quiet).unwrap_err();
    assert_eq!(err.code, Code::SavePending, "{err}");
    assert!(!lines(&w).iter().any(|l| l.starts_with("pkexec")));
    assert_eq!(fs::read_to_string(&rule).unwrap(), "rule\n");
}
