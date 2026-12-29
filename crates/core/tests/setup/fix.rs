//! The fixes: one root line for every root part, the marker protocol, what
//! fix all leaves out and what a device may not run.

use std::fs;

use podstage_core::doctor::{
    self, DESKTOP_REFRESH, FIREWALL_OPEN, IMAGE_PRUNE, LINGER_ENABLE, NTSYNC_LOAD,
    OLD_IMAGES_REMOVE, OLD_UNIT_DISABLE, Row, UDEV_INSTALL, UNIT_INSTALL,
};
use podstage_core::ops;
use podstage_core::podman::image::{IMAGE_LABEL, SRC_HASH_LABEL};
use podstage_core::run::Caller;
use podstage_core::setup::{fix, shell};
use podstage_proto::Code;
use podstage_proto::api::CheckStatus::{Fail, Ok as Fine, Warn};
use podstage_proto::api::{AppliedRequest, DoctorCheck, FixRequest};
use podstage_testkit::{World, covers};

use crate::{Quiet, ctx, device, host, lines, login, report, row, system_file};

const CONFIG: &str = "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n";

/// firewalld runs and opens nothing.
fn firewalld(w: &World) {
    w.run().on("firewall-cmd", ["--state"]).ok("running\n");
    w.run().on("firewall-cmd", ["--list-ports"]).ok("\n");
    w.run()
        .on("firewall-cmd", ["--query-service=mdns"])
        .ran(1, "no\n", "");
}

/// ufw is on and its rule list cannot be read: what a check wants counts
/// as closed until the record covers it.
fn ufw(w: &World) {
    w.run().on("firewall-cmd", [""; 0]).not_found();
    system_file(w, "/usr/sbin/ufw", "");
    system_file(w, "/etc/ufw/ufw.conf", "ENABLED=yes\n");
}

fn nonce(root_shell: &str) -> String {
    let start = root_shell.find("@@podstage-fix-").unwrap() + "@@podstage-fix-".len();
    root_shell[start..]
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect()
}

fn root_rows() -> podstage_core::doctor::Report {
    report(vec![
        row("ntsync", NTSYNC_LOAD, Warn),
        row("udev-rules", UDEV_INSTALL, Fail),
        row("uinput", UDEV_INSTALL, Fail),
        row("cuse", UDEV_INSTALL, Warn),
        row("mdns-firewall", FIREWALL_OPEN, Warn),
        row("stream-firewall", FIREWALL_OPEN, Warn),
    ])
}

#[test]
fn test_one_root_line_for_all_root_fixes() {
    covers!("F-SET-05", "R-SET-04", "F-SET-03");
    let w = World::new();
    w.config(CONFIG);
    login(&w);
    firewalld(&w);
    let ctx = ctx(&w);
    let all = fix::all_of(&ctx, &host(&w), Caller::Local, &root_rows()).unwrap();
    assert!(all.done.is_empty() && all.failed.is_empty(), "{all:?}");
    // The udev checks share one item; each firewall check is one.
    let checks: Vec<Vec<String>> = all.root.iter().map(|r| r.checks.clone()).collect();
    assert_eq!(
        checks,
        [
            vec!["udev-rules".to_owned(), "uinput".into(), "cuse".into()],
            vec!["mdns-firewall".to_owned()],
            vec!["stream-firewall".to_owned()],
        ]
    );
    // ntsync is a single fix of its own.
    assert_eq!(
        all.skipped.get("ntsync").map(String::as_str),
        Some(fix::SKIP_SINGLE)
    );
    let line = all.root_shell.clone().unwrap();
    assert!(!line.contains('\n'), "{line}");
    let nonce = nonce(&line);
    for i in 0..3 {
        assert!(
            line.contains(&format!("@@podstage-fix-{nonce} {i} %d")),
            "{line}"
        );
    }
    assert!(!line.contains("sudo") && !line.contains("pkexec"), "{line}");
    assert!(line.contains("udevadm control --reload"), "{line}");
    assert!(line.contains("--add-service=mdns"), "{line}");
    assert!(line.contains("--add-port=47989/tcp"), "{line}");
    // The commands a person runs by hand are the same steps, with sudo.
    for item in &all.root {
        assert!(item.commands.iter().all(|c| c.starts_with("sudo ")));
    }
    // Nothing root ran: no program but the firewall and id was asked.
    for call in lines(&w) {
        assert!(
            call.starts_with("firewall-cmd --state")
                || call.starts_with("firewall-cmd --list-ports")
                || call.starts_with("firewall-cmd --query-service")
                || call == "id -un",
            "{call}"
        );
    }

    // The setup plan names the same root part and its staged files; a
    // page finds the firewall rows by their fix.
    let plan = fix::setup_plan(&ctx, &host(&w), &root_rows()).unwrap();
    let firewall: Vec<&str> = plan
        .checks
        .iter()
        .filter(|c| c.fix.as_deref() == Some(FIREWALL_OPEN.id))
        .map(|c| c.id.as_str())
        .collect();
    assert_eq!(firewall, ["mdns-firewall", "stream-firewall"]);
    assert!(
        plan.checks
            .iter()
            .filter(|c| firewall.contains(&c.id.as_str()))
            .all(|c| c.fix_root && c.fix_all),
        "{:?}",
        plan.checks
    );
    assert!(plan.commands[0].contains("71-podstage-input-owner.rules"));
    assert!(plan.root_shell.is_some());
    assert_eq!(plan.staged.len(), 2, "{:?}", plan.staged);
}

