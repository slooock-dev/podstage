//! What goes wrong with the LAN: the session runs without it and says so.

use podstage_testkit::Facet;
use podstage_testkit::fake_run::failed;

use super::*;

/// What fails before the run: the arguments are those of a session without
/// a LAN, so nothing in it points to an address that is not there.
#[test]
fn test_a_lan_that_cannot_come_leaves_the_run_as_without_one() {
    covers!("F-SES-10");
    let taken = r#"[{"dst":"10.0.0.0/8"},{"dst":"172.16.0.0/12"},{"dst":"192.168.0.0/16"}]"#;
    type Change = Box<dyn Fn(&mut Answers)>;
    let cases: [(&str, Change); 8] = [
        (
            "nsenter is not installed",
            Box::new(|a| a.nsenter = Outcome::NotFound),
        ),
        ("nsenter", Box::new(|a| a.nsenter = Outcome::NoAnswer)),
        (
            "ip is not installed",
            Box::new(|a| a.routes = Outcome::NotFound),
        ),
        ("ip -4 -j route", Box::new(|a| a.routes = Outcome::NoAnswer)),
        (
            "does not decode",
            Box::new(|a| a.routes = ran(0, "default via")),
        ),
        (
            "every address range",
            Box::new(move |a| a.routes = ran(0, taken)),
        ),
        (
            "podman run of podstage-lan failed (exit 125): no space left",
            Box::new(|a| a.switch = Some(failed(125, "Error: x\nno space left\n"))),
        ),
        (
            "podman run of podstage-lan gave no answer within 20 s",
            Box::new(|a| a.switch = Some(Outcome::NoAnswer)),
        ),
    ];
    for (why, change) in cases {
        let s = on_lan(56160, ROUTES);
        s.set(|a| change(a));
        logs::take_thread();
        let lines = Lines::default();
        s.start_req(&req("stream-a"), &lines).unwrap();
        assert!(lan_words(&s.last_run()).is_empty(), "{why}");
        assert!(!steps(&s).iter().any(|c| c == "unshare" || c == "exec"));
        runs_alone(&s, &lines, why);
    }
}

/// A silent podman does not say that no switch runs: replacing one that
/// does would take the LAN from the sessions on it.
#[test]
fn test_a_switch_podman_does_not_answer_for_is_not_replaced() {
    covers!("F-SES-10");
    let s = on_lan(56180, ROUTES);
    let format = r#"{{.State.Status}} {{.State.Pid}} {{index .Config.Labels "io.podstage.lan"}}"#;
    s.w.run()
        .on(
            "podman",
            ["container", "inspect", "--format", format, SWITCH],
        )
        .no_answer();
    logs::take_thread();
    let lines = Lines::default();
    s.start_req(&req("stream-a"), &lines).unwrap();
    assert!(!steps(&s).iter().any(|c| c == "run -d"));
    runs_alone(&s, &lines, "podman does not say whether podstage-lan runs");
}

/// A container of the user that has the switch's name: never replaced, and
/// no bridge is made in its network.
#[test]
fn test_a_container_of_the_user_under_the_switchs_name_is_left_alone() {
    covers!("F-SES-10");
    for state in ["running", "exited"] {
        let s = on_lan(56460, ROUTES);
        s.pod
            .container(SWITCH)
            .id(&container_id(901))
            .state(state)
            .image(IMAGE)
            .pid(fake_pid(7))
            .add();
        logs::take_thread();
        let lines = Lines::default();
        s.start_req(&req("stream-a"), &lines).unwrap();
        assert!(!steps(&s).iter().any(|c| c == "run -d" || c == "unshare"));
        assert!(lan_words(&s.last_run()).is_empty(), "{state}");
        assert_eq!(s.pod.state_of(SWITCH).as_deref(), Some(state));
        runs_alone(&s, &lines, "podstage-lan is not podstage's");
    }
}

