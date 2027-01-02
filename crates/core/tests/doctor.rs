//! The doctor: its table of checks, the report and its exit rule, the bounds
//! on what a check waits for, and what a run leaves behind. The checks
//! themselves are in `doctor/`.
//!
//! No real program runs: a scripted runner answers (`support/doctor_world`),
//! the files of the system are a temp tree, and `/proc` and `/sys` of the
//! machine are not looked at.

#[path = "support/doctor_world.rs"]
mod world;

#[path = "doctor/firewall.rs"]
mod firewall;
#[path = "doctor/games.rs"]
mod games;
#[path = "doctor/games_kept.rs"]
mod games_kept;
#[path = "doctor/head.rs"]
mod head;
#[path = "doctor/host.rs"]
mod host;
#[path = "doctor/image.rs"]
mod image;
#[path = "doctor/input.rs"]
mod input;
#[path = "doctor/old.rs"]
mod old;
#[path = "doctor/web.rs"]
mod web;

use std::collections::BTreeSet;

use podstage_core::doctor::{
    self, CALL_TIMEOUT_MAX, CHECK_CALLS_MAX, CHECKS, Check, Env, Finding, Report,
};
use podstage_core::setup::udev;
use podstage_proto::api::{CheckGroup, CheckStatus, DoctorReport};
use podstage_testkit::fake_podman::DEVICE_GID;
use podstage_testkit::{Lines, covers};
use world::{World, snapshot};

#[test]
fn test_every_check_has_a_unique_id_and_a_group() {
    covers!("F-DOC-01");
    let ids: BTreeSet<&str> = CHECKS.iter().map(|c| c.id).collect();
    assert_eq!(ids.len(), CHECKS.len(), "ids repeat");
    let names: BTreeSet<&str> = CHECKS.iter().map(|c| c.name).collect();
    assert_eq!(names.len(), CHECKS.len(), "names repeat");
    for check in CHECKS {
        assert!(
            !check.id.is_empty()
                && check
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "id {:?} is no lowercase kebab word",
            check.id
        );
        assert!(!check.name.is_empty());
    }
    // Groups in the order the Setup page works through them, none empty.
    let order = [CheckGroup::Host, CheckGroup::Streaming, CheckGroup::Web];
    let mut at = 0;
    for check in CHECKS {
        let pos = order.iter().position(|g| *g == check.group).unwrap();
        assert!(pos >= at, "{} is out of group order", check.id);
        at = pos;
    }
    for group in order {
        assert!(
            CHECKS.iter().any(|c| c.group == group),
            "{group:?} is empty"
        );
    }
    // What the contract names and the plan promises is there.
    for id in [
        "podman",
        "nvidia-cdi",
        "gpu-vendor",
        "gpu-encoder",
        "ntsync",
        "steam",
        "setfacl",
        "udev-rules",
        "uinput",
        "uhid",
        "cuse",
        "image",
        "stale-images",
        "mdns-firewall",
        "stream-firewall",
        "web-firewall",
        "web-port",
        "unit",
        "linger",
        "non-steam-games",
        "desktop-entries",
        "old-unit",
        "old-images",
        "discovery",
        "host-identity",
        "session-capacity",
        "cpu-weight",
        "head-ports",
        "stream-encoder",
        "session-lan",
        "nvidia-graphics",
        "steam-library",
    ] {
        assert!(ids.contains(id), "no check {id}");
    }
}