#[test]
fn test_marker_protocol_maps_done_and_failed() {
    covers!("R-SET-04", "T-SET-01", "F-SET-11");
    let w = World::new();
    w.config(CONFIG);
    login(&w);
    ufw(&w);
    let ctx = ctx(&w);
    let host = host(&w);
    let all = fix::all_of(&ctx, &host, Caller::Local, &root_rows()).unwrap();
    let line = all.root_shell.unwrap();
    assert!(line.contains("ufw allow 47989/tcp"), "{line}");
    assert!(line.contains("ufw allow 5353/udp"), "{line}");
    let n = nonce(&line);
    // Item 0 ends without a break; item 1 fails, says so on stderr (the
    // line sends it to stdout) and prints a marker of a foreign nonce;
    // item 2 prints no marker of its own.
    let output = format!(
        "Rules updated\n@@podstage-fix-{n} 0 0\n\
         ERROR: could not add\n@@podstage-fix-0bad0bad 1 0\n\n@@podstage-fix-{n} 1 1\n\
         half"
    );
    let parsed = shell::outcomes(&output, &n, 3);
    assert_eq!(parsed[0], Ok("Rules updated".to_owned()));
    let failed = parsed[1].clone().unwrap_err();
    assert!(failed.contains("ERROR: could not add"), "{failed}");
    assert!(failed.contains("@@podstage-fix-0bad0bad 1 0"), "{failed}");
    assert_eq!(parsed[2], Err(output.clone()));

    let applied = fix::applied(
        &ctx,
        &host,
        &AppliedRequest {
            check: None,
            output: Some(output),
        },
    )
    .unwrap();
    assert_eq!(applied.done, ["udev-rules", "uinput", "cuse"]);
    assert_eq!(applied.failed, ["mdns-firewall", "stream-firewall"]);
    // A failed ufw item is not recorded.
    assert!(!ctx.paths.data_dir.join("ufw-fix.json").exists());

    // A second run: the stream item goes through and is recorded, with the
    // ports it opened.
    let all = fix::all_of(&ctx, &host, Caller::Local, &root_rows()).unwrap();
    let n = nonce(all.root_shell.as_deref().unwrap());
    let output =
        format!("@@podstage-fix-{n} 0 0\n@@podstage-fix-{n} 1 0\n@@podstage-fix-{n} 2 0\n");
    let applied = fix::applied(
        &ctx,
        &host,
        &AppliedRequest {
            check: None,
            output: Some(output),
        },
    )
    .unwrap();
    assert!(applied.failed.is_empty(), "{applied:?}");
    let record: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(ctx.paths.data_dir.join("ufw-fix.json")).unwrap())
            .unwrap();
    let stream: Vec<&str> = record["stream firewall"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(
        stream.contains(&"47989/tcp") && stream.contains(&"48100/udp"),
        "{record}"
    );
    assert_eq!(record["mdns firewall"], serde_json::Value::Bool(true));
    // The doctor now reads the ports as applied.
    let row = podstage_core::doctor::run_on(&ctx, &host, "stream-firewall").unwrap();
    assert_eq!(row.status, Fine, "{}", row.detail);

    // Output that names no pending line fails nothing and marks nothing.
    let applied = fix::applied(
        &ctx,
        &host,
        &AppliedRequest {
            check: None,
            output: Some("Error executing command as another user\n".into()),
        },
    )
    .unwrap();
    assert!(applied.done.is_empty(), "{applied:?}");
}

