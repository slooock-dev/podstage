//! The reap of a state whose container is gone, podman's silence that
//! never reads as gone, a state write killed half way, and a lock probe
//! beside a start.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use podstage_core::fsx::failpoint;
use podstage_core::locks;
use podstage_core::podman::calls::Inspect;
use podstage_core::session::state::{self, Record};
use podstage_core::session::{Listing, lifecycle};
use podstage_proto::Code;
use podstage_testkit::covers;

use crate::scene::*;

fn look_at(s: &Scene, container: &str) -> Vec<podstage_core::run::Cmd> {
    s.w.run()
        .calls()
        .into_iter()
        .filter(|c| {
            let a = args_of(c);
            a.first().map(String::as_str) == Some("container")
                && a.last().map(String::as_str) == Some(container)
        })
        .collect()
}

#[test]
fn test_reap_only_after_35_s_and_never_under_the_own_lock() {
    covers!("R-RUN-06", "T-RUN-05", "T-RUN-06", "T-SES-01");
    let s = scene(59800);
    let b = sid("stream-b");
    let name = s.ctx.paths.container_name(&b);
    // A state from a start long ago, written 34 s ago, its container
    // gone: not listed, not reaped. The write counts, not the stamp.
    s.plant("stream-b", "b-owner", 1, None);
    s.age("stream-b", Duration::from_secs(34));
    let (listed, _) = lifecycle::listing(&s.ctx);
    assert!(listed.is_empty());
    assert!(s.record("stream-b").is_some());
    assert!(look_at(&s, &name).is_empty());
    // At 35 s it is.
    s.age("stream-b", lifecycle::REAP_AFTER);
    lifecycle::listing(&s.ctx);
    assert!(s.record("stream-b").is_none());
    let looks = look_at(&s, &name);
    assert_eq!(looks.len(), 1);
    assert_eq!(looks[0].timeout, lifecycle::REAP_INSPECT);
    assert_eq!(lifecycle::REAP_INSPECT, Duration::from_secs(3));

    // Never under this thread's own lock.
    s.plant("stream-b", "b-owner", 1, None);
    s.age("stream-b", Duration::from_secs(60));
    let guard = locks::sandbox(&s.ctx, &b, Duration::ZERO).unwrap();
    assert!(!lifecycle::reap(&s.ctx, &b, None, Duration::ZERO).unwrap());
    let (listed, _) = lifecycle::listing(&s.ctx);
    assert!(listed.is_empty());
    assert!(s.record("stream-b").is_some());
    drop(guard);

    // Another holder of the lock: a start under way, listed as reserved.
    let ctx = s.ctx.clone();
    let (taken_tx, taken_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let holder = thread::spawn(move || {
        let guard = locks::sandbox(&ctx, &sid("stream-b"), Duration::ZERO).unwrap();
        taken_tx.send(()).unwrap();
        let _ = done_rx.recv_timeout(Duration::from_secs(20));
        drop(guard);
    });
    taken_rx.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(!lifecycle::reap(&s.ctx, &b, None, Duration::ZERO).unwrap());
    let (listed, _) = lifecycle::listing(&s.ctx);
    assert_eq!(listed.len(), 1);
    assert!(listed[0].reserved);
    assert!(listed[0].counts());
    done_tx.send(()).unwrap();
    holder.join().unwrap();

    // Only the owner named.
    assert!(!lifecycle::reap(&s.ctx, &b, Some("other"), Duration::ZERO).unwrap());
    assert!(s.record("stream-b").is_some());
    assert!(lifecycle::reap(&s.ctx, &b, Some("b-owner"), Duration::ZERO).unwrap());
    assert!(s.record("stream-b").is_none());

    // An exited container is dead: status clears it and never lists it.
    s.pod
        .container(&name)
        .id(&container_id(5))
        .state("exited")
        .image(IMAGE)
        .session("stream-b")
        .add();
    s.plant("stream-b", "b-owner", 1, Some(&container_id(5)));
    s.age("stream-b", Duration::from_secs(40));
    assert!(lifecycle::status_all(&s.ctx).unwrap().is_empty());
    assert!(s.record("stream-b").is_none());
    // The start of a sandbox whose last container exited clears its state
    // at once, whatever its age, and starts.
    let a = s.ctx.paths.container_name(&sid("stream-a"));
    s.pod
        .container(&a)
        .id(&container_id(6))
        .state("exited")
        .image(IMAGE)
        .session("stream-a")
        .add();
    s.plant("stream-a", "earlier", 1, Some(&container_id(6)));
    s.age("stream-a", Duration::from_secs(1));
    s.runs();
    let started = s.start("stream-a").unwrap();
    assert_ne!(s.record("stream-a").unwrap().owner, "earlier");
    assert_eq!(started.container, container_id(1));
}

#[test]
fn test_no_answer_never_clears_state() {
    covers!("R-RUN-05", "T-RUN-06", "R-RUN-09");
    let s = scene(60400);
    let a = sid("stream-a");
    // podman run gives no answer: the container may run, the state stays.
    s.w.run().on("podman", ["run"]).no_answer();
    let e = s.start("stream-a").unwrap_err();
    assert_eq!(e.code, Code::NoAnswer);
    assert!(s.record("stream-a").unwrap().container.is_none());
    // A reap while podman is silent about the container keeps it.
    let name = s.ctx.paths.container_name(&a);
    s.w.run()
        .on(
            "podman",
            [
                "container",
                "inspect",
                "--format",
                "{{.State.Status}}",
                &name,
            ],
        )
        .no_answer();
    s.age("stream-a", Duration::from_secs(60));
    assert!(!lifecycle::reap(&s.ctx, &a, None, Duration::ZERO).unwrap());
    assert!(s.record("stream-a").is_some());
    let looks = look_at(&s, &name);
    assert_eq!(looks.last().unwrap().timeout, Duration::from_secs(3));
    // A listing while podman is silent lists every state as no answer.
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
    let (listed, listing) = lifecycle::listing(&s.ctx);
    assert!(matches!(listing, Listing::NoAnswer(_)));
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].running, Inspect::NoAnswer);
    assert!(listed[0].counts());
    assert!(s.record("stream-a").is_some());
}

