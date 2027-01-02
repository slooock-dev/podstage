//! The ordered gate. One line per step; a new check adds its step line here
//! and its `mod` line in `cmd/mod.rs`. The run stops at the first failure.

use std::io::Write;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::cmd;

pub enum Action {
    /// A program and its arguments, run from the repository root.
    Cmd(&'static [&'static str]),
    /// An in-process check.
    Check(fn() -> Result<(), String>),
    /// A command of `cargo xtask`, run without options.
    Run(fn(&[String]) -> Result<(), String>),
}

pub struct Step {
    pub name: &'static str,
    pub action: Action,
}

pub const STEPS: &[Step] = &[
    // First: every cargo step below needs `vendor/src`, and a stale tree
    // would build sources the patches no longer describe.
    Step {
        name: "vendor",
        action: Action::Cmd(&["sh", "tools/fetch_vendor.sh", "--verify"]),
    },
    Step {
        name: "fmt",
        action: Action::Cmd(&["cargo", "fmt", "--check"]),
    },
    Step {
        name: "clippy",
        action: Action::Cmd(&[
            "cargo",
            "clippy",
            "--workspace",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ]),
    },
    // The product build: the core without its test feature `failpoints`
    // and the binary `podstage` with the service without `stand-ins`. The
    // workspace steps build both with the features on (each a
    // dev-dependency of its own crate's tests), so only this step compiles
    // the plain code paths; a break there would otherwise ship unseen.
    Step {
        name: "plain",
        action: Action::Cmd(&[
            "cargo",
            "check",
            "-p",
            "podstage-core",
            "-p",
            "podstage-cli",
            "--lib",
            "--bins",
        ]),
    },
    Step {
        name: "test",
        // All test programs run, also after one that failed: a run on the
        // CI takes most of an hour and has to name everything at once.
        action: Action::Cmd(&["cargo", "test", "--workspace", "--no-fail-fast"]),
    },
    // The tests the vendor patches add: the workspace leaves the vendored
    // crate out, so the step above never runs them. Among them the
    // streams' peer checks (a lost one hands a stream to any host that
    // pings it) and the count of the client's FEC statuses past the first
    // unsequenced window (a lost one reads the loss as 0), each silent in
    // use. A test of the list that does not run fails the step.
    Step {
        name: "vendor-tests-moonshine",
        action: Action::Cmd(&["sh", "tools/fetch_vendor.sh", "--test", "moonshine"]),
    },
    Step {
        name: "vendor-tests-ferriscope",
        action: Action::Cmd(&["sh", "tools/fetch_vendor.sh", "--test", "ferriscope"]),
    },
    Step {
        name: "deny",
        action: Action::Cmd(&["cargo", "deny", "check", "licenses"]),
    },
    Step {
        name: "shellcheck",
        action: Action::Check(cmd::shellcheck::run),
    },
    Step {
        name: "tokens",
        action: Action::Check(cmd::tokens::gate_check),
    },
    Step {
        name: "catalog",
        action: Action::Check(cmd::catalog::run_gate),
    },
    Step {
        name: "golden",
        action: Action::Check(cmd::golden::run),
    },
    Step {
        name: "layers",
        action: Action::Run(cmd::layers::run),
    },
    Step {
        name: "fs-guard",
        action: Action::Run(cmd::fs_guard::run),
    },
    Step {
        name: "names",
        action: Action::Check(cmd::names::run_gate),
    },
    // What ships in a binary: an embedded folder holds tracked files only.
    Step {
        name: "embedded",
        action: Action::Run(cmd::embedded::run),
    },
    Step {
        name: "features",
        action: Action::Run(cmd::features::run),
    },
    Step {
        name: "contracts",
        action: Action::Run(cmd::contracts::run),
    },
    Step {
        name: "surface",
        action: Action::Run(cmd::surface::run),
    },
    Step {
        name: "links",
        action: Action::Run(cmd::links::run),
    },
    Step {
        name: "web",
        action: Action::Run(cmd::web::run),
    },
    // Last: the one step that needs the network on every run, so an offline
    // run reports all other steps before it fails here.
    Step {
        name: "advisories",
        action: Action::Check(cmd::advisories::run_gate),
    },
];

/// Runs the steps in order and returns the first failure, naming its step.
/// Steps after a failure do not run. Each step that ran is followed by its
/// wall time, a passed gate also by the slowest steps.
pub fn run_steps(steps: &[Step], out: &mut dyn Write) -> Result<(), String> {
    let mut times = Vec::with_capacity(steps.len());
    for step in steps {
        let _ = writeln!(out, "== {}", step.name);
        let start = Instant::now();
        let result = match &step.action {
            Action::Cmd(argv) => run_cmd(argv),
            Action::Check(check) => check(),
            Action::Run(run) => run(&[]),
        };
        let time = start.elapsed();
        let _ = writeln!(out, "== {}: {}", step.name, seconds(time));
        result.map_err(|e| format!("step {} failed: {e}", step.name))?;
        times.push((step.name, time));
    }
    let _ = write!(out, "{}", summary(&times));
    let _ = writeln!(out, "gate: all {} steps passed", steps.len());
    Ok(())
}

