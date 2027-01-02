//! The web checks: the port, the unit, linger and discovery, all quiet
//! while LAN access is off.

use std::fs;

use podstage_core::run::Outcome;
use podstage_core::setup;
use podstage_proto::api::CheckStatus::{Info, Ok, Warn};
use podstage_testkit::covers;

use super::world::{World, failed, ran};

const UNIT: &str =
    "systemctl --user show podstage.service --property=LoadState,ActiveState,UnitFileState";
const AVAHI: &str = "systemctl show avahi-daemon.service --property=LoadState,ActiveState";

fn unit(load: &str, active: &str, file: &str) -> Outcome {
    ran(
        0,
        &format!("LoadState={load}\nActiveState={active}\nUnitFileState={file}\n"),
    )
}

fn lan(w: &World, port: u16) {
    w.config(|c| {
        c.web.lan = Some(true);
        c.web.port = port;
    });
}

#[test]
fn test_web_checks_are_quiet_while_lan_access_is_off() {
    covers!("F-DOC-08");
    let w = World::new();
    for (lan, text) in [
        (None, "LAN access is not decided"),
        (Some(false), "LAN access is off"),
    ] {
        w.config(|c| c.web.lan = lan);
        for id in ["web-port", "web-firewall", "linger", "discovery"] {
            let row = w.row(id);
            assert_eq!(row.status, Info, "{id}");
            assert_eq!(row.detail, text, "{id}");
            assert!(row.fix.is_none());
        }
    }
    assert!(
        w.sim.calls().is_empty(),
        "a check that is off asked a program"
    );
}

#[test]
fn test_web_port_free_held_and_held_by_the_unit() {
    covers!("F-DOC-08");
    let w = World::new();
    // The default port: the world's table answers, no socket is bound.
    let port = 47800;
    lan(&w, port);
    let row = w.row("web-port");
    assert_eq!((row.status, row.detail), (Ok, format!("{port}/tcp free")));

    w.hold(port);
    // Held, and the unit is not what holds it.
    w.sim.on(UNIT, unit("loaded", "inactive", "enabled"));
    let row = w.row("web-port");
    assert_eq!(row.status, Warn);
    assert!(
        row.detail.starts_with(&format!(
            "{port}/tcp is in use by a program other than podstage.service"
        )),
        "{}",
        row.detail
    );
    // Held by the running unit: that is the service itself.
    w.sim.on(UNIT, unit("loaded", "active", "enabled"));
    let row = w.row("web-port");
    assert_eq!(
        (row.status, row.detail),
        (Ok, format!("{port}/tcp held by podstage.service"))
    );
    // The unit that does not answer decides nothing.
    w.sim.on(UNIT, Outcome::NoAnswer);
    let row = w.row("web-port");
    assert_eq!(row.status, Warn);
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
}

#[test]
fn test_unit_installed_enabled_and_running() {
    covers!("F-DOC-08");
    let w = World::new();
    // LAN off: the unit is optional, the app starts it on demand.
    w.sim.on(UNIT, unit("not-found", "inactive", ""));
    let row = w.row("unit");
    assert_eq!(row.status, Info);
    assert_eq!(row.fix.unwrap().id, "unit.install");
    w.sim.on(UNIT, unit("loaded", "inactive", "disabled"));
    let row = w.row("unit");
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Ok, "podstage.service is installed, starts on demand")
    );
    assert!(row.fix.is_none());

    // LAN on: it must start at login and run.
    lan(&w, 47800);
    let row = w.row("unit");
    assert_eq!(row.status, Warn);
    assert!(row.detail.contains("not enabled"), "{}", row.detail);
    let fix = row.fix.unwrap();
    assert_eq!(fix.id, "unit.install");
    assert!(!fix.root && fix.all);
    w.sim.on(UNIT, unit("loaded", "inactive", "enabled"));
    let row = w.row("unit");
    assert_eq!(row.status, Warn);
    assert!(row.detail.contains("not running"), "{}", row.detail);
    w.sim.on(UNIT, unit("loaded", "active", "enabled"));
    let row = w.row("unit");
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Ok, "podstage.service is enabled and running")
    );
    w.sim.on(UNIT, unit("not-found", "inactive", ""));
    assert_eq!(w.row("unit").status, Warn);
    w.sim.on(UNIT, failed(1, "Failed to connect to bus"));
    let row = w.row("unit");
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
}