#[test]
fn test_fix_ids_exist() {
    covers!("F-DOC-01", "F-DOC-09");
    // The fixes the checks name: one fix per id.
    let fixes: Vec<_> = CHECKS.iter().filter_map(|c| c.fix).collect();
    for f in &fixes {
        assert!(
            fixes.iter().all(|g| g.id != f.id || g == f),
            "the fix id {} names two fixes",
            f.id
        );
    }
    let fix = |id: &str| *fixes.iter().find(|f| f.id == id).unwrap();
    // What needs root, and what the older version's fixes may not join.
    let root = [
        "udev.install",
        "firewall.open",
        "ntsync.load",
        "avahi.enable",
    ];
    let user = [
        "image.build",
        "image.prune",
        "unit.install",
        "linger.enable",
        "desktop.refresh",
        "nvidia.fetch",
        "old-unit.disable",
        "old-images.remove",
    ];
    let fix_ids: BTreeSet<&str> = fixes.iter().map(|f| f.id).collect();
    assert_eq!(
        fix_ids,
        root.into_iter().chain(user).collect::<BTreeSet<_>>(),
        "a fix no check offers, or a check without its fix"
    );
    for id in root {
        assert!(fix(id).root, "{id} runs as root");
    }
    for id in user {
        assert!(!fix(id).root, "{id} runs as the user");
    }
    // Fix all skips the long in-process work, the optional and the
    // older version's.
    for id in [
        "image.build",
        "image.prune",
        "old-unit.disable",
        "ntsync.load",
        "nvidia.fetch",
    ] {
        assert!(!fix(id).all, "{id} stays a single fix");
    }
    for id in ["udev.install", "firewall.open", "desktop.refresh"] {
        assert!(fix(id).all, "{id} is part of fix all");
    }
    // The desktop entries check has its fix.
    let entries = CHECKS.iter().find(|c| c.id == "desktop-entries").unwrap();
    assert_eq!(entries.fix.as_ref().unwrap().id, "desktop.refresh");
    // What the older version left is removed by fixes of their own, never
    // as root and never with fix all.
    for (check, id) in [
        ("old-images", "old-images.remove"),
        ("old-unit", "old-unit.disable"),
    ] {
        let fix = CHECKS.iter().find(|c| c.id == check).unwrap().fix.unwrap();
        assert_eq!(fix.id, id);
        assert!(!fix.root && !fix.all, "{id}");
    }
}

#[test]
fn test_report_exit_rule() {
    covers!("F-DOC-01");
    let report = |rows: &[(CheckStatus, &str)]| Report {
        rows: rows
            .iter()
            .enumerate()
            .map(|(i, (status, detail))| doctor::Row {
                id: format!("c{i}"),
                group: CheckGroup::Host,
                name: format!("check {i}"),
                status: *status,
                detail: (*detail).to_owned(),
                fix: None,
            })
            .collect(),
        finished: 981_173_106,
    };
    use CheckStatus::{Fail, Info, Ok, Warn};
    assert_eq!(
        report(&[(Ok, "a"), (Info, "b"), (Warn, "c")]).exit_code(),
        0
    );
    assert_eq!(report(&[]).exit_code(), 0);
    assert_eq!(report(&[(Ok, "a"), (Fail, "b")]).exit_code(), 1);
    assert_eq!(report(&[(Fail, "a"), (Ok, "b")]).exit_code(), 1);
    assert_eq!(report(&[(Warn, "a")]).blockers(), 0);
    assert_eq!(
        report(&[(Fail, "a"), (Fail, "b"), (Warn, "c")]).blockers(),
        2
    );
    assert_eq!(
        report(&[(Fail, "a"), (Warn, "b"), (Warn, "c")]).warnings(),
        2
    );

    // The report maps onto the contract's objects field for field.
    let w = World::new();
    let full = w.run_all();
    let api: DoctorReport = full.to_api();
    assert_eq!(api.checks.len(), full.rows.len());
    assert_eq!(api.finished, full.finished);
    for (row, check) in full.rows.iter().zip(&api.checks) {
        assert_eq!(check.id, row.id);
        assert_eq!(check.group, row.group);
        assert_eq!(check.name, row.name);
        assert_eq!(check.status, row.status);
        assert_eq!(check.detail, row.detail);
        assert_eq!(check.fix.as_deref(), row.fix.as_ref().map(|f| f.id));
        assert_eq!(check.fix_root, row.fix.as_ref().is_some_and(|f| f.root));
        assert_eq!(check.fix_all, row.fix.as_ref().is_some_and(|f| f.all));
        assert_eq!(
            check.fix_by_hand,
            podstage_core::doctor::fix_by_hand(&row.id)
        );
    }
    let json = serde_json::to_string(&api).unwrap();
    let back: DoctorReport = serde_json::from_str(&json).unwrap();
    assert_eq!(back, api);
}