fn seconds(time: Duration) -> String {
    format!("{:.1} s", time.as_secs_f64())
}

/// The five slowest steps, slowest first, under the sum of all step times.
/// No line starts with `== `, which marks the steps themselves.
fn summary(times: &[(&str, Duration)]) -> String {
    let total = times.iter().map(|(_, time)| *time).sum();
    let mut slowest = times.to_vec();
    slowest.sort_by_key(|(_, time)| std::cmp::Reverse(*time));
    let mut text = format!("gate: slowest steps of {} total\n", seconds(total));
    for (name, time) in slowest.into_iter().take(5) {
        text.push_str(&format!("{:>11}  {name}\n", seconds(time)));
    }
    text
}

/// `CARGO_BUILD_WARNINGS`: a warning fails the step. It holds for every local
/// crate, `vendor/src` included, which clippy's `-D warnings` leaves out; one
/// that only prints would pass unseen among the lines of a green gate.
fn run_cmd(argv: &[&str]) -> Result<(), String> {
    let (program, args) = argv.split_first().ok_or("empty command")?;
    let status = Command::new(program)
        .args(args)
        .env("CARGO_BUILD_WARNINGS", "deny")
        .status()
        .map_err(|e| format!("cannot start {program}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{} exited with {status}", argv.join(" ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static RAN: AtomicUsize = AtomicUsize::new(0);

    fn pass() -> Result<(), String> {
        RAN.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn fail() -> Result<(), String> {
        RAN.fetch_add(1, Ordering::SeqCst);
        Err("broken".into())
    }

    #[test]
    fn test_gate_verifies_vendor_first() {
        assert!(matches!(
            STEPS.first(),
            Some(Step {
                action: Action::Cmd(["sh", "tools/fetch_vendor.sh", "--verify"]),
                ..
            })
        ));
        assert!(STEPS.iter().any(|s| s.name == "names"));
    }

    #[test]
    fn test_gate_runs_the_tests_of_the_patch_series() {
        for tree in ["moonshine", "ferriscope"] {
            assert!(
                STEPS.iter().any(|s| matches!(
                    s.action,
                    Action::Cmd(["sh", "tools/fetch_vendor.sh", "--test", name]) if *name == tree
                )),
                "{tree}"
            );
        }
    }

    #[test]
    fn test_gate_steps_deny_warnings() {
        let says = &["sh", "-c", "test \"$CARGO_BUILD_WARNINGS\" = deny"];
        assert_eq!(run_cmd(says), Ok(()));
    }

    #[test]
    fn test_gate_checks_advisories_last() {
        // It needs the network: an offline run reports every other step.
        assert_eq!(STEPS.last().map(|s| s.name), Some("advisories"));
    }

    #[test]
    fn test_gate_stops_at_the_first_failing_step() {
        let steps = [
            Step {
                name: "one",
                action: Action::Check(pass),
            },
            Step {
                name: "two",
                action: Action::Check(fail),
            },
            Step {
                name: "three",
                action: Action::Check(pass),
            },
        ];
        let mut out = Vec::new();
        let err = run_steps(&steps, &mut out).unwrap_err();
        assert!(err.contains("two"), "{err}");
        assert_eq!(RAN.load(Ordering::SeqCst), 2);
        let out = String::from_utf8(out).unwrap();
        assert!(!out.contains("three"), "{out}");
    }

    #[test]
    fn test_gate_summary_lists_the_five_slowest_steps_and_the_total() {
        let ms = Duration::from_millis;
        let times = [
            ("a", ms(100)),
            ("b", ms(61_240)),
            ("c", ms(3_000)),
            ("d", ms(0)),
            ("e", ms(12_340)),
            ("f", ms(2_000)),
            ("g", ms(500)),
        ];
        assert_eq!(
            summary(&times),
            "gate: slowest steps of 79.2 s total\n\
             \x20    61.2 s  b\n\
             \x20    12.3 s  e\n\
             \x20     3.0 s  c\n\
             \x20     2.0 s  f\n\
             \x20     0.5 s  g\n"
        );
    }

    #[test]
    fn test_gate_prints_the_duration_of_a_failing_step() {
        let steps = [Step {
            name: "broken",
            action: Action::Check(|| Err("broken".into())),
        }];
        let mut out = Vec::new();
        run_steps(&steps, &mut out).unwrap_err();
        let out = String::from_utf8(out).unwrap();
        let lines: Vec<_> = out.lines().collect();
        assert_eq!(lines.len(), 2, "{out}");
        assert_eq!(lines[0], "== broken");
        assert!(lines[1].starts_with("== broken: "), "{out}");
        assert!(lines[1].ends_with(" s"), "{out}");
    }
}
