//! The fake runner and the fake process table.

use std::ffi::OsString;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::time::Duration;

use podstage_core::run::{Cmd, LINE_MAX, Outcome, Runner, Stream};
use podstage_core::sys::{ProcRead, Procs};
use podstage_proto::Code;
use podstage_testkit::{Facet, FakeProcs, FakeRun, World};

fn ran(status: i32, out: &str) -> Outcome {
    Outcome::Ran {
        status,
        out: out.into(),
        err: String::new(),
        truncated: false,
    }
}

fn say(run: &FakeRun, program: &str, args: &[&str]) -> Outcome {
    run.run(&Cmd::new(program).args(args.iter().copied()))
}

#[test]
fn test_undeclared_program_call_fails_with_its_argv() {
    let run = FakeRun::new();
    run.on("podman", ["ps"]).ok("[]");
    let err = catch_unwind(AssertUnwindSafe(|| {
        say(&run, "podman", &["rm", "-f", "podstage-session-stream-a"])
    }))
    .unwrap_err();
    let msg = err.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(
        msg.contains("undeclared call") && msg.contains("podman rm -f podstage-session-stream-a"),
        "{msg}"
    );
    // The failed call is still on record.
    assert_eq!(run.calls().len(), 1);
}

#[test]
fn test_longest_prefix_wins_and_the_first_declaration_breaks_a_tie() {
    let run = FakeRun::new();
    run.on("podman", ["container"]).ok("short");
    run.on("podman", ["container", "inspect"]).ok("long");
    run.on("podman", ["container", "inspect"]).ok("later");
    assert_eq!(
        say(&run, "podman", &["container", "inspect", "x"]),
        ran(0, "long")
    );
    assert_eq!(
        say(&run, "podman", &["container", "rm", "x"]),
        ran(0, "short")
    );
    let no_args: [&str; 0] = [];
    run.on("tool", no_args).ok("any");
    assert_eq!(say(&run, "tool", &["--x"]), ran(0, "any"));
}

#[test]
fn test_once_declarations_answer_in_sequence_and_calls_keep_their_order() {
    let run = FakeRun::new();
    run.on("podman", ["ps"]).once().ok("first");
    run.on("podman", ["ps"]).once().no_answer();
    run.on("podman", ["ps"]).ok("rest");
    assert_eq!(say(&run, "podman", &["ps"]), ran(0, "first"));
    assert_eq!(say(&run, "podman", &["ps"]), Outcome::NoAnswer);
    assert_eq!(say(&run, "podman", &["ps"]), ran(0, "rest"));
    assert_eq!(say(&run, "podman", &["ps"]), ran(0, "rest"));
    run.on("gone", ["x"]).not_found();
    assert_eq!(say(&run, "gone", &["x"]), Outcome::NotFound);
    let names: Vec<OsString> = run.calls().into_iter().map(|c| c.program).collect();
    assert_eq!(names.len(), 5);
    assert_eq!(names[4], OsString::from("gone"));
}

#[test]
fn test_scripted_output_is_bytes_cut_at_the_caller_cap() {
    let run = FakeRun::new();
    run.on("tool", ["raw"])
        .ran_bytes(3, vec![0xff, b'a', b'b', b'c'], b"err".to_vec());
    let out = run.run(&Cmd::new("tool").arg("raw").max_output(3));
    assert_eq!(
        out,
        Outcome::Ran {
            status: 3,
            out: "\u{fffd}ab".into(),
            err: "err".into(),
            truncated: true
        }
    );
}

#[test]
fn test_detached_starts_answer_with_a_pid_and_mismatches_fail() {
    let run = FakeRun::new();
    run.on("steam", ["-bigpicture"]).spawns(4321);
    assert_eq!(
        run.spawn_detached(&Cmd::new("steam").arg("-bigpicture"))
            .unwrap(),
        4321
    );
    run.on("missing", Vec::<&str>::new()).not_found();
    let err = run.spawn_detached(&Cmd::new("missing")).unwrap_err();
    assert_eq!(err.code, Code::NotFound);
    assert_eq!(
        err.extra.get("program"),
        Some(&serde_json::json!("missing"))
    );
    let wrong = catch_unwind(AssertUnwindSafe(|| say(&run, "steam", &["-bigpicture"])));
    assert!(wrong.is_err());
}

