//! The LAN between the sessions: who joins, what the run names, the switch
//! and its NICs, the addresses against the host's routes. [`failures`] has
//! every failure as a session that runs without it.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use podstage_core::ops::play;
use podstage_core::podman::calls;
use podstage_core::run::{Caller, Cmd, Outcome};
use podstage_core::session::lifecycle;
use podstage_testkit::fake_run::ran;
use podstage_testkit::{PodmanFake, covers, fake_pid, logs};

use super::scene::*;

#[path = "lan/failures.rs"]
mod failures;

const SWITCH: &str = "podstage-lan";
/// The pid namespace of this test, as a host process has it.
const HOST_NS: u64 = 1;
const SWITCH_NS: u64 = 70;
const SESSION_NS: u64 = 80;
/// What a host in a home network says, a VPN's halves of the default route
/// among it.
const ROUTES: &str = r#"[{"dst":"default","gateway":"192.168.1.1","dev":"eth0"},
    {"dst":"0.0.0.0/1","dev":"vpn0","table":"51820"},{"dst":"128.0.0.0/1","dev":"vpn0"},
    {"dst":"192.168.1.0/24","dev":"eth0"},
    {"type":"local","dst":"192.168.1.50","dev":"eth0","table":"local"}]"#;

/// `podman run` of the switch, plain.
const RUN_SWITCH: [&str; 2] = ["run", "-d"];

/// What the programs of the LAN answer now; each test changes one.
#[derive(Clone)]
struct Answers {
    nsenter: Outcome,
    routes: Outcome,
    /// None: the switch comes up.
    switch: Option<Outcome>,
    nic: Outcome,
    hosts: Outcome,
}

struct Lan {
    s: Scene,
    now: Arc<Mutex<Answers>>,
}

impl std::ops::Deref for Lan {
    type Target = Scene;

    fn deref(&self) -> &Scene {
        &self.s
    }
}

impl Lan {
    fn set(&self, change: impl FnOnce(&mut Answers)) {
        change(&mut self.now.lock().unwrap());
    }
}

/// Two sandboxes with the setting at its default, a host with `routes`, and
/// a switch and NICs that come up.
fn on_lan(base: u16, routes: &str) -> Lan {
    let s = scene(base);
    s.config_with("", "", "\n# session_lan at its default\n");
    let table = [
        (std::process::id(), HOST_NS),
        (fake_pid(7), SWITCH_NS),
        (fake_pid(8), SESSION_NS),
    ];
    for (pid, ns) in table {
        s.procs.add_complete(pid, "init").ns(ns);
    }
    s.init_pid.store(fake_pid(8), Ordering::SeqCst);
    let now = Arc::new(Mutex::new(Answers {
        nsenter: ran(0, "nsenter from util-linux 2.40\n"),
        routes: ran(0, routes),
        switch: None,
        nic: ran(0, ""),
        hosts: ran(0, ""),
    }));
    let answer = |program: &str, words: &[&str], pick: fn(&Answers) -> Outcome| {
        let now = now.clone();
        let on = s.w.run().on(program, words.iter().copied());
        on.answer_with(move |_| pick(&now.lock().unwrap()));
    };
    // By the program alone: a test's own answer to `--version` wins.
    answer("nsenter", &[], |a| a.nsenter.clone());
    let table = ["-4", "-j", "route", "show", "table", "all"];
    answer("ip", &table, |a| a.routes.clone());
    answer("podman", &["unshare"], |a| a.nic.clone());
    answer("podman", &["exec", "-u", "0"], |a| a.hosts.clone());
    let (pod, switch) = (s.pod.clone(), now.clone());
    s.w.run().on("podman", RUN_SWITCH).answer_with(move |_| {
        if let Some(refused) = switch.lock().unwrap().switch.clone() {
            return refused;
        }
        add_switch(&pod);
        ran(0, "switch\n")
    });
    s.runs();
    Lan { s, now }
}

fn add_switch(pod: &PodmanFake) {
    pod.remove_container(SWITCH);
    pod.container(SWITCH)
        .id(&container_id(900))
        .state("running")
        .image(IMAGE)
        .switch()
        .pid(fake_pid(7))
        .add();
}

/// The calls of the LAN and of the run, each as its first words.
fn steps(s: &Scene) -> Vec<String> {
    let of = |c: &Cmd| {
        let args = args_of(c);
        let words = |n: usize| args[..n.min(args.len())].join(" ");
        match (
            c.program.to_str().unwrap(),
            args.first().map(String::as_str),
        ) {
            ("nsenter" | "ip", _) => Some(c.program.to_str().unwrap().to_owned()),
            ("podman", Some("run")) => Some(words(2)),
            ("podman", Some("unshare" | "exec")) => Some(words(1)),
            ("podman", Some("container")) => match args.last().unwrap() {
                name if name == SWITCH => Some("switch?".to_owned()),
                _ => Some(format!("{} session", args[3])),
            },
            _ => None,
        }
    };
    s.w.run().calls().iter().filter_map(of).collect()
}

