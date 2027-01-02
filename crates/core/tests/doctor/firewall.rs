//! The firewall checks against the reference's recordings and the rules of
//! ufw's first-match order.

use std::fs;
use std::path::Path;

use podstage_core::doctor::{self, Row};
use podstage_core::setup::fix;
use podstage_proto::api::{AppliedRequest, CheckStatus};
use podstage_testkit::{covers, golden};
use serde_json::Value;

use super::world::{World, failed, ran};

const RULES: &str = "/etc/ufw/user.rules";
const CONF: &str = "/etc/ufw/ufw.conf";
const FIREWALL_FIX: &str = "firewall.open";

fn status_of(word: &str) -> CheckStatus {
    match word {
        "OK" => CheckStatus::Ok,
        "WARN" => CheckStatus::Warn,
        "FAIL" => CheckStatus::Fail,
        "INFO" => CheckStatus::Info,
        other => panic!("status {other}"),
    }
}

/// The files of a recorded case under `tree/`: `etc` and `sbin` are the
/// system's, `data` is the data folder.
fn lay_out(w: &World, tree: &Path) {
    let mut todo = vec![tree.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                todo.push(path);
                continue;
            }
            let rel = path
                .strip_prefix(tree)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let text = fs::read_to_string(&path).unwrap();
            match rel.strip_prefix("data/") {
                Some(data) => w.data_file(data, &text),
                None => w.system_file(&format!("/{rel}"), &text),
            }
        }
    }
}