#[test]
fn test_procs_facts_are_built_and_each_can_be_gone_or_unreadable() {
    let procs = FakeProcs::new();
    procs
        .add(100)
        .name("steam")
        .state(b'S')
        .cmdline(["steam", "-bigpicture"])
        .environ([("HOME", "/h"), ("A", "b=c")])
        .start(500)
        .ppid(7)
        .group(100, 7)
        .ns(4026532000)
        .inner_pid(100);
    procs
        .add_complete(200, "other")
        .unreadable(Facet::Environ)
        .gone(Facet::PidNs)
        .inner_pid(5)
        .uid(0);

    assert_eq!(procs.pids().unwrap(), [100, 200]);
    assert_eq!(
        procs.cmdline(100),
        ProcRead::Found(vec![b"steam".to_vec(), b"-bigpicture".to_vec()])
    );
    assert_eq!(
        procs.environ(100),
        ProcRead::Found(vec![
            (b"HOME".to_vec(), b"/h".to_vec()),
            (b"A".to_vec(), b"b=c".to_vec())
        ])
    );
    let stat = match procs.stat(100) {
        ProcRead::Found(s) => s,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        (stat.name.as_slice(), stat.start_time, stat.ppid),
        (&b"steam"[..], 500, 7)
    );
    assert_eq!((stat.group, stat.session), (100, 7));
    assert_eq!(procs.ppid(100), ProcRead::Found(7));
    assert_eq!(procs.pid_ns(100), ProcRead::Found(4026532000));
    assert_eq!(procs.environ(200), ProcRead::Unknown);
    assert_eq!(procs.pid_ns(200), ProcRead::Gone);
    assert_eq!(procs.inner_pid(200), ProcRead::Found(5));
    assert_eq!(procs.cmdline(300), ProcRead::Gone);
    // The owner defaults to the program's own user.
    assert_eq!(procs.uid(100), ProcRead::Found(procs.own_uid()));
    assert_eq!(procs.uid(200), ProcRead::Found(0));
    procs.add_child(300, 100, "child");
    assert_eq!(procs.uid(300), ProcRead::Found(procs.own_uid()));
    assert_eq!(procs.ppid(300), ProcRead::Found(100));

    procs.add_complete(100, "steam").gone(Facet::Stat).start(9);
    let again = catch_unwind(AssertUnwindSafe(|| procs.start_time(100)));
    assert!(again.is_err(), "a stat with only a start time is not whole");
    procs.remove(200);
    assert_eq!(procs.pids().unwrap(), [100, 300]);
    assert_eq!(procs.cmdline(200), ProcRead::Gone);
    procs.fail_listing(true);
    assert!(procs.pids().is_err());
    // Reads of unset facts are on record for the world's drop.
    assert_eq!(procs.unset_reads().len(), 1);
}

#[test]
fn test_a_fact_nobody_set_fails_when_it_is_read_and_names_pid_and_fact() {
    let procs = FakeProcs::new();
    procs.add(77).name("steam").ppid(1).state(b'S');
    for (read, fact) in [
        (
            Box::new(|p: &FakeProcs| {
                let _ = p.cmdline(77);
            }) as Box<dyn Fn(&FakeProcs)>,
            "cmdline",
        ),
        (
            Box::new(|p: &FakeProcs| {
                let _ = p.environ(77);
            }),
            "environ",
        ),
        (
            Box::new(|p: &FakeProcs| {
                let _ = p.pid_ns(77);
            }),
            "pid namespace",
        ),
        (
            Box::new(|p: &FakeProcs| {
                let _ = p.inner_pid(77);
            }),
            "inner pid",
        ),
        (
            Box::new(|p: &FakeProcs| {
                let _ = p.stat(77);
            }),
            "start time",
        ),
    ] {
        let err = catch_unwind(AssertUnwindSafe(|| read(&procs))).unwrap_err();
        let msg = err.downcast_ref::<String>().cloned().unwrap_or_default();
        assert!(
            msg.contains("pid 77") && msg.contains(fact),
            "{fact}: {msg}"
        );
    }
    assert_eq!(procs.unset_reads().len(), 5);
    assert!(catch_unwind(AssertUnwindSafe(|| procs.assert_no_unset_reads())).is_err());
}