#[test]
fn test_a_crashing_check_is_a_failure_and_the_report_continues() {
    covers!("R-DOC-02");
    fn boom(_: &Env) -> Finding {
        panic!("a check with a bug");
    }
    fn fine(_: &Env) -> Finding {
        Finding::ok("fine")
    }
    let table = [
        Check {
            id: "boom",
            name: "boom",
            group: CheckGroup::Host,
            run: boom,
            fix: None,
            only: None,
        },
        Check {
            id: "fine",
            name: "fine",
            group: CheckGroup::Host,
            run: fine,
            fix: None,
            only: None,
        },
    ];
    let w = World::new();
    let progress = Lines::default();
    let report = doctor::run_checks_on(&w.ctx, &w.host, &table, &progress);
    assert_eq!(report.rows.len(), 2);
    assert_eq!(report.rows[0].status, CheckStatus::Fail);
    assert!(
        report.rows[0].detail.starts_with("check crashed"),
        "{}",
        report.rows[0].detail
    );
    assert!(
        !report.rows[0].detail.contains("bug"),
        "the panic text stays in the log"
    );
    assert_eq!(report.rows[1].status, CheckStatus::Ok);
    assert_eq!(report.exit_code(), 1);
    assert_eq!(progress.all().len(), 2, "one progress line per check");
}

#[test]
fn test_an_unknown_check_id_is_not_found() {
    covers!("F-DOC-01");
    let w = World::new();
    let err = doctor::run_on(&w.ctx, &w.host, "no-such-check").unwrap_err();
    assert_eq!(err.code, podstage_proto::Code::NotFound);
}

/// Every program the doctor may call, by program and first words: all of
/// them only ask. A run through anything else fails the read-only test.
const READ_ONLY: &[&[&str]] = &[
    &["podman", "--version"],
    &["podman", "ps", "-a"],
    &["podman", "container", "inspect"],
    &["podman", "image", "exists"],
    &["podman", "image", "inspect"],
    &["podman", "images", "--filter"],
    &["podman", "info", "--format"],
    &["pasta", "--version"],
    &["ip", "-V"],
    &["nsenter", "--version"],
    &["nvidia-ctk", "--version"],
    &["nvidia-smi", "--query-gpu=name,driver_version"],
    &["nvidia-smi", "--query-gpu=name,memory.total"],
    &["ss", "-Hltnp"],
    &["modinfo", "-n", "ntsync"],
    &["systemctl", "--user", "show"],
    &["systemctl", "show"],
    &["loginctl", "show-user"],
    &["firewall-cmd", "--state"],
    &["firewall-cmd", "--list-ports"],
    &["firewall-cmd", "--query-service=mdns"],
    &["id", "-un"],
];

