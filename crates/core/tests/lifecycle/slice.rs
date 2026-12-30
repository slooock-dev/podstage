//! The CPU weight of the forwarder's slice, set before the run.

use std::time::Duration;

use log::Level;
use podstage_testkit::{covers, logs};

use super::scene::*;

const WEIGH: [&str; 5] = [
    "--user",
    "set-property",
    "--runtime",
    "podstageforwarder.slice",
    "CPUWeight=10000",
];

#[test]
fn test_a_session_start_weighs_the_forwarder_slice_before_the_run() {
    covers!("R-RUN-18");
    for under_unit in [false, true] {
        let mut s = scene(53800);
        s.ctx.paths.under_unit = under_unit;
        if under_unit {
            s.runs_on("systemd-run", &["--user"], "running", |_| {});
        } else {
            s.runs();
        }
        s.start("stream-a").unwrap();
        let calls = s.w.run().calls();
        let weigh = calls
            .iter()
            .position(|c| c.program == "systemctl" && args_of(c) == WEIGH);
        let run = calls
            .iter()
            .position(|c| c.program == "systemd-run" || c.args.first().is_some_and(|a| a == "run"));
        assert!(weigh.is_some() && weigh < run, "{under_unit}: {calls:#?}");
        // The start holds the sandbox lock: a wedged user bus must not.
        assert_eq!(calls[weigh.unwrap()].timeout, Duration::from_secs(5));
    }
}

#[test]
fn test_a_weight_that_is_not_set_is_warned_of_and_the_start_goes_on() {
    covers!("R-RUN-18");
    for (case, said) in [
        ("refused", "No medium found"),
        ("missing", "systemctl is not installed"),
        ("silent", "systemctl gave no answer"),
    ] {
        let s = scene(53800);
        let declared =
            s.w.run()
                .on("systemctl", ["--user", "set-property", "--runtime"]);
        match case {
            "refused" => declared.ran(1, "", "Failed to connect to bus: No medium found\n"),
            "missing" => declared.not_found(),
            _ => declared.no_answer(),
        }
        s.runs();
        logs::take_thread();
        s.start("stream-a").unwrap();
        let lines = logs::take_thread();
        assert!(
            lines.iter().any(|(level, text)| *level == Level::Warn
                && text.contains("podstageforwarder.slice")
                && text.contains(said)),
            "{case}: {lines:?}"
        );
    }
}

/// Without a cgroup of its own the container runs in conmon's: a scope in
/// the forwarders' slice would give a game their weight.
#[test]
fn test_under_cgroupfs_the_scope_stays_out_of_the_forwarder_slice() {
    covers!("R-RUN-18");
    let mut s = scene(53800);
    *s.manager.lock().unwrap() = "cgroupfs";
    s.ctx.paths.under_unit = true;
    s.runs_on("systemd-run", &["--user"], "running", |_| {});
    s.start("stream-a").unwrap();
    let calls = s.w.run().calls();
    let scope = args_of(calls.iter().find(|c| c.program == "systemd-run").unwrap());
    assert_eq!(
        scope[..6],
        ["--user", "--scope", "--quiet", "--collect", "--", "podman"]
    );
    assert!(
        !scope.iter().any(|a| a.starts_with("--cgroup")),
        "{scope:?}"
    );
    assert!(calls.iter().all(|c| c.program != "systemctl"), "{calls:#?}");
}