#[test]
fn test_an_undeclared_call_on_another_thread_still_fails_the_test() {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let world = World::new();
        let ctx = world.ctx();
        // The panic stays in the spawned thread, as a job runner would keep it.
        let swallowed = std::thread::spawn(move || ctx.run.run(&Cmd::new("podman").arg("rm")))
            .join()
            .is_err();
        assert!(swallowed);
        assert_eq!(world.run().undeclared(), ["podman rm"]);
        // The world drops here.
    }));
    let err = outcome.unwrap_err();
    let msg = err.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(msg.contains("undeclared calls: podman rm"), "{msg}");
}

#[test]
fn test_a_fact_read_before_it_was_set_on_another_thread_fails_at_the_drop() {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let world = World::new();
        world.procs().add(9);
        let ctx = world.ctx();
        let _ = std::thread::spawn(move || ctx.procs.cmdline(9)).join();
    }));
    let err = outcome.unwrap_err();
    let msg = err.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(msg.contains("pid 9: cmdline was never set"), "{msg}");
}

#[test]
fn test_a_timeout_takes_its_time_on_the_worlds_clock() {
    let world = World::new();
    world.run().on("podman", ["ps"]).no_answer();
    world
        .run()
        .on("podman", ["info"])
        .answer_with(|_| Outcome::NoAnswer);
    let ctx = world.ctx();
    let t0 = ctx.clock.now();
    assert_eq!(
        ctx.run.run(
            &Cmd::new("podman")
                .arg("ps")
                .timeout(Duration::from_secs(30))
        ),
        Outcome::NoAnswer
    );
    assert_eq!(
        ctx.run.run(
            &Cmd::new("podman")
                .arg("info")
                .timeout(Duration::from_secs(5))
        ),
        Outcome::NoAnswer
    );
    assert_eq!(
        ctx.clock.now().duration_since(t0).unwrap(),
        Duration::from_secs(35)
    );
}

#[test]
fn test_a_dynamic_answer_is_cut_at_the_cap_like_a_scripted_one() {
    let run = FakeRun::new();
    run.on("tool", ["dyn"]).answer_with(|_| ran(0, "abcdef"));
    let out = run.run(&Cmd::new("tool").arg("dyn").max_output(4));
    assert_eq!(
        out,
        Outcome::Ran {
            status: 0,
            out: "abcd".into(),
            err: String::new(),
            truncated: true
        }
    );
}

#[test]
fn test_clock_is_fixed_and_a_sleep_only_advances_it() {
    let world = World::new();
    let ctx = world.ctx();
    let (t0, m0) = (ctx.clock.now(), ctx.clock.monotonic());
    assert_eq!(ctx.clock.now(), t0);
    let started = std::time::Instant::now();
    ctx.clock.sleep(Duration::from_secs(3600));
    assert!(started.elapsed() < Duration::from_secs(5));
    world.advance(Duration::from_secs(60));
    assert_eq!(
        ctx.clock.now().duration_since(t0).unwrap(),
        Duration::from_secs(3660)
    );
    assert_eq!(ctx.clock.monotonic() - m0, Duration::from_secs(3660));
}

#[test]
fn test_world_context_shares_its_fakes() {
    let world = World::new();
    world.run().on("podman", ["ps"]).ok("[]");
    world.procs().add(5).cmdline(["x"]);
    let ctx = world.ctx();
    assert_eq!(ctx.run.run(&Cmd::new("podman").arg("ps")), ran(0, "[]"));
    assert_eq!(world.run().calls().len(), 1);
    assert!(matches!(ctx.procs.cmdline(5), ProcRead::Found(_)));
    assert!(Path::new(&ctx.paths.config_dir).starts_with(world.root()));
}

fn lines_of(run: &FakeRun, cmd: &Cmd) -> (Vec<(Stream, Vec<u8>)>, Outcome) {
    let mut got = Vec::new();
    let out = run.run_lines(cmd, &mut |s, l| got.push((s, l.to_vec())));
    (got, out)
}

#[test]
fn test_lines_of_both_streams_reach_the_callback_before_the_outcome() {
    let run = FakeRun::new();
    run.on("tool", ["go"])
        .ran_bytes(2, b"a\r\nb\n\nlast".to_vec(), b"e1\ne2\n".to_vec());
    let cmd = Cmd::new("tool").arg("go");
    let (lines, out) = lines_of(&run, &cmd);
    let want = |s, t: &str| (s, t.as_bytes().to_vec());
    assert_eq!(
        lines,
        [
            want(Stream::Out, "a\r"),
            want(Stream::Out, "b"),
            want(Stream::Out, ""),
            want(Stream::Out, "last"),
            want(Stream::Err, "e1"),
            want(Stream::Err, "e2"),
        ]
    );
    assert_eq!(out, run.run(&cmd));
    // One call each, whichever method asked.
    assert_eq!(run.calls().len(), 2);
}