#[test]
fn test_without_its_marker_every_item_fails_with_the_whole_output() {
    covers!("T-SET-01", "R-SET-04");
    let w = World::new();
    w.config(CONFIG);
    login(&w);
    firewalld(&w);
    let ctx = ctx(&w);
    let all = fix::all_of(&ctx, &host(&w), Caller::Local, &root_rows()).unwrap();
    let n = nonce(all.root_shell.as_deref().unwrap());
    // pkexec dismissed: exit 126, no marker at all.
    let output = format!("Error executing command as another user: Not authorized {n}\n");
    let parsed = shell::outcomes(&output, &n, 3);
    assert!(
        parsed.iter().all(|p| *p == Err(output.clone())),
        "{parsed:?}"
    );
    let applied = fix::applied(
        &ctx,
        &host(&w),
        &AppliedRequest {
            check: None,
            output: Some(output),
        },
    )
    .unwrap();
    assert!(applied.done.is_empty());
    assert_eq!(applied.failed.len(), 5, "{applied:?}");
}

#[test]
fn test_an_applied_check_records_the_ufw_ports_and_nothing_else() {
    covers!("F-SET-11");
    let w = World::new();
    w.config(CONFIG);
    ufw(&w);
    let ctx = ctx(&w);
    let host = host(&w);
    let applied = fix::applied(
        &ctx,
        &host,
        &AppliedRequest {
            check: Some("mdns-firewall".into()),
            output: None,
        },
    )
    .unwrap();
    assert_eq!(applied.done, ["mdns-firewall"]);
    let record = fs::read_to_string(ctx.paths.data_dir.join("ufw-fix.json")).unwrap();
    assert!(record.contains("\"mdns firewall\":true"), "{record}");
    for bad in [
        AppliedRequest {
            check: Some("udev-rules".into()),
            output: None,
        },
        AppliedRequest::default(),
        AppliedRequest {
            check: Some("mdns-firewall".into()),
            output: Some(String::new()),
        },
    ] {
        let err = fix::applied(&ctx, &host, &bad).unwrap_err();
        assert_eq!(err.code, Code::Invalid, "{bad:?}");
    }
}

#[test]
fn test_fix_all_never_contains_a_fix_for_an_older_version() {
    covers!("F-SET-05", "R-SET-03");
    let w = World::new();
    w.config(CONFIG);
    let p = w.run().podman();
    p.image("0ld0000000000001")
        .name("localhost/podstage-runtime:latest")
        .label(SRC_HASH_LABEL, "abc")
        .add();
    w.run().on("loginctl", ["enable-linger"]).ok("");
    let ctx = ctx(&w);
    let rows = report(vec![
        row("old-unit", OLD_UNIT_DISABLE, Warn),
        row("old-images", OLD_IMAGES_REMOVE, Warn),
        row("stale-images", IMAGE_PRUNE, Warn),
        row("linger", LINGER_ENABLE, Warn),
    ]);
    let all = fix::all_of(&ctx, &host(&w), Caller::Local, &rows).unwrap();
    assert_eq!(all.done, ["linger"]);
    for id in ["old-unit", "old-images", "stale-images"] {
        assert_eq!(
            all.skipped.get(id).map(String::as_str),
            Some(fix::SKIP_SINGLE),
            "{id}"
        );
    }
    assert!(all.root.is_empty() && all.root_shell.is_none());
    for call in lines(&w) {
        assert!(!call.contains("podstage-web"), "{call}");
        assert!(!call.contains("image rm"), "{call}");
    }
    assert!(p.has_image("0ld0000000000001"));
    // The contract's rule holds for the flags too: no older-version fix is
    // marked for fix all.
    const { assert!(!OLD_UNIT_DISABLE.all && !OLD_IMAGES_REMOVE.all) };
}

