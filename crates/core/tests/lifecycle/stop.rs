//! The stop: the stamp check before anything, the final save reconcile in
//! the container before `podman stop`, the state removed once podman said
//! the container stopped or is absent, kept while podman is silent, refuses
//! or is missing; a container podman no longer knows counts as stopped only
//! when its streamer was told to stop.

use std::sync::atomic::Ordering;

use podstage_core::run::Outcome;
use podstage_core::session::lifecycle;
use podstage_proto::Code;
use podstage_testkit::covers;

use crate::scene::*;

const RACER: &str = r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer.sh"
prefix_mode = "none"
[[game.saves]]
host = "~/.local/share/demo-racer"
"#;

/// stream-a runs in container 1 since `started` with demo-racer kept.
fn running_racer(base: u16, started: u64) -> Scene {
    let s = scene(base);
    s.config_with("", "", RACER);
    s.running("stream-a", &container_id(1));
    s.plant_kept(
        "stream-a",
        "a-owner",
        started,
        Some(&container_id(1)),
        &["demo-racer"],
    );
    s
}

fn words(s: &Scene, first: &str) -> Vec<Vec<String>> {
    s.podman_calls()
        .into_iter()
        .filter(|c| c[0] == first)
        .collect()
}

#[test]
fn test_stop_with_a_foreign_stamp_touches_nothing() {
    covers!("R-RUN-10", "T-RUN-09", "T-SES-02");
    let s = running_racer(58000, 100);
    s.w.run().on("podman", ["exec"]).ok("");
    let name = s.ctx.paths.container_name(&sid("stream-a"));
    // A stop meant for the start at 99 sees the start at 100: nothing.
    assert!(!lifecycle::stop(&s.ctx, &sid("stream-a"), Some(99)).unwrap());
    assert!(words(&s, "exec").is_empty(), "no final reconcile");
    assert!(words(&s, "stop").is_empty());
    assert_eq!(s.record("stream-a").unwrap().started, 100);
    assert_eq!(s.pod.state_of(&name).as_deref(), Some("running"));
    // No state, a stamp given: nothing either.
    assert!(!lifecycle::stop(&s.ctx, &sid("stream-b"), Some(100)).unwrap());
    // The start it names: stopped.
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(100)).unwrap());
    assert_eq!(s.pod.state_of(&name).as_deref(), Some("exited"));
    assert!(s.record("stream-a").is_none());
}

#[test]
fn test_final_reconcile_before_podman_stop() {
    covers!("F-SES-04", "R-SAV-30", "F-RUN-02", "R-RUN-10");
    let s = running_racer(58600, 100);
    s.w.run().on("podman", ["exec"]).ok("");
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), None).unwrap());
    let calls = s.w.run().calls();
    let exec = calls
        .iter()
        .position(|c| c.args.first().is_some_and(|a| a == "exec"))
        .unwrap();
    let stop = calls
        .iter()
        .position(|c| c.args.first().is_some_and(|a| a == "stop"))
        .unwrap();
    assert!(exec < stop);
    let exec_cmd = &calls[exec];
    assert_eq!(exec_cmd.timeout, std::time::Duration::from_secs(60));
    let args = args_of(exec_cmd);
    // By the id of this instance's container, never by its name.
    assert!(args.contains(&container_id(1)), "{args:?}");
    let at = args.iter().position(|a| a == "saves").unwrap();
    assert_eq!(args[at + 1], "reconcile");
    assert!(args.contains(&"--final".to_owned()));
    let stop_args = args_of(&calls[stop]);
    assert_eq!(stop_args, ["stop", "-t", "20", "--", &container_id(1)]);
    assert!(s.record("stream-a").is_none());

    // A failed reconcile is logged; the stop goes on.
    let s = running_racer(58600, 100);
    s.w.run().on("podman", ["exec"]).answer(Outcome::Ran {
        status: 1,
        out: String::new(),
        err: "the vault is locked\n".to_owned(),
        truncated: false,
    });
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(100)).unwrap());
    assert_eq!(words(&s, "stop").len(), 1);
    assert!(s.record("stream-a").is_none());

    // No state names the container: this instance's live row does; no
    // reconcile without the kept games.
    let s = scene(58600);
    s.running("stream-a", &container_id(3));
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), None).unwrap());
    assert!(words(&s, "exec").is_empty());
    assert_eq!(words(&s, "stop")[0].last().unwrap(), &container_id(3));
}