#[test]
fn test_no_check_writes_or_starts_anything() {
    covers!("F-DOC-01");
    let w = World::new();
    // As much present as possible, so the checks reach their programs.
    w.bases(&[47989, 48989]);
    w.config(|c| c.web.lan = Some(true));
    let mut w = w;
    w.ctx.paths.gpu_vendor_override = Some("nvidia".into());
    w.system_file("/etc/ufw/ufw.conf", "ENABLED=yes\n");
    w.system_file("/sbin/ufw", "#!/bin/sh\n");
    w.system_file(udev::OLD_RULE, "# x\n");
    w.system_file(udev::SESSION_RULE, "# x\n");
    w.system_file(udev::MODULES_FILE, "cuse\n");
    w.home_file(
        ".local/share/Steam/steamapps/libraryfolders.vdf",
        "\"libraryfolders\"\n{\n}\n",
    );
    for line in [
        "podman --version",
        "pasta --version",
        "nvidia-ctk --version",
        "nvidia-smi --query-gpu=name,driver_version --format=csv,noheader",
        "modinfo -n ntsync",
        "firewall-cmd --state",
    ] {
        w.sim
            .on(line, world::ran(0, "podman version 5.3.1\nrunning\n"));
    }
    w.sim.on(
        "podman ps -a --filter name=^podstage-session- --filter name=^podstage-runtime$ --format json",
        world::ran(0, "[]"),
    );
    w.sim.on(
        "podman image exists localhost/podstage-session:latest",
        world::ran(1, ""),
    );
    w.sim.on(
        "podman images --filter label=io.podstage.image=localhost/podstage-session:latest --format json",
        world::ran(0, "[]"),
    );
    w.sim.on(
        "*",
        world::ran(
            0,
            "LoadState=loaded\nActiveState=active\nUnitFileState=enabled\nLinger=yes\n",
        ),
    );
    let before = snapshot(&w.root());
    let report = w.run_all();
    // Every check but the ones of another kind of host.
    let everywhere = CHECKS.iter().filter(|c| c.only.is_none()).count();
    assert_eq!(report.rows.len(), everywhere);
    assert_eq!(snapshot(&w.root()), before, "a check changed the tree");
    assert_eq!(
        w.sim.detached(),
        Vec::<String>::new(),
        "a check started a program detached"
    );

    let calls = w.sim.calls();
    assert!(
        calls.len() > 10,
        "the run reached few programs: {}",
        calls.len()
    );
    for call in calls {
        let words: Vec<String> = std::iter::once(&call.program)
            .chain(&call.args)
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let allowed = READ_ONLY.iter().any(|prefix| {
            words.len() >= prefix.len() && words.iter().zip(prefix.iter()).all(|(w, p)| w == p)
        });
        assert!(allowed, "a check ran {}", call.display());
        assert!(call.stdin.is_none());
    }
}

#[test]
fn test_a_silent_program_never_reads_as_fine() {
    covers!("F-DOC-01", "F-DOC-02");
    let mut w = World::new();
    w.bases(&[47989]);
    w.config(|c| c.web.lan = Some(true));
    w.ctx.paths.gpu_vendor_override = Some("nvidia".into());
    w.sim.silent();
    for check in CHECKS {
        w.sim.clear();
        let row = w.row(check.id);
        let calls = w.sim.calls();
        assert!(
            calls.len() <= CHECK_CALLS_MAX,
            "{} calls {} programs",
            check.id,
            calls.len()
        );
        let waits: std::time::Duration = calls.iter().map(|c| c.timeout).sum();
        assert!(
            waits <= doctor::CHECK_BOUND,
            "{} may wait {waits:?} for silent programs",
            check.id
        );
        for call in &calls {
            assert!(
                call.timeout <= CALL_TIMEOUT_MAX,
                "{} waits {:?} for {}",
                check.id,
                call.timeout,
                call.display()
            );
        }
        if !calls.is_empty() {
            assert_ne!(
                row.status,
                CheckStatus::Ok,
                "{} reads silence as fine: {}",
                check.id,
                row.detail
            );
            assert!(
                row.detail.contains("no answer") || row.detail.starts_with("could not look"),
                "{} does not say the program was silent: {}",
                check.id,
                row.detail
            );
        }
    }
}

#[test]
fn test_a_check_that_is_answered_once_and_then_silent_stays_bounded() {
    covers!("F-DOC-01");
    let w = World::new();
    w.sim.silent();
    // `image` asks whether the image exists, then for its labels: the first
    // answer comes, the second never does.
    w.sim.on_once(
        "podman image exists localhost/podstage-session:latest",
        world::ran(0, ""),
    );
    let row = w.row("image");
    let calls = w.sim.calls();
    assert!(calls.len() >= 2, "only {} call(s)", calls.len());
    assert!(calls.len() <= CHECK_CALLS_MAX);
    let waits: std::time::Duration = calls.iter().map(|c| c.timeout).sum();
    assert!(waits <= doctor::CHECK_BOUND, "{waits:?}");
    assert_ne!(row.status, CheckStatus::Ok);
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
}