/// The words of a run that put the session on the LAN.
fn lan_words(run: &[String]) -> Vec<String> {
    let at = |f: &str| flag(run, f).map(|v| format!("{f} {v}"));
    let env = env_of(run).into_iter().find(|(k, _)| k == "PS_LAN");
    [at("--hostname"), at("--add-host")]
        .into_iter()
        .flatten()
        .chain(env.map(|(k, v)| format!("{k}={v}")))
        .collect()
}

fn unshared(s: &Scene) -> Vec<Vec<String>> {
    let calls = s.podman_calls();
    let of = calls.into_iter().filter(|c| c[0] == "unshare");
    of.map(|c| c[4..].to_vec()).collect()
}

/// The session runs, its run named no LAN or its name was taken back; the
/// state, one warning and one line of the start say so, with `why`.
fn runs_alone(s: &Scene, lines: &Lines, why: &str) {
    assert_eq!(s.record("stream-a").unwrap().lan, Some(false), "{why}");
    let said: Vec<String> = logs::take_thread()
        .into_iter()
        .filter(|(level, text)| *level == log::Level::Warn && text.contains("LAN"))
        .map(|(_, text)| text)
        .collect();
    assert!(said.len() == 1 && said[0].contains(why), "{why}: {said:?}");
    let told: Vec<String> = lines
        .all()
        .into_iter()
        .filter(|l| l.contains("LAN"))
        .collect();
    assert!(told.len() == 1 && told[0].contains(why), "{why}: {told:?}");
}

#[test]
fn test_without_a_second_sandbox_or_the_setting_the_start_is_as_without_a_lan() {
    covers!("F-SES-10", "F-RUN-01");
    let one = |setting: &str| {
        let s = scene(56000);
        s.w.config(&format!(
            "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 56000\nsteam = false\n{setting}"
        ));
        s.runs();
        s.start("stream-a").unwrap();
        assert_eq!(s.record("stream-a").unwrap().lan, None);
        let calls: Vec<String> = s.w.run().calls().iter().map(|c| c.display()).collect();
        let root = s.root().display().to_string();
        calls
            .into_iter()
            .map(|c| c.replace(&root, "ROOT"))
            .collect::<Vec<_>>()
    };
    // One sandbox: the setting changes no call of the start.
    let off = one("\n[host]\nsession_lan = false\n");
    assert_eq!(one(""), off);
    assert!(!off.iter().any(|c| c.contains("--hostname")), "{off:?}");
    // Two, and the setting off.
    let s = scene(56000);
    s.runs();
    s.start("stream-a").unwrap();
    assert!(lan_words(&s.last_run()).is_empty());
    assert!(!steps(&s).iter().any(|c| c == "nsenter" || c == "unshare"));
    assert_eq!(s.record("stream-a").unwrap().lan, None);
}

#[test]
fn test_two_sessions_join_one_switch_at_addresses_of_their_own() {
    covers!("F-SES-10", "F-RUN-01");
    let s = on_lan(56020, ROUTES);
    let lines = Lines::default();
    logs::take_thread();
    s.start_req(&req("stream-a"), &lines).unwrap();
    // The switch stands before the run names its address; the NIC comes
    // after the run and before the start looks at the container.
    assert_eq!(
        steps(&s)[..8],
        [
            "nsenter".to_owned(),
            "switch?".to_owned(),
            "ip".to_owned(),
            "run -d".to_owned(),
            "run --rm".to_owned(),
            "switch?".to_owned(),
            "{{.State.Pid}} session".to_owned(),
            "unshare".to_owned(),
        ]
    );
    assert_eq!(
        lan_words(&s.last_run()),
        [
            "--hostname ps-stream-a",
            "--add-host ps-stream-a:10.77.0.2",
            "PS_LAN=10.77.0.2/24",
        ]
    );
    let nic = |port: &str, address: &str| {
        [
            fake_pid(7).to_string(),
            fake_pid(8).to_string(),
            port.to_owned(),
            address.to_owned(),
            SWITCH_NS.to_string(),
            SESSION_NS.to_string(),
        ]
        .to_vec()
    };
    // args: `unshare sh -c <script> lan` before them.
    assert_eq!(unshared(&s)[0][1..], nic("p2", "10.77.0.2/24"));
    assert_eq!(s.record("stream-a").unwrap().lan, Some(true));
    assert!(!lines.all().iter().any(|l| l.contains("LAN")));

    s.start("stream-b").unwrap();
    assert_eq!(steps(&s).iter().filter(|c| *c == "run -d").count(), 1);
    assert_eq!(lan_words(&s.last_run())[2], "PS_LAN=10.77.0.3/24");
    assert_eq!(unshared(&s)[1][1..], nic("p3", "10.77.0.3/24"));
}

