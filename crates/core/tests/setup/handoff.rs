//! The service's hand-off of the uninstall: what refuses it, and the argv
//! of the transient unit that runs it.

use std::fs;
use std::time::Duration;

use podstage_core::podman::calls::OLD_CONTAINER;
use podstage_core::run::{Caller, Ctx};
use podstage_core::setup::{udev, uninstall};
use podstage_core::{locks, ops};
use podstage_proto::api::UninstallRequest;
use podstage_proto::{Code, Sid};
use podstage_testkit::{World, covers};

use super::{confirmed, ctx, host, lines, system_file};

const CONFIG: &str = "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\n\
                      [[sandbox]]\nname = \"stream-b\"\nport_base = 48289\n";

fn keep() -> UninstallRequest {
    UninstallRequest::default()
}

const IDS: &str = "--sandbox-ids=stream-a,stream-b";

fn no_firewall(w: &World) {
    w.run().on("firewall-cmd", [""; 0]).not_found();
}

/// Nothing is scheduled, and `systemd-run` takes the unit.
fn schedulable(w: &World) {
    w.run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\ninactive\n", "");
    w.run().on("systemd-run", [""; 0]).ok("");
}

/// The arguments of the last `systemd-run`.
fn handed(w: &World) -> Vec<String> {
    let run = w
        .run()
        .calls()
        .into_iter()
        .rev()
        .find(|c| c.program == "systemd-run")
        .unwrap();
    run.args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

/// A session of the version before runs.
fn old_session(p: &podstage_testkit::PodmanFake) {
    p.image("aaaaaaaaaaaa0009")
        .name("localhost/podstage-runtime:latest")
        .add();
    p.container(OLD_CONTAINER)
        .id("01dc00000001")
        .state("running")
        .image("aaaaaaaaaaaa0009")
        .add();
}

#[test]
fn test_the_service_hands_the_uninstall_off_and_refuses_what_it_cannot_do() {
    covers!("F-SET-07");
    let w = World::new();
    w.config(CONFIG);
    no_firewall(&w);
    let p = w.run().podman();
    let mut ctx = ctx(&w);
    ctx.paths.instance = "dev".into();

    // A session of this instance starts: refused. One that runs is not:
    // the run stops it.
    p.image("aaaaaaaaaaaa0001")
        .name(&ctx.paths.session_image())
        .add();
    p.container("podstage-session-dev-stream-a")
        .id("5e5000000001")
        .state("running")
        .image("aaaaaaaaaaaa0001")
        .session("stream-a")
        .instance("dev")
        .add();
    let sid = Sid::parse("stream-b").unwrap();
    let held = locks::sandbox(&ctx, &sid, Duration::ZERO).unwrap();
    let err = ops::setup::uninstall(&ctx, Caller::Local, keep()).unwrap_err();
    assert_eq!(err.code, Code::SessionRunning);
    assert_eq!(err.extra["sandboxes"], serde_json::json!(["stream-b"]));
    drop(held);

    // Scheduled once; the second ask finds it.
    w.run()
        .on("systemctl", ["--user", "is-active"])
        .once()
        .ran(3, "inactive\ninactive\n", "");
    w.run()
        .on("systemctl", ["--user", "is-active"])
        .ran(0, "active\ninactive\n", "");
    w.run().on("systemd-run", [""; 0]).ok("");
    let handoff = ops::setup::uninstall(&ctx, Caller::Local, keep()).unwrap();
    assert_eq!(handoff.unit, "podstage-uninstall-dev");
    assert_eq!(handoff.delay_s, 5);
    // A non-default instance leaves the host-wide parts to the default one.
    assert!(handoff.root_shell.is_none(), "{handoff:?}");
    let run = w
        .run()
        .calls()
        .into_iter()
        .find(|c| c.program == "systemd-run")
        .unwrap();
    let args: Vec<String> = run
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let launcher = ctx.paths.appimage.clone().unwrap();
    let tail = ["--", launcher.to_str().unwrap(), "uninstall", "--yes"];
    assert!(args.ends_with(&tail.map(String::from)), "{args:?}");
    assert!(
        args.contains(&"--unit=podstage-uninstall-dev".to_owned()),
        "{args:?}"
    );
    assert!(args.contains(&"--on-active=5".to_owned()), "{args:?}");
    assert!(
        args.contains(&"--setenv=PODSTAGE_INSTANCE=dev".to_owned()),
        "{args:?}"
    );
    let err = ops::setup::uninstall(&ctx, Caller::Local, keep()).unwrap_err();
    assert_eq!(err.code, Code::UninstallScheduled);
}

#[test]
fn test_a_session_of_another_version_blocks_only_what_it_may_use() {
    covers!("F-SET-07");
    let w = World::new();
    w.config(CONFIG);
    no_firewall(&w);
    let p = w.run().podman();
    let mut ctx = ctx(&w);
    // An instance: the host-wide root part is the default instance's, so
    // the answer does not depend on this machine's firewall.
    ctx.paths.instance = "dev".into();
    p.image("aaaaaaaaaaaa0009")
        .name("localhost/podstage-runtime:latest")
        .add();
    p.container(OLD_CONTAINER)
        .id("01dc00000001")
        .state("running")
        .image("aaaaaaaaaaaa0009")
        .add();
    let shared = UninstallRequest {
        sandboxes: false,
        shared: true,
        sandbox_ids: confirmed(),
    };

    // Shared pieces may be in use by it: refused, naming the container.
    let err = ops::setup::uninstall(&ctx, Caller::Local, shared.clone()).unwrap_err();
    assert_eq!(err.code, Code::OtherSession, "{err}");
    assert_eq!(err.extra["container"], OLD_CONTAINER);
    assert!(!lines(&w).iter().any(|l| l.starts_with("systemd-run")));

    // Neither option: only this version's unit, entries and images go.
    w.run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\ninactive\n", "");
    w.run().on("systemd-run", [""; 0]).ok("");
    let handoff = ops::setup::uninstall(&ctx, Caller::Local, keep()).unwrap();
    assert_eq!(handoff.unit, "podstage-uninstall-dev");

    // No answer about it is no answer, never "nothing runs".
    let w = World::new();
    w.config(CONFIG);
    no_firewall(&w);
    w.run().podman();
    w.run().on("podman", ["container", "inspect"]).no_answer();
    let mut ctx = super::ctx(&w);
    ctx.paths.instance = "dev".into();
    let err = ops::setup::uninstall(&ctx, Caller::Local, shared).unwrap_err();
    assert_eq!(err.code, Code::NoAnswer, "{err}");
    assert_eq!(err.extra["container"], OLD_CONTAINER);
}

#[test]
fn test_the_handoff_carries_exactly_the_options_set() {
    covers!("F-SET-07");
    let w = World::new();
    w.config(CONFIG);
    w.sandbox("stream-a");
    w.sandbox("stream-b");
    no_firewall(&w);
    w.run().podman();
    schedulable(&w);
    let mut ctx = ctx(&w);
    ctx.paths.instance = "dev".into();
    let launcher = ctx.paths.appimage.clone().unwrap();
    for (sandboxes, shared, flags) in [
        (false, false, &[][..]),
        (true, false, &["--sandboxes", IDS][..]),
        (false, true, &["--shared"][..]),
        (true, true, &["--sandboxes", IDS, "--shared"][..]),
    ] {
        let req = UninstallRequest {
            sandboxes,
            shared,
            sandbox_ids: confirmed(),
        };
        ops::setup::uninstall(&ctx, Caller::Local, req).unwrap();
        let args = handed(&w);
        let mut tail = vec![
            "--".to_owned(),
            launcher.to_string_lossy().into_owned(),
            "uninstall".into(),
            "--yes".into(),
        ];
        tail.extend(flags.iter().map(|f| (*f).to_owned()));
        assert!(args.ends_with(&tail), "{args:?}");
    }
    // The sandboxes are checked, not removed: that is the unit's work.
    assert!(ctx.paths.data_dir.join("homes/stream-a").is_dir());
}

#[test]
fn test_a_launcher_a_unit_cannot_carry_is_refused_before_systemd_run() {
    covers!("F-SET-07", "R-SVC-01");
    let w = World::new();
    w.config(CONFIG);
    no_firewall(&w);
    w.run().podman();
    w.run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\ninactive\n", "");
    let mut ctx = ctx(&w);
    ctx.paths.instance = "dev".into();
    let odd = w.root().join("home/Downloads/100%/podstage.AppImage");
    fs::create_dir_all(odd.parent().unwrap()).unwrap();
    fs::write(&odd, b"appimage bytes").unwrap();
    ctx.paths.appimage = Some(odd);
    let err = ops::setup::uninstall(&ctx, Caller::Local, keep()).unwrap_err();
    assert_eq!(err.code, Code::Invalid, "{err}");
    assert!(!lines(&w).iter().any(|l| l.starts_with("systemd-run")));
}

#[test]
fn test_the_owner_rule_alone_makes_another_versions_session_matter() {
    covers!("F-SET-07", "R-SET-07");
    let w = World::new();
    w.config(CONFIG);
    no_firewall(&w);
    let p = w.run().podman();
    old_session(&p);
    schedulable(&w);
    // The default instance, whose root part removes the owner rule: the
    // session of the version before may rely on it.
    let ctx = ctx(&w);
    let rule = system_file(&w, udev::SESSION_RULE, "rule");
    let err = uninstall::hand_off(&ctx, &host(&w), &keep()).unwrap_err();
    assert_eq!(err.code, Code::OtherSession, "{err}");
    assert_eq!(err.extra["container"], OLD_CONTAINER);
    assert!(!lines(&w).iter().any(|l| l.starts_with("systemd-run")));
    // The modules file alone counts the same.
    fs::remove_file(&rule).unwrap();
    let modules = system_file(&w, udev::MODULES_FILE, "uinput\n");
    let err = uninstall::hand_off(&ctx, &host(&w), &keep()).unwrap_err();
    assert_eq!(err.code, Code::OtherSession, "{err}");
    // Neither file and no option: that session is not asked about.
    fs::remove_file(&modules).unwrap();
    let handoff = uninstall::hand_off(&ctx, &host(&w), &keep()).unwrap();
    assert!(handoff.root_shell.is_none(), "{handoff:?}");

    // podman silent about it, with the rule present: no answer.
    let w = World::new();
    w.config(CONFIG);
    no_firewall(&w);
    w.run().podman();
    w.run().on("podman", ["container", "inspect"]).no_answer();
    let ctx = super::ctx(&w);
    system_file(&w, udev::SESSION_RULE, "rule");
    let err = uninstall::hand_off(&ctx, &host(&w), &keep()).unwrap_err();
    assert_eq!(err.code, Code::NoAnswer, "{err}");
}

#[test]
fn test_another_versions_session_refuses_the_removal_of_sandboxes() {
    covers!("F-SET-07");
    let w = World::new();
    w.config(CONFIG);
    w.sandbox("stream-a");
    no_firewall(&w);
    let p = w.run().podman();
    old_session(&p);
    let mut ctx: Ctx = ctx(&w);
    ctx.paths.instance = "dev".into();
    let with = UninstallRequest {
        sandboxes: true,
        shared: false,
        sandbox_ids: confirmed(),
    };
    let err = ops::setup::uninstall(&ctx, Caller::Local, with).unwrap_err();
    assert_eq!(err.code, Code::OtherSession, "{err}");
    assert_eq!(err.extra["container"], OLD_CONTAINER);
    assert!(!lines(&w).iter().any(|l| l.starts_with("systemd-run")));
    assert!(ctx.paths.data_dir.join("homes/stream-a").is_dir());
}