#[test]
fn test_stop_all_stops_every_session() {
    covers!("F-RUN-02", "R-RUN-10");
    let s = scene(59200);
    s.runs();
    s.start("stream-a").unwrap();
    s.start("stream-b").unwrap();
    let mut stopped = lifecycle::stop_all(&s.ctx).unwrap();
    stopped.sort();
    assert_eq!(stopped, [sid("stream-a"), sid("stream-b")]);
    assert!(lifecycle::status_all(&s.ctx).unwrap().is_empty());
    // podman silent and no state names a container: no answer, not
    // "stopped".
    let s = scene(59200);
    s.plant("stream-a", "a-owner", 100, None);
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
    let e = lifecycle::stop(&s.ctx, &sid("stream-a"), None).unwrap_err();
    assert_eq!(e.code, Code::NoAnswer);
    assert!(s.record("stream-a").is_some());
}

/// `podman stop -t ..` answered with `outcome` from now on, before the
/// table's own answer.
fn stop_answers(s: &Scene, outcome: Outcome) {
    s.w.run().on("podman", ["stop", "-t"]).answer(outcome);
}

fn no_such_container() -> Outcome {
    Outcome::Ran {
        status: 125,
        out: String::new(),
        err: "Error: no container with name or ID found: no such container\n".to_owned(),
        truncated: false,
    }
}

#[test]
fn test_stop_with_a_silent_podman() {
    // A silent podman is never "stopped": the state stays for the monitor
    // and the next stop, which runs the final reconcile again.
    covers!("R-RUN-10");
    let s = running_racer(63400, 100);
    s.w.run().on("podman", ["exec"]).ok("");
    s.w.run().on("podman", ["stop", "-t"]).once().no_answer();
    let e = lifecycle::stop(&s.ctx, &sid("stream-a"), Some(100)).unwrap_err();
    assert_eq!(e.code, Code::NoAnswer, "{e}");
    assert_eq!(s.record("stream-a").unwrap().started, 100);
    // podman answers again: stopped, the state gone.
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(100)).unwrap());
    assert!(s.record("stream-a").is_none());
    assert_eq!(words(&s, "exec").len(), 2);
}

#[test]
fn test_a_refused_stop_keeps_the_state() {
    // Neither a refusal nor a missing podman says the container is dead or
    // absent: the state stays, the stop fails with podman's reason.
    covers!("R-RUN-10");
    let s = running_racer(49000, 100);
    s.w.run().on("podman", ["exec"]).ok("");
    let refused = Outcome::Ran {
        status: 125,
        out: String::new(),
        err: "Error: something else went wrong\n".to_owned(),
        truncated: false,
    };
    s.w.run()
        .on("podman", ["stop", "-t"])
        .once()
        .answer(refused);
    let e = lifecycle::stop(&s.ctx, &sid("stream-a"), Some(100)).unwrap_err();
    assert_eq!(e.code, Code::Internal, "{e}");
    assert!(e.detail.contains("something else went wrong"), "{e}");
    assert_eq!(s.record("stream-a").unwrap().started, 100);
    s.w.run().on("podman", ["stop", "-t"]).once().not_found();
    let e = lifecycle::stop(&s.ctx, &sid("stream-a"), Some(100)).unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e}");
    assert!(s.record("stream-a").is_some());
    // podman stops it: the state goes.
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(100)).unwrap());
    assert!(s.record("stream-a").is_none());
}

#[test]
fn test_stop_of_a_container_podman_no_longer_knows() {
    covers!("R-RUN-10");
    // No streamer was told to stop: nothing of that start was there.
    let s = scene(63700);
    s.plant("stream-a", "a-owner", 100, Some(&container_id(7)));
    assert!(!lifecycle::stop(&s.ctx, &sid("stream-a"), Some(100)).unwrap());
    assert!(s.record("stream-a").is_none());
    assert_eq!(words(&s, "stop").len(), 1);

    // The proven streamer was told to stop and ended its container.
    let s = scene(63700);
    let me = std::process::id();
    s.init_pid.store(me, Ordering::SeqCst);
    s.procs.add_complete(me, "fake-streamer");
    s.runs();
    let started = s.start("stream-a").unwrap();
    stop_answers(&s, no_such_container());
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(started.since)).unwrap());
    assert_eq!(s.streamer_requests(0), ["hello", "hello", "stop"]);
    assert!(s.record("stream-a").is_none());
}