/// The container of a joined session gets nothing beyond its name and its
/// address: no capability, device or privilege.
#[test]
fn test_a_joined_session_gets_no_flag_beyond_its_name_and_address() {
    covers!("F-SES-10", "F-RUN-01");
    let alone = scene(56040);
    alone.runs();
    alone.start("stream-a").unwrap();
    let joined = on_lan(56040, ROUTES);
    joined.start("stream-a").unwrap();
    let words = |s: &Scene| -> Vec<String> {
        let root = s.root().display().to_string();
        let run = s.last_run().into_iter();
        run.map(|a| a.replace(&root, "ROOT")).collect()
    };
    let (without, with) = (words(&alone), words(&joined));
    let more: Vec<&String> = with.iter().filter(|a| !without.contains(a)).collect();
    assert_eq!(
        more,
        [
            "--hostname",
            "ps-stream-a",
            "--add-host",
            "ps-stream-a:10.77.0.2",
            "PS_LAN=10.77.0.2/24"
        ]
    );
}

#[test]
fn test_the_switch_has_no_network_and_no_privilege_and_is_in_no_listing() {
    covers!("F-SES-10", "F-SES-02");
    let s = on_lan(56060, ROUTES);
    s.start("stream-a").unwrap();
    let calls = s.podman_calls();
    let run = calls.iter().find(|c| c[..2] == RUN_SWITCH).unwrap();
    let image = run.iter().position(|a| *a == s.ctx.paths.session_image());
    let flags = &run[..image.unwrap()];
    for want in [
        "--rm",
        "--network=none",
        "--read-only",
        "--cap-drop=all",
        "--security-opt=no-new-privileges",
    ] {
        assert!(flags.iter().any(|f| f == want), "{want}: {flags:?}");
    }
    assert!(
        !flags.iter().any(|f| f.contains("io.podstage.session")
            || f.starts_with("-v")
            || f.starts_with("--device")
            || f.starts_with("--cap-add")),
        "{flags:?}"
    );
    // One session runs, the switch beside it is none.
    let running = calls::running(&s.ctx).unwrap();
    assert_eq!(running.sessions.len(), 1, "{running:?}");
    assert!(running.dead.is_empty() && !running.foreign);
    let state = play::state(&s.ctx, Caller::Local, Vec::new()).unwrap();
    assert_eq!(state.sessions.len(), 1, "{:?}", state.sessions);
    assert_eq!(state.limits.running, 1);
    assert_eq!(state.sessions[0].lan, Some(true));
    lifecycle::stop_all(&s.ctx).unwrap();
    // The switch ends by itself: no stop asks for it.
    assert_eq!(s.pod.state_of(SWITCH).as_deref(), Some("running"));
    let named = |c: &[String]| c[0] != "container" && c.iter().any(|a| a == SWITCH);
    let calls = s.podman_calls();
    let of_it: Vec<&Vec<String>> = calls.iter().filter(|c| named(c)).collect();
    assert_eq!(of_it.len(), 1, "only its run names it: {of_it:#?}");
}

#[test]
fn test_under_a_unit_the_switch_runs_in_a_scope_of_its_own() {
    covers!("F-SES-10", "R-RUN-18");
    let mut s = on_lan(56080, ROUTES);
    s.s.ctx.paths.under_unit = true;
    let scope = ["--user", "--scope", "--quiet", "--collect"];
    s.runs_on("systemd-run", &["--user"], "running", |_| {});
    let pod = s.pod.clone();
    let words = scope.iter().chain(&["--", "podman", "run", "-d"]).copied();
    s.w.run().on("systemd-run", words).answer_with(move |_| {
        add_switch(&pod);
        ran(0, "switch\n")
    });
    s.start("stream-a").unwrap();
    assert_eq!(s.record("stream-a").unwrap().lan, Some(true));
    assert!(!steps(&s).iter().any(|c| c.starts_with("run")));
}