/// One recorded case as a machine: the sandbox bases, the web settings and
/// firewalld's answers. Bases `[]` is the default base, one sandbox on it.
fn case(name: &str) -> (World, Value) {
    let dir = golden::path("firewall").join(name);
    let input: Value =
        serde_json::from_slice(&fs::read(dir.join("input/case.json")).unwrap()).unwrap();
    let expected: Value =
        serde_json::from_slice(&fs::read(dir.join("expected/result.json")).unwrap()).unwrap();
    let w = World::new();
    let mut bases: Vec<u16> = input["stream_port_bases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| u16::try_from(b.as_i64().unwrap()).unwrap())
        .collect();
    if bases.is_empty() {
        bases.push(47989);
    }
    w.bases(&bases);
    let web = &input["web"];
    let lan = web["enabled"].as_bool().unwrap() && web["bind"] == "lan";
    w.config(|c| {
        c.web.lan = Some(lan);
        c.web.port = u16::try_from(web["port"].as_i64().unwrap()).unwrap();
    });
    let tree = dir.join("input/tree");
    if tree.is_dir() {
        lay_out(&w, &tree);
    }
    match &input["firewalld"] {
        Value::Null => {}
        fw => {
            let state = if fw["state"] == "running" {
                ran(0, "running\n")
            } else {
                failed(252, "not running\n")
            };
            w.sim.on("firewall-cmd --state", state);
            let rc = fw["ports_rc"].as_i64().unwrap_or(0);
            let ports = fw["ports"].as_str().unwrap();
            w.sim.on(
                "firewall-cmd --list-ports",
                if rc == 0 {
                    ran(0, &format!("{ports}\n"))
                } else {
                    failed(i32::try_from(rc).unwrap(), ports)
                },
            );
            let mdns = fw["mdns"].as_str().unwrap();
            w.sim.on(
                "firewall-cmd --query-service=mdns",
                ran(i32::from(mdns != "yes"), &format!("{mdns}\n")),
            );
        }
    }
    (w, expected)
}

#[test]
fn test_firewall_verdicts_match_the_recordings() {
    covers!("F-DOC-05", "R-DOC-04", "T-DOC-01");
    let mut names: Vec<String> = fs::read_dir(golden::path("firewall"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names.len(),
        13,
        "a recording was added or removed: {names:?}"
    );
    for name in names {
        let (w, expected) = case(&name);
        for (id, key) in [
            ("mdns-firewall", "check_mdns"),
            ("stream-firewall", "check_stream_firewall"),
            ("web-firewall", "check_web_firewall"),
        ] {
            let row = w.row(id);
            let want = &expected[key];
            let at = format!("{name}/{id}: {} | {}", row.status.as_str(), row.detail);
            if id == "web-firewall" && !w.lan_on() {
                // The reference told "web service off" and "loopback only".
                // With LAN access off there is no TCP listener to open.
                assert_eq!(row.status, CheckStatus::Info, "{at}");
                assert_eq!(row.detail, "LAN access is off", "{at}");
                continue;
            }
            assert_eq!(
                row.status,
                status_of(want["status"].as_str().unwrap()),
                "{at}"
            );
            assert_eq!(row.detail, want["detail"].as_str().unwrap(), "{at}");
            let wants_fix = !want["fix"].as_str().unwrap().is_empty();
            assert_eq!(row.fix.is_some(), wants_fix, "{at}");
            if let Some(fix) = row.fix {
                assert_eq!(fix.id, FIREWALL_FIX);
                assert!(fix.root);
            }
        }
    }
}

trait LanOn {
    fn lan_on(&self) -> bool;
}

impl LanOn for World {
    fn lan_on(&self) -> bool {
        podstage_core::config::load(&self.ctx).unwrap().web.lan == Some(true)
    }
}

fn ufw_world(rules: &str) -> World {
    let w = World::new();
    w.bases(&[47989]);
    w.config(|c| c.web.lan = Some(true));
    w.system_file(CONF, "ENABLED=yes\n");
    w.system_file("/usr/sbin/ufw", "#!/bin/sh\n");
    w.system_file(
        RULES,
        &format!("*filter\n:ufw-user-input - [0:0]\n{rules}COMMIT\n"),
    );
    w
}

const STREAM_OPEN: &str = "\
-A ufw-user-input -p tcp --dports 47984,47989,48010 -j ACCEPT
-A ufw-user-input -p udp --dport 47998:48000 -j ACCEPT
-A ufw-user-input -p udp --dports 48100,48200 -j ACCEPT
-A ufw-user-input -p tcp --dport 47800 -j ACCEPT
";

#[test]
fn test_blocking_rule_shadows_an_allow() {
    covers!("R-DOC-04", "T-DOC-01");
    // A drop before the allow closes the port; the allow after it is dead.
    let w = ufw_world(&format!(
        "-A ufw-user-input -p tcp --dport 47989 -j DROP\n{STREAM_OPEN}"
    ));
    let row = w.row("stream-firewall");
    assert_eq!(row.status, CheckStatus::Warn);
    assert_eq!(
        row.detail,
        "closed in ufw: 47989/tcp. Moonlight may fail to pair/stream"
    );

    // A reject of the web port in front of its allow.
    let w = ufw_world(&format!(
        "-A ufw-user-input -p tcp --dport 47800 -j REJECT\n{STREAM_OPEN}"
    ));
    assert_eq!(w.row("web-firewall").status, CheckStatus::Warn);
    assert_eq!(w.row("stream-firewall").status, CheckStatus::Ok);

    // A drop after the allow changes nothing: first match wins.
    let w = ufw_world(&format!(
        "{STREAM_OPEN}-A ufw-user-input -p tcp --dport 47989 -j DROP\n"
    ));
    assert_eq!(w.row("stream-firewall").status, CheckStatus::Ok);

    // A blocked range in front of the allow closes every port in it.
    let w = ufw_world(&format!(
        "-A ufw-user-input -p udp --dport 47998:47999 -j DROP\n{STREAM_OPEN}"
    ));
    let row = w.row("stream-firewall");
    assert_eq!(
        row.detail,
        "closed in ufw: 47998/udp, 47999/udp. Moonlight may fail to pair/stream"
    );

    // A drop of another protocol does not shadow.
    let w = ufw_world(&format!(
        "-A ufw-user-input -p udp --dport 47989 -j DROP\n{STREAM_OPEN}"
    ));
    assert_eq!(w.row("stream-firewall").status, CheckStatus::Ok);
}

#[test]
fn test_ufw_rules_that_apply_to_part_of_the_traffic_open_nothing() {
    covers!("R-DOC-04");
    // Narrowed by source, interface, destination or rate: not open for all.
    for narrow in [
        "-s 192.168.0.0/16",
        "-i eth0",
        "-o eth0",
        "-d 10.0.0.1",
        "--in-interface eth0",
        "-m limit --limit 3/min",
    ] {
        let w = ufw_world(&format!(
            "-A ufw-user-input -p tcp --dport 47800 {narrow} -j ACCEPT\n"
        ));
        let row = w.row("web-firewall");
        assert_eq!(row.status, CheckStatus::Warn, "{narrow}: {}", row.detail);
    }
    // A narrowed drop does not close a port either.
    let w = ufw_world(&format!(
        "-A ufw-user-input -p tcp --dport 47800 -s 10.0.0.0/8 -j DROP\n{STREAM_OPEN}"
    ));
    assert_eq!(w.row("web-firewall").status, CheckStatus::Ok);
    // A broad range covers: ufw writes a port range with a colon.
    let w = ufw_world(
        "-A ufw-user-input -p tcp --dport 1024:65535 -j ACCEPT\n-A ufw-user-input -p udp --dport 1024:65535 -j ACCEPT\n",
    );
    assert_eq!(w.row("stream-firewall").status, CheckStatus::Ok);
    assert_eq!(w.row("web-firewall").status, CheckStatus::Ok);
}

#[test]
fn test_firewall_set_is_head_sandbox_blocks_and_web_port() {
    covers!("F-DOC-05");
    let w = World::new();
    w.config(|c| {
        c.host.port_base = 50000;
        c.sandboxes = vec![
            podstage_core::config::SandboxConfig::new(
                podstage_proto::Sid::parse("stream-a").unwrap(),
                51000,
            ),
            podstage_core::config::SandboxConfig::new(
                podstage_proto::Sid::parse("stream-b").unwrap(),
                52000,
            ),
        ];
        c.web.lan = Some(true);
        c.web.port = 47900;
    });
    w.sim.on("firewall-cmd --state", ran(0, "running\n"));
    w.sim.on("firewall-cmd --list-ports", ran(0, "\n"));
    let row = w.row("stream-firewall");
    assert_eq!(row.status, CheckStatus::Warn);
    // The head's two TCP ports, then both blocks, tcp before udp.
    for port in [
        "49995/tcp",
        "50000/tcp",
        "50995/tcp",
        "51000/tcp",
        "51021/tcp",
        "51009/udp",
        "51010/udp",
        "51011/udp",
        "51111/udp",
        "51211/udp",
        "51995/tcp",
        "52000/tcp",
        "52021/tcp",
        "52009/udp",
        "52211/udp",
    ] {
        assert!(row.detail.contains(port), "{port} missing: {}", row.detail);
    }
    assert!(
        !row.detail.contains("47900"),
        "the web port is its own check"
    );
    assert!(w.row("web-firewall").detail.contains("47900/tcp"));

    // What a fix must open is the same set, by protocol.
    let gaps = doctor::firewall::gaps_on(&w.ctx, &w.host, "stream-firewall").unwrap();
    assert!(gaps.tcp.contains(&49995) && gaps.tcp.contains(&50000));
    assert!(gaps.udp.contains(&52211));
    assert!(!gaps.mdns);
    let web = doctor::firewall::gaps_on(&w.ctx, &w.host, "web-firewall").unwrap();
    assert_eq!((web.tcp, web.udp), (vec![47900], vec![]));
}

#[test]
fn test_a_silent_firewall_program_is_not_no_firewall() {
    covers!("F-DOC-05");
    let w = World::new();
    w.bases(&[47989]);
    w.config(|c| c.web.lan = Some(true));
    w.sim.on(
        "firewall-cmd --state",
        podstage_core::run::Outcome::NoAnswer,
    );
    for id in ["mdns-firewall", "stream-firewall", "web-firewall"] {
        let row: Row = w.row(id);
        assert_eq!(row.status, CheckStatus::Warn, "{id}");
        assert!(
            row.detail.starts_with("could not look"),
            "{id}: {}",
            row.detail
        );
        assert!(
            row.fix.is_none(),
            "{id} offers a fix for what it could not see"
        );
    }
}

/// Over ssh there is no polkit agent, and firewalld refuses every question
/// (exit 253): it runs. Only 252 says that it does not.
#[test]
fn test_a_firewalld_that_may_not_be_asked_runs() {
    covers!("F-DOC-05", "F-SET-11");
    let w = World::new();
    w.bases(&[47989]);
    w.config(|c| c.web.lan = Some(true));
    let refused = failed(
        253,
        "Authorization failed.\n    Make sure polkit agent is running.\n",
    );
    w.sim.on("firewall-cmd --state", refused);
    for (id, what) in [
        ("mdns-firewall", "mDNS"),
        ("stream-firewall", "the Moonlight ports"),
        ("web-firewall", "47800/tcp"),
    ] {
        let row: Row = w.row(id);
        assert_eq!(row.status, CheckStatus::Warn, "{id}: {}", row.detail);
        assert_eq!(
            row.detail,
            format!("firewalld is active and answers only root here, so {what} cannot be verified")
        );
        assert_eq!(row.fix.map(|f| f.id), Some(FIREWALL_FIX), "{id}");
        // Run by hand and recorded, the doctor stops asking.
        let applied = AppliedRequest {
            check: Some(id.to_owned()),
            output: None,
        };
        fix::applied(&w.ctx, &w.host, &applied).unwrap();
        let row = w.row(id);
        assert_eq!(row.status, CheckStatus::Ok, "{id}: {}", row.detail);
        assert!(row.detail.contains("not verifiable without root"), "{id}");
    }
    // A second sandbox has ports the record does not name.
    w.bases(&[47989, 48289]);
    assert_eq!(w.row("stream-firewall").status, CheckStatus::Warn);

    w.sim
        .on("firewall-cmd --state", failed(252, "not running\n"));
    assert_eq!(w.row("stream-firewall").status, CheckStatus::Ok);
}

#[test]
fn test_ufw_conf_that_cannot_be_read_is_unknown_not_off() {
    covers!("F-DOC-05");
    use std::os::unix::fs::PermissionsExt;
    if rustix::process::getuid().is_root() {
        return;
    }
    let w = ufw_world(STREAM_OPEN);
    let conf = w.host.path(CONF);
    fs::set_permissions(&conf, fs::Permissions::from_mode(0o000)).unwrap();
    let row = w.row("stream-firewall");
    assert_eq!(row.status, CheckStatus::Warn);
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
    fs::set_permissions(&conf, fs::Permissions::from_mode(0o644)).unwrap();
}

#[test]
fn test_gaps_of_an_unusable_config_carry_the_configs_own_code() {
    covers!("F-DOC-05");
    let w = World::new();
    std::fs::create_dir_all(&w.ctx.paths.config_dir).unwrap();
    std::fs::write(w.ctx.paths.config_file(), "schema = 1\n[[sandbox\n").unwrap();
    let err =
        podstage_core::doctor::firewall::gaps_on(&w.ctx, &w.host, "stream-firewall").unwrap_err();
    let loaded = podstage_core::config::load(&w.ctx).unwrap_err();
    assert_eq!(err.code, loaded.code);
}

#[test]
fn test_a_failed_firewall_query_shows_one_bounded_line_without_names() {
    covers!("F-DOC-05");
    let w = World::new();
    w.sim.on("firewall-cmd --state", ran(0, "running\n"));
    let said = format!(
        "{}/x for {} {}\nsecond line",
        w.home().display(),
        super::world::USER,
        "z".repeat(500)
    );
    w.sim.on("firewall-cmd --list-ports", failed(1, &said));
    let row = w.row("stream-firewall");
    assert!(
        row.detail
            .starts_with("cannot query firewalld (~/x for <user> z"),
        "{}",
        row.detail
    );
    assert!(!row.detail.contains("second"));
    assert!(row.detail.len() < 200, "{}", row.detail.len());
    // Without a login the text could carry it: it is not shown.
    w.sim.on("id -un", podstage_core::run::Outcome::NoAnswer);
    let row = w.row("stream-firewall");
    assert!(row.detail.contains("no further text"), "{}", row.detail);
}