#[test]
fn test_unit_with_other_text_offers_the_fix() {
    covers!("F-SVC-02");
    let mut w = World::new();
    let launcher = w.home().join("Applications/podstage.AppImage");
    w.home_file("Applications/podstage.AppImage", "");
    w.ctx.paths.exe = Some(launcher.clone());
    w.sim.on(UNIT, unit("loaded", "inactive", "disabled"));
    let path = setup::unit::path(&w.ctx.paths).unwrap();
    let current = setup::unit::text(&w.ctx.paths, &launcher, false).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    // A unit of this install with the text of an older build.
    fs::write(&path, current.replace("KillMode=mixed\n", "")).unwrap();
    let row = w.row("unit");
    assert_eq!(row.status, Warn, "{}", row.detail);
    assert!(row.detail.contains("older text"), "{}", row.detail);
    assert_eq!(row.fix.unwrap().id, "unit.install");
    // The text this build writes: nothing to fix.
    fs::write(&path, &current).unwrap();
    let row = w.row("unit");
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Ok, "podstage.service is installed, starts on demand")
    );
    assert!(row.fix.is_none());
}

#[test]
fn test_unit_name_carries_the_instance() {
    covers!("F-DOC-08");
    let mut w = World::new();
    w.ctx.paths.instance = "dev".into();
    w.sim.on(
        "systemctl --user show podstage-dev.service --property=LoadState,ActiveState,UnitFileState",
        unit("loaded", "inactive", "disabled"),
    );
    assert_eq!(
        w.row("unit").detail,
        "podstage-dev.service is installed, starts on demand"
    );
}

#[test]
fn test_linger_keeps_the_service_after_logout() {
    covers!("F-DOC-08");
    let w = World::new();
    lan(&w, 47800);
    let uid = rustix::process::getuid().as_raw();
    let ask = format!("loginctl show-user {uid} --property=Linger");
    w.sim.on(&ask, ran(0, "Linger=yes\n"));
    let row = w.row("linger");
    assert_eq!(row.status, Ok);
    w.sim.on(&ask, ran(0, "Linger=no\n"));
    let row = w.row("linger");
    assert_eq!(row.status, Warn);
    assert!(row.detail.starts_with("linger off"), "{}", row.detail);
    let fix = row.fix.unwrap();
    assert_eq!(fix.id, "linger.enable");
    assert!(!fix.root);
    w.sim.on(&ask, failed(1, "User has no sessions"));
    let row = w.row("linger");
    assert_eq!(
        row.status, Info,
        "a state loginctl cannot report is informational"
    );
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
    w.sim.on(&ask, Outcome::NoAnswer);
    assert!(w.row("linger").detail.starts_with("could not look"));
}

#[test]
fn test_discovery_works_with_and_without_avahi() {
    covers!("F-DOC-08");
    let w = World::new();
    lan(&w, 47800);
    // No avahi unit: the service answers itself, nothing is to be done.
    w.sim
        .on(AVAHI, ran(0, "LoadState=not-found\nActiveState=inactive\n"));
    let row = w.row("discovery");
    assert_eq!(row.status, Ok);
    assert_eq!(
        row.detail,
        "avahi is not installed, the podstage service answers mDNS queries itself"
    );
    assert!(row.fix.is_none());
    // Installed but stopped: the same, and it can be switched on.
    w.sim
        .on(AVAHI, ran(0, "LoadState=loaded\nActiveState=inactive\n"));
    let row = w.row("discovery");
    assert_eq!(row.status, Info);
    assert!(row.detail.contains("not running"), "{}", row.detail);
    let fix = row.fix.unwrap();
    assert_eq!((fix.id, fix.root), ("avahi.enable", true));
    w.sim
        .on(AVAHI, ran(0, "LoadState=loaded\nActiveState=active\n"));
    assert_eq!(w.row("discovery").status, Ok);
    w.sim.on(AVAHI, Outcome::NoAnswer);
    assert!(w.row("discovery").detail.starts_with("could not look"));
}