#[test]
fn test_a_killed_state_write_keeps_the_old_content() {
    covers!("T-GAM-19");
    let s = scene(61000);
    s.plant("stream-a", "first", 100, None);
    let mut next: Record = s.record("stream-a").unwrap();
    next.owner = "second".to_owned();
    next.started = 200;
    let mut kept_old = false;
    for n in 1.. {
        failpoint::arm(n);
        let got = state::save(&s.ctx, &sid("stream-a"), &next);
        let fired = !failpoint::pending();
        failpoint::disarm();
        if !fired {
            got.unwrap();
            break;
        }
        assert!(got.is_err(), "step {n}");
        // Old or new, never torn or missing.
        let now = s.record("stream-a").unwrap();
        assert!(
            ["first", "second"].contains(&now.owner.as_str()),
            "step {n}"
        );
        kept_old |= now.owner == "first";
    }
    assert!(kept_old);
    assert_eq!(s.record("stream-a").unwrap().owner, "second");
}

#[test]
fn test_a_lock_probe_never_refuses_a_start_or_stop() {
    covers!("T-RUN-01");
    let s = scene(61600);
    s.runs();
    let probe = |ctx: podstage_core::run::Ctx| {
        let (taken_tx, taken_rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            let guard = locks::sandbox(&ctx, &sid("stream-a"), Duration::ZERO).unwrap();
            taken_tx.send(()).unwrap();
            thread::sleep(Duration::from_millis(300));
            drop(guard);
        });
        taken_rx.recv_timeout(Duration::from_secs(20)).unwrap();
        handle
    };
    let held = probe(s.ctx.clone());
    let started = s.start("stream-a").unwrap();
    held.join().unwrap();
    let held = probe(s.ctx.clone());
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(started.since)).unwrap());
    held.join().unwrap();
}
