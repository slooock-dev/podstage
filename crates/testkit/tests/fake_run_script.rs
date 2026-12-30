//! The script of the fake runner: calls expected in order.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use podstage_core::run::{Cmd, Outcome, Runner, Stream};
use podstage_testkit::FakeRun;
use podstage_testkit::fake_run::{ANY, failed, ran};

fn say(run: &FakeRun, program: &str, args: &[&str]) -> Outcome {
    run.run(&Cmd::new(program).args(args.iter().copied()))
}

/// The panic message of `f`.
fn panics(f: impl FnOnce()) -> String {
    let err = catch_unwind(AssertUnwindSafe(f)).unwrap_err();
    err.downcast_ref::<String>().cloned().unwrap_or_default()
}

#[test]
fn test_expected_calls_answer_in_order_and_any_matches_one_argument() {
    let run = FakeRun::new();
    run.expect(&["podman", "ps"], ran(0, "first"));
    run.expect(&["podman", "rm", ANY], failed(1, "second"));
    run.expect(&["podman", "ps"], ran(0, "third"));
    assert_eq!(say(&run, "podman", &["ps"]), ran(0, "first"));
    assert_eq!(say(&run, "podman", &["rm", "x"]), failed(1, "second"));
    assert_eq!(say(&run, "podman", &["ps"]), ran(0, "third"));
    run.finish();
}

#[test]
fn test_a_call_off_the_script_fails_at_once() {
    let run = FakeRun::new();
    run.expect(&["podman", "ps"], ran(0, ""));
    run.expect(&["podman", "rm", ANY], ran(0, ""));
    // Out of order.
    let msg = panics(|| {
        say(&run, "podman", &["rm", "x"]);
    });
    assert!(
        msg.contains(r#"call ["podman", "rm", "x"], expected ["podman", "ps"]"#),
        "{msg}"
    );
    assert_eq!(run.undeclared(), ["podman rm x"]);

    // ANY stands for one argument, not for none or two.
    let run = FakeRun::new();
    run.expect(&["podman", "rm", ANY], ran(0, ""));
    let msg = panics(|| {
        say(&run, "podman", &["rm"]);
    });
    assert!(msg.contains("expected"), "{msg}");
    let msg = panics(|| {
        say(&run, "podman", &["rm", "-f", "x"]);
    });
    assert!(msg.contains("expected"), "{msg}");

    // A call after the last step is undeclared.
    let run = FakeRun::new();
    run.expect(&["podman", "ps"], ran(0, ""));
    say(&run, "podman", &["ps"]);
    let msg = panics(|| {
        say(&run, "podman", &["ps"]);
    });
    assert!(msg.contains("undeclared call (run): podman ps"), "{msg}");
}

#[test]
fn test_finish_fails_for_a_call_that_never_came_and_clears_the_calls() {
    let run = FakeRun::new();
    run.expect(&["podman", "ps"], ran(0, ""));
    run.expect(&["podman", "rm", ANY], ran(0, ""));
    say(&run, "podman", &["ps"]);
    let msg = panics(|| run.finish());
    assert!(
        msg.contains(r#"expected calls never came: [["podman", "rm", "*"]]"#),
        "{msg}"
    );
    // The failed finish used the script up.
    run.finish();

    let run = FakeRun::new();
    run.expect(&["podman", "ps"], ran(0, ""));
    say(&run, "podman", &["ps"]);
    assert_eq!(run.calls().len(), 1);
    run.finish();
    assert!(run.calls().is_empty());
}

#[test]
fn test_the_effect_runs_before_the_answer() {
    let run = FakeRun::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    run.expect_with(&["cp", ANY, ANY], ran(0, "done"), move |cmd| {
        log.lock().unwrap().push(cmd.display());
    });
    assert_eq!(say(&run, "cp", &["a", "b"]), ran(0, "done"));
    assert_eq!(*seen.lock().unwrap(), ["cp a b"]);
    run.finish();
}

#[test]
fn test_lines_go_out_during_the_call_and_the_outcome_is_cut_at_max_output() {
    let run = Arc::new(FakeRun::new());
    let long = "é".repeat(10);
    run.expect(
        &["tool"],
        Outcome::Ran {
            status: 2,
            out: format!("one\n{long}\nthree"),
            err: "bad\n".to_owned(),
            truncated: false,
        },
    );
    let mut lines = Vec::new();
    let seen = run.clone();
    let outcome = run.run_lines(&Cmd::new("tool").max_output(9), &mut |stream, line| {
        lines.push((
            stream,
            String::from_utf8_lossy(line).into_owned(),
            seen.in_call(),
        ));
    });
    assert!(!run.in_call());
    assert_eq!(
        lines,
        [
            (Stream::Out, "one".to_owned(), true),
            (Stream::Out, long.clone(), true),
            (Stream::Out, "three".to_owned(), true),
            (Stream::Err, "bad".to_owned(), true),
        ]
    );
    // 9 bytes end inside the third "é": the cut keeps whole characters.
    assert_eq!(
        outcome,
        Outcome::Ran {
            status: 2,
            out: "one\néé".to_owned(),
            err: "bad\n".to_owned(),
            truncated: true,
        }
    );

    // A flag the test set stays.
    let run = FakeRun::new();
    let cut = Outcome::Ran {
        status: 0,
        out: "[{".to_owned(),
        err: String::new(),
        truncated: true,
    };
    run.expect(&["podman", "ps"], cut.clone());
    assert_eq!(say(&run, "podman", &["ps"]), cut);
    run.finish();
}

#[test]
fn test_declarations_answer_between_the_steps() {
    let run = FakeRun::new();
    run.on("podman", ["info"]).ok("{}");
    run.expect(&["podman", "ps"], ran(0, "listed"));
    assert_eq!(say(&run, "podman", &["info"]), ran(0, "{}"));
    assert_eq!(say(&run, "podman", &["ps"]), ran(0, "listed"));
    run.finish();
}

#[test]
fn test_a_scripted_run_started_detached_fails() {
    let run = FakeRun::new();
    run.expect(&["podman", "start", "x"], ran(0, ""));
    let msg = panics(|| {
        let _ = run.spawn_detached(&Cmd::new("podman").args(["start", "x"]));
    });
    assert!(
        msg.contains("declared as a run but started detached"),
        "{msg}"
    );
}