#[test]
fn test_a_sandbox_keeps_its_address_and_a_gone_one_frees_its_own() {
    covers!("F-SES-10");
    let s = on_lan(56100, ROUTES);
    let address = |name: &str| {
        s.start(name).unwrap();
        let words = lan_words(&s.last_run());
        lifecycle::stop(&s.ctx, &sid(name), None).unwrap();
        words[2].clone()
    };
    assert_eq!(address("stream-b"), "PS_LAN=10.77.0.2/24");
    assert_eq!(address("stream-a"), "PS_LAN=10.77.0.3/24");
    // The switch ended in between: the addresses stay.
    s.pod.remove_container(SWITCH);
    assert_eq!(address("stream-a"), "PS_LAN=10.77.0.3/24");
    assert_eq!(address("stream-b"), "PS_LAN=10.77.0.2/24");
    // stream-b is gone, stream-c is new.
    s.w.sandbox("stream-c");
    s.w.config(
        "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 56100\nsteam = false\n\n\
         [[sandbox]]\nname = \"stream-c\"\nport_base = 56400\nsteam = false\n",
    );
    assert_eq!(address("stream-c"), "PS_LAN=10.77.0.2/24");
    // A file that does not read costs the addresses, not the LAN.
    put(s.ctx.paths.lan_file(), b"{");
    assert_eq!(address("stream-c"), "PS_LAN=10.77.0.2/24");
}

/// A start provisions for minutes; a sandbox created and started meanwhile
/// is not in the config the start read first. Its number stays its own:
/// given to this start, the NIC of the running session would go.
#[test]
fn test_a_sandbox_added_during_a_start_keeps_its_address() {
    covers!("F-SES-10");
    let s = on_lan(56440, ROUTES);
    s.w.sandbox("stream-c");
    let (config, book) = (s.ctx.paths.config_file(), s.ctx.paths.lan_file());
    s.w.run()
        .on("nsenter", ["--version"])
        .answer_with(move |_| {
            // After the start read its config, before it takes an address.
            let mut text = std::fs::read_to_string(&config).unwrap();
            if !text.contains("stream-c") {
                text.push_str(
                    "\n[[sandbox]]\nname = \"stream-c\"\nport_base = 57040\nsteam = false\n",
                );
                std::fs::write(&config, text).unwrap();
                put(&book, br#"{"range":"10.77.0.0","numbers":{"stream-c":2}}"#);
            }
            ran(0, "nsenter from util-linux 2.40\n")
        });
    s.start("stream-b").unwrap();
    let text = std::fs::read_to_string(s.ctx.paths.config_file()).unwrap();
    assert!(text.contains("stream-c"), "added during the start");
    assert_eq!(lan_words(&s.last_run())[2], "PS_LAN=10.77.0.3/24");
    assert_eq!(unshared(&s)[0][3], "p3");
    s.start("stream-c").unwrap();
    assert_eq!(lan_words(&s.last_run())[2], "PS_LAN=10.77.0.2/24");
}

#[test]
fn test_the_range_overlaps_no_route_of_the_host() {
    covers!("F-SES-10");
    for (routes, range) in [
        // No network at all, and a VPN that splits the default route.
        ("[]", "10.77.0"),
        (r#"[{"dst":"0.0.0.0/2"},{"dst":"8.0.0.0/7"}]"#, "10.77.0"),
        // Around it, in it, and beside it.
        (r#"[{"dst":"10.0.0.0/8"}]"#, "172.29.77"),
        (r#"[{"dst":"10.77.0.128/25"}]"#, "172.29.77"),
        (r#"[{"dst":"10.77.0.9"}]"#, "172.29.77"),
        (r#"[{"dst":"10.77.1.0/24"}]"#, "10.77.0"),
        (
            r#"[{"dst":"10.0.0.0/8"},{"dst":"172.16.0.0/12","table":"100"}]"#,
            "192.168.177",
        ),
    ] {
        let s = on_lan(56120, routes);
        s.start("stream-a").unwrap();
        let words = lan_words(&s.last_run());
        assert_eq!(words[2], format!("PS_LAN={range}.2/24"), "{routes}");
    }
}

/// The sessions on it hold a range; a route that came meanwhile moves the
/// LAN only once the switch has ended.
#[test]
fn test_a_new_route_moves_the_lan_only_once_no_session_is_on_it() {
    covers!("F-SES-10");
    let s = on_lan(56140, ROUTES);
    s.start("stream-a").unwrap();
    s.set(|a| a.routes = ran(0, r#"[{"dst":"10.0.0.0/8"}]"#));
    s.start("stream-b").unwrap();
    assert_eq!(lan_words(&s.last_run())[2], "PS_LAN=10.77.0.3/24");
    for name in ["stream-a", "stream-b"] {
        lifecycle::stop(&s.ctx, &sid(name), None).unwrap();
    }
    s.pod.remove_container(SWITCH);
    s.start("stream-b").unwrap();
    assert_eq!(lan_words(&s.last_run())[2], "PS_LAN=172.29.77.3/24");
}