#[test]
fn test_details_name_neither_the_user_nor_a_home_path() {
    covers!("F-DOC-01");
    let mut w = World::new();
    // The home is written through a link: its two spellings differ.
    let real = w.home();
    let alias = w.root().join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    w.ctx.paths.home = Some(alias.clone());
    w.bases(&[47989]);
    w.config(|c| c.web.lan = Some(true));
    w.ctx.paths.gpu_vendor_override = Some("amd".into());
    w.home_file(
        ".local/share/Steam/steamapps/libraryfolders.vdf",
        "\"libraryfolders\"\n{\n}\n",
    );
    // A launcher on a mounted drive, below a folder named like the login.
    let gone = w.root().join(format!("mnt/{}/bin/launcher", world::USER));
    w.root_file(
        "autostart/podstage.desktop",
        &format!("[Desktop Entry]\nExec={}\n", gone.display()),
    );
    // The rule for this user with a line of a person in the older one.
    w.system_file(udev::SESSION_RULE, &udev::rule(DEVICE_GID));
    w.system_file(udev::MODULES_FILE, udev::modules());
    w.system_file(
        udev::OLD_RULE,
        &format!("KERNEL==\"uinput\", OWNER=\"{}\"\n", world::USER),
    );
    // A game whose target is missing, written in the home's spelling.
    let mut config = std::fs::read_to_string(w.ctx.paths.config_file()).unwrap();
    config.push_str(&format!(
        "[[game]]\nid = \"demo-racer\"\nname = \"Demo Racer\"\nkind = \"proton\"\n\
         target = \"{}/Games/racer.exe\"\ncompat_tool = \"proton_experimental\"\nprefix_mode = \"shared\"\n",
        alias.display()
    ));
    std::fs::write(w.ctx.paths.config_file(), config).unwrap();
    w.sim.on("*", world::ran(0, "x"));
    let info = podstage_testkit::fake_podman::info().to_string();
    w.sim.on("podman info --format json", world::ran(0, &info));
    let spellings = [
        alias.to_string_lossy().into_owned(),
        real.to_string_lossy().into_owned(),
    ];
    let mut shown = 0;
    let rule = udev::rule(DEVICE_GID);
    for row in w.run_all().rows {
        // The device-name patterns of the rule lines: the quoted matches
        // with a `*`.
        let matches: Vec<&str> = rule
            .split('"')
            .filter(|part| part.len() > 3 && part.contains('*'))
            .collect();
        assert_eq!(matches.len(), 5, "{matches:?}");
        for text in spellings
            .iter()
            .map(String::as_str)
            .chain([world::USER, "sandbox/"])
            .chain(matches.iter().map(|m| m.trim_matches('*')))
        {
            assert!(!row.detail.contains(text), "{}: {}", row.id, row.detail);
        }
        shown += usize::from(row.detail.contains('~'));
    }
    assert!(shown > 0, "no row showed a path");
    let rows = w.run_all().rows;
    let detail = |id: &str| rows.iter().find(|r| r.id == id).unwrap().detail.clone();
    assert!(
        detail("udev-rules").contains("1 line(s) in it are not podstage's"),
        "{}",
        detail("udev-rules")
    );
    assert_eq!(
        detail("non-steam-games"),
        "stream-a/demo-racer: target missing (~/Games/racer.exe)"
    );
    let entries = w.row("desktop-entries");
    assert!(entries.detail.contains("<user>"), "{}", entries.detail);

    // The login cannot be read: a path outside the home is its last
    // component only.
    w.sim.on("id -un", podstage_core::run::Outcome::NoAnswer);
    let entries = w.row("desktop-entries");
    assert_eq!(
        entries.detail, "autostart starts launcher, which is gone",
        "{}",
        entries.detail
    );
    let report = w.run_all();
    for row in &report.rows {
        assert!(
            !row.detail.contains(&spellings[0]) && !row.detail.contains(&spellings[1]),
            "{}",
            row.detail
        );
    }
}