#[test]
fn test_a_device_never_rewrites_the_unit_or_the_entries() {
    covers!("F-SET-04", "F-SET-05", "R-SET-03");
    let w = World::new();
    w.config(CONFIG);
    w.run().on("loginctl", ["enable-linger"]).ok("");
    let ctx = ctx(&w);
    let rows = report(vec![
        row("unit", UNIT_INSTALL, Warn),
        row("desktop-entries", DESKTOP_REFRESH, Warn),
        row("linger", LINGER_ENABLE, Warn),
    ]);
    let all = fix::all_of(&ctx, &host(&w), device(), &rows).unwrap();
    assert_eq!(all.done, ["linger"]);
    for id in ["unit", "desktop-entries"] {
        assert_eq!(
            all.skipped.get(id).map(String::as_str),
            Some(fix::SKIP_OWN_UNIT)
        );
    }
    for check in ["unit", "desktop-entries"] {
        let err = ops::setup::fix(
            &ctx,
            device(),
            FixRequest {
                check: check.into(),
            },
            &Quiet,
        )
        .unwrap_err();
        assert_eq!(err.code, Code::OwnUnit, "{check}");
    }
    assert_eq!(lines(&w), ["loginctl enable-linger"]);
}

#[test]
fn test_old_images_go_by_id_without_force_and_a_refusal_is_reported() {
    covers!("F-SET-04");
    let w = World::new();
    let p = w.run().podman();
    p.image("0ld0000000000001")
        .name("localhost/podstage-runtime:latest")
        .label(SRC_HASH_LABEL, "abc")
        .size(1000)
        .add();
    p.image("0ld0000000000002")
        .name("localhost/podstage-runtime:moonlight")
        .label(SRC_HASH_LABEL, "def")
        .add();
    // An untagged older build is not listed, so it is not removed.
    p.image("0ld0000000000003")
        .label(SRC_HASH_LABEL, "ghi")
        .add();
    // This version's own build carries the recipe label: never old.
    p.image("1111111111110001")
        .name("localhost/podstage-session:latest")
        .label(SRC_HASH_LABEL, "jkl")
        .label("io.podstage.recipe", "1")
        .label(IMAGE_LABEL, "localhost/podstage-session:latest")
        .add();
    p.container("my-box")
        .id("b0b000000001")
        .state("exited")
        .image("0ld0000000000002")
        .add();
    let ctx = ctx(&w);
    let row = podstage_core::doctor::run_on(&ctx, &host(&w), "old-images").unwrap();
    assert_eq!(row.status, Warn, "{}", row.detail);
    let err = fix::run(&ctx, &host(&w), Caller::Local, "old-images", &Quiet).unwrap_err();
    assert_eq!(err.code, Code::FixFailed);
    assert!(err.detail.contains("0ld0000000000002"), "{}", err.detail);
    assert!(!p.has_image("0ld0000000000001"));
    assert!(p.has_image("0ld0000000000002"));
    assert!(p.has_image("0ld0000000000003"));
    assert!(p.has_image("1111111111110001"));
    let removals: Vec<String> = lines(&w)
        .into_iter()
        .filter(|l| l.contains(" rm "))
        .collect();
    assert_eq!(
        removals,
        [
            "podman image rm -- 0ld0000000000001",
            "podman image rm -- 0ld0000000000002"
        ]
    );
}