/// What fails after the run named the address: the session runs on, and
/// its own name is taken back to the address it has without a LAN.
#[test]
fn test_a_nic_that_does_not_come_takes_the_name_back() {
    covers!("F-SES-10");
    for (nic, why) in [
        (
            failed(2, "RTNETLINK answers: Operation not permitted\n"),
            "podman unshare for lan0 failed (exit 2): RTNETLINK answers: Operation not permitted",
        ),
        (
            Outcome::NoAnswer,
            "podman unshare for lan0 gave no answer within 10 s",
        ),
    ] {
        let s = on_lan(56200, ROUTES);
        s.set(|a| a.nic = nic.clone());
        logs::take_thread();
        let lines = Lines::default();
        s.start_req(&req("stream-a"), &lines).unwrap();
        runs_alone(&s, &lines, why);
        assert_eq!(unshared(&s).len(), 1, "{why}");
        let calls = s.podman_calls();
        let back = calls.iter().find(|c| c[0] == "exec").unwrap();
        assert_eq!(back[..4], ["exec", "-u", "0", "--"]);
        assert_eq!(back[4], container_id(1));
        assert_eq!(
            back[9..],
            ["10.77.0.2", "podstage-session-stream-a", "ps-stream-a"]
        );
    }
    // Also a name that stays on the dead address costs no session.
    let s = on_lan(56200, ROUTES);
    s.set(|a| {
        a.nic = failed(2, "refused\n");
        a.hosts = failed(1, "read-only\n");
    });
    s.start("stream-a").unwrap();
    assert_eq!(s.record("stream-a").unwrap().lan, Some(false));
}

/// A pid podman named may be another process by now: nothing enters the
/// network of one that is not known to be a container's.
#[test]
fn test_a_pid_that_is_no_containers_is_never_entered() {
    covers!("F-SES-10");
    type Change = fn(&Lan);
    let change: [(&str, Change); 4] = [
        ("the host's own namespace", |s| {
            s.procs.add_complete(fake_pid(8), "init").ns(HOST_NS);
        }),
        ("a switch gone", |s| {
            s.procs.add_complete(fake_pid(7), "init").gone(Facet::PidNs);
        }),
        ("a session gone", |s| {
            s.procs.add_complete(fake_pid(8), "init").gone(Facet::PidNs);
        }),
        ("no pid", |s| s.init_pid.store(0, Ordering::SeqCst)),
    ];
    for (case, change) in change {
        let s = on_lan(56220, ROUTES);
        change(&s);
        s.start("stream-a").unwrap();
        assert!(unshared(&s).is_empty(), "{case}");
        assert_eq!(s.record("stream-a").unwrap().lan, Some(false), "{case}");
        assert!(steps(&s).iter().any(|c| c == "exec"), "{case}");
    }
}

/// An idle switch ends by itself, also between the look of a start and its
/// NIC: it is started again, at the same range.
#[test]
fn test_a_switch_that_ends_during_the_start_is_started_again() {
    covers!("F-SES-10");
    // While the session's container starts.
    let s = on_lan(56240, ROUTES);
    let pod = s.pod.clone();
    s.runs_on("podman", &["run", "--rm"], "running", move |_| {
        pod.remove_container(SWITCH);
    });
    s.start("stream-a").unwrap();
    assert_eq!(steps(&s).iter().filter(|c| *c == "run -d").count(), 2);
    assert_eq!(s.record("stream-a").unwrap().lan, Some(true));
    // Under the NIC itself.
    let s = on_lan(56240, ROUTES);
    s.set(|a| a.nic = failed(1, "a container ended\n"));
    let (pod, now) = (s.pod.clone(), s.now.clone());
    s.w.run()
        .on("podman", ["unshare", "sh"])
        .once()
        .answer_with(move |_| {
            pod.remove_container(SWITCH);
            let mut now = now.lock().unwrap();
            std::mem::replace(&mut now.nic, ran(0, ""))
        });
    s.start("stream-a").unwrap();
    assert_eq!(unshared(&s).len(), 2);
    assert_eq!(s.record("stream-a").unwrap().lan, Some(true));
}

/// The run named an address of the range before: another start moved the LAN
/// after this one's switch had ended.
#[test]
fn test_a_range_that_moved_during_the_start_is_not_joined() {
    covers!("F-SES-10");
    let s = on_lan(56260, ROUTES);
    let file = s.ctx.paths.lan_file();
    s.runs_on("podman", &["run", "--rm"], "running", move |_| {
        put(&file, br#"{"range":"172.29.77.0","numbers":{}}"#);
    });
    s.start("stream-a").unwrap();
    assert!(unshared(&s).is_empty());
    assert_eq!(s.record("stream-a").unwrap().lan, Some(false));
}