#[test]
fn test_a_long_line_goes_out_cut_once_and_lines_pass_the_output_cap() {
    let run = FakeRun::new();
    let mut long = vec![b'x'; LINE_MAX + 10];
    long.extend_from_slice(b"\nshort\n");
    run.on("tool", ["long"]).ran_bytes(0, long, Vec::new());
    let (lines, out) = lines_of(&run, &Cmd::new("tool").arg("long").max_output(4));
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].1.len(), LINE_MAX);
    assert_eq!(lines[1].1, b"short");
    assert!(matches!(out, Outcome::Ran { truncated: true, ref out, .. } if out == "xxxx"));
}

#[test]
fn test_no_answer_hands_out_no_line_and_takes_its_time() {
    let world = World::new();
    world.run().on("tool", ["hang"]).no_answer();
    let ctx = world.ctx();
    let t0 = ctx.clock.now();
    let mut seen = 0;
    let out = ctx.run.run_lines(
        &Cmd::new("tool").arg("hang").timeout(Duration::from_secs(7)),
        &mut |_, _| seen += 1,
    );
    assert_eq!((out, seen), (Outcome::NoAnswer, 0));
    assert_eq!(
        ctx.clock.now().duration_since(t0).unwrap(),
        Duration::from_secs(7)
    );
}

#[test]
fn test_an_undeclared_run_lines_call_fails_with_its_argv() {
    let run = FakeRun::new();
    let err = catch_unwind(AssertUnwindSafe(|| {
        lines_of(&run, &Cmd::new("podman").args(["logs", "x"]))
    }))
    .unwrap_err();
    let msg = err.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(
        msg.contains("undeclared call") && msg.contains("podman logs x"),
        "{msg}"
    );
    assert_eq!(run.undeclared(), ["podman logs x"]);
}

#[test]
fn test_a_call_of_the_other_kind_is_recorded_for_the_drop_check() {
    let run = FakeRun::new();
    run.on("steam", ["-b"]).spawns(5);
    run.on("tool", ["r"]).ok("");
    assert!(catch_unwind(AssertUnwindSafe(|| say(&run, "steam", &["-b"]))).is_err());
    assert!(
        catch_unwind(AssertUnwindSafe(
            || run.spawn_detached(&Cmd::new("tool").arg("r"))
        ))
        .is_err()
    );
    let recorded = run.undeclared();
    assert_eq!(recorded.len(), 2, "{recorded:?}");
    assert!(recorded[0].starts_with("steam -b (declared as a detached start"));
    assert!(recorded[1].starts_with("tool r (declared as a run"));
}

#[test]
fn test_a_child_starts_after_its_parent() {
    let procs = FakeProcs::new();
    procs.add_complete(10, "parent").start(50_000);
    procs.add_child(11, 10, "child");
    let start = |pid| match procs.start_time(pid) {
        ProcRead::Found(t) => t,
        other => panic!("{other:?}"),
    };
    assert!(start(11) > start(10));
    assert_eq!(procs.ppid(11), ProcRead::Found(10));
}

#[test]
fn test_a_process_added_by_its_argv_is_named_like_its_program_and_homed() {
    let procs = FakeProcs::of(|p| {
        p.add_argv(10, &[b"/opt/steam/steam", b"-silent"]);
        p.add_argv(11, &[]).home("/srv/desktop-user");
    });
    assert_eq!(procs.pids().unwrap(), [10, 11]);
    assert_eq!(
        procs.cmdline(10),
        ProcRead::Found(vec![b"/opt/steam/steam".to_vec(), b"-silent".to_vec()])
    );
    let name = |pid| match procs.stat(pid) {
        ProcRead::Found(s) => s.name,
        other => panic!("{other:?}"),
    };
    assert_eq!(name(10), b"steam");
    assert_eq!(name(11), b"");
    assert_eq!(procs.environ(10), ProcRead::Found(Vec::new()));
    assert_eq!(
        procs.environ(11),
        ProcRead::Found(vec![(b"HOME".to_vec(), b"/srv/desktop-user".to_vec())])
    );
}