#[test]
fn test_prune_tells_a_device_how_many_images_stay_and_no_names() {
    covers!("F-SET-09");
    let w = World::new();
    let p = w.run().podman();
    let ctx = ctx(&w);
    let name = ctx.paths.session_image();
    p.image("cccccccccccc0001")
        .label(IMAGE_LABEL, &name)
        .size(500)
        .add();
    p.image("cccccccccccc0002")
        .label(IMAGE_LABEL, &name)
        .size(700)
        .add();
    p.container("my-box")
        .id("b0b000000001")
        .state("running")
        .image("cccccccccccc0002")
        .add();
    let found = fix::run(&ctx, &host(&w), device(), "stale-images", &Quiet).unwrap();
    assert!(found.done);
    assert!(found.output.contains("1 kept"), "{}", found.output);
    assert!(!found.output.contains("my-box"), "{}", found.output);
    assert!(
        !found.output.contains("cccccccccccc0002"),
        "{}",
        found.output
    );

    // The local caller gets the names.
    p.image("cccccccccccc0003").label(IMAGE_LABEL, &name).add();
    let found = fix::run(&ctx, &host(&w), Caller::Local, "stale-images", &Quiet).unwrap();
    assert!(found.output.contains("my-box"), "{}", found.output);

    let pruned = ops::setup::prune_images(&ctx, device()).unwrap();
    assert_eq!((pruned.count, pruned.freed), (0, 0));
}

#[test]
fn test_a_check_that_is_fine_has_nothing_to_fix() {
    covers!("F-SET-04");
    let w = World::new();
    login(&w);
    let ctx = ctx(&w);
    let host = host(&w);
    let rules = podstage_core::setup::udev::generate(crate::USER).unwrap();
    system_file(
        &w,
        podstage_core::setup::udev::OWNER_RULE,
        &rules.owner_rule,
    );
    system_file(&w, podstage_core::setup::udev::MODULES_FILE, &rules.modules);
    let err = fix::plan(&ctx, &host, "udev-rules").unwrap_err();
    assert_eq!(err.code, Code::NothingToFix);
    let err = fix::plan(&ctx, &host, "no-such-check").unwrap_err();
    assert_eq!(err.code, Code::Invalid);
    // A check without a fix at all.
    w.run()
        .on("podman", ["--version"])
        .ok("podman version 5.0.0\n");
    let err = fix::plan(&ctx, &host, "podman").unwrap_err();
    assert_eq!(err.code, Code::NothingToFix);

    // Outdated: the plan is the staged install, as root, with its line.
    fs::write(host.path(podstage_core::setup::udev::MODULES_FILE), "").unwrap();
    let plan = fix::plan(&ctx, &host, "udev-rules").unwrap();
    assert!(plan.root);
    assert!(plan.commands.iter().all(|c| c.starts_with("sudo ")));
    assert!(plan.root_shell.unwrap().contains("@@podstage-fix-"));
}

#[test]
fn test_a_hand_mark_is_accepted_exactly_where_the_row_says_so() {
    covers!("F-SET-11");
    let w = World::new();
    w.config(CONFIG);
    // No firewall runs: a marked firewall check has nothing left to open.
    w.run().on("firewall-cmd", [""; 0]).not_found();
    let ctx = ctx(&w);
    let mut by_hand = 0;
    for check in doctor::CHECKS {
        let row = Row {
            id: check.id.to_owned(),
            group: check.group,
            name: check.name.to_owned(),
            status: Warn,
            detail: String::new(),
            fix: check.fix,
        };
        let flag = DoctorCheck::from(&row).fix_by_hand;
        let req = AppliedRequest {
            check: Some(check.id.to_owned()),
            output: None,
        };
        match fix::applied(&ctx, &host(&w), &req) {
            Ok(applied) => {
                assert!(flag, "{} is marked but its row says no", check.id);
                assert_eq!(applied.done, [check.id]);
                by_hand += 1;
            }
            Err(e) => {
                assert!(!flag, "{} is refused but its row says yes: {e}", check.id);
                assert_eq!(e.code, Code::Invalid, "{}", check.id);
            }
        }
    }
    // Today the firewall checks, and only they.
    assert_eq!(by_hand, 3);
    assert!(doctor::fix_by_hand("stream-firewall"));
    assert!(!doctor::fix_by_hand("udev-rules"));
}
