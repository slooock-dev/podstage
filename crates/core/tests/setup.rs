//! Setup and uninstall: the owner rule and its staging, the fixes and the
//! one root line, the user unit, the desktop entries and the AppImage, the
//! uninstall and the update check. The checks themselves are the doctor's
//! (`doctor.rs`); here they are rows a test writes or a doctor run over a
//! temp tree.
//!
//! No real program runs: the testkit's runner answers, and every program
//! nobody declared fails the test. The system's files are a temp tree
//! (`host/` below the world's root).

#[path = "setup/autostart.rs"]
mod autostart;
#[path = "setup/browser.rs"]
mod browser;
#[path = "setup/desktop.rs"]
mod desktop;
#[path = "setup/fix.rs"]
mod fix;
#[path = "setup/guard.rs"]
mod guard;
#[path = "setup/handoff.rs"]
mod handoff;
#[path = "setup/locking.rs"]
mod locking;
#[path = "setup/menu.rs"]
mod menu;
#[path = "setup/options.rs"]
mod options;
#[path = "setup/pending.rs"]
mod pending;
#[path = "setup/release.rs"]
mod release;
#[path = "setup/running.rs"]
mod running;
#[path = "setup/saves_pending.rs"]
mod saves_pending;
#[path = "setup/selfupdate/mod.rs"]
mod selfupdate;
#[path = "setup/settings.rs"]
mod settings;
#[path = "setup/stops.rs"]
mod stops;
#[path = "setup/udev.rs"]
mod udev;
#[path = "setup/uninstall.rs"]
mod uninstall;
#[path = "setup/uninstall_head.rs"]
mod uninstall_head;
#[path = "setup/unit.rs"]
mod unit;
#[path = "setup/unread.rs"]
mod unread;
#[path = "setup/update.rs"]
mod update;

use std::fs;
use std::path::{Path, PathBuf};

use podstage_core::doctor::{Fix, Host, Report, Row};
use podstage_core::run::{Caller, Ctx};
use podstage_proto::Sid;
use podstage_proto::api::{CheckGroup, CheckStatus, SidList};
use podstage_testkit::World;

pub use podstage_testkit::{Quiet, device};

/// The system's files of `w`: `host/` below its root.
pub fn host(w: &World) -> Host {
    Host::under(&w.root().join("host"))
}

/// Writes `text` at the absolute system path `abs` below `host`.
pub fn system_file(w: &World, abs: &str, text: &str) -> PathBuf {
    let path = host(w).path(abs);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    path
}

/// The AppImage this world's program runs from, created as a file.
pub fn appimage(w: &World) -> PathBuf {
    let path = w.root().join(format!(
        "home/Downloads/podstage-{}-x86_64.AppImage",
        env!("CARGO_PKG_VERSION")
    ));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"appimage bytes").unwrap();
    path
}

/// The world's context with a program that runs from [`appimage`].
pub fn ctx(w: &World) -> Ctx {
    let mut ctx = w.ctx();
    ctx.paths.appimage = Some(appimage(w));
    ctx.paths.exe = Some(w.root().join("mount/usr/bin/podstage"));
    ctx
}

/// The group podman maps for this user, which the udev rule names.
pub fn group(w: &World) {
    w.run()
        .on("podman", ["info", "--format", "json"])
        .ok(&podstage_testkit::fake_podman::info().to_string());
}

/// `sandbox_ids` of a person who confirmed both sandboxes of the tests.
pub fn confirmed() -> Option<SidList> {
    ids(&["stream-a", "stream-b"])
}

pub fn ids(names: &[&str]) -> Option<SidList> {
    let ids = names.iter().map(|n| Sid::parse(n).unwrap()).collect();
    Some(SidList(ids))
}

pub fn row(id: &str, fix: Fix, status: CheckStatus) -> Row {
    Row {
        id: id.to_owned(),
        group: CheckGroup::Host,
        name: id.to_owned(),
        status,
        detail: String::new(),
        fix: Some(fix),
    }
}

pub fn report(rows: Vec<Row>) -> Report {
    Report { rows, finished: 0 }
}

/// Every call so far as one line each.
pub fn lines(w: &World) -> Vec<String> {
    w.run().calls().iter().map(|c| c.display()).collect()
}

/// The autostart entry 0.10 wrote for its `window` login start: a plain
/// `Exec=` of this install's launcher, and the icon it shows. Nothing of
/// this program writes one any more; an install may still hold it.
pub fn old_window_entry(ctx: &Ctx) -> PathBuf {
    let path = podstage_core::setup::desktop::autostart_path(&ctx.paths).unwrap();
    let launcher = ctx.paths.appimage.clone().unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        format!(
            "[Desktop Entry]\nType=Application\nName=podstage\nExec=\"{}\"\nIcon=podstage\n",
            launcher.display()
        ),
    )
    .unwrap();
    let icon = podstage_core::setup::desktop::icon_path(&ctx.paths).unwrap();
    fs::create_dir_all(icon.parent().unwrap()).unwrap();
    if !icon.exists() {
        fs::write(&icon, "<svg/>").unwrap();
    }
    path
}

pub fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Programs that would raise privileges, and root steps that must only
/// ever appear in a returned line.
const ELEVATING: [&str; 6] = ["pkexec", "sudo", "su", "doas", "run0", "machinectl"];
const ROOT_STEPS: [&str; 6] = ["udevadm", "modprobe", "install", "ufw", "rm", "tee"];

/// Only `elevate::run` runs `pkexec` (`elevate.rs`); every other function
/// of setup, the staging of its lines included, runs none of these.
#[test]
fn test_nothing_but_elevate_runs_pkexec_or_sudo() {
    use podstage_core::doctor::{
        DESKTOP_REFRESH, FIREWALL_OPEN, LINGER_ENABLE, NTSYNC_LOAD, UDEV_INSTALL, UNIT_INSTALL,
    };
    use podstage_core::ops;
    use podstage_core::setup::{Install, desktop, fix, udev, uninstall, unit, update};
    use podstage_proto::api::{
        AppliedRequest, CheckStatus::Warn, FixQuery, FixRequest, LoginStart, UninstallRequest,
    };
    podstage_testkit::covers!("R-SET-01");

    let w = World::new();
    w.config(
        "schema = 1\n\n[web]\nlan = true\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n",
    );
    w.sandbox("stream-a");
    group(&w);
    // Every program a function of setup may ask answers something.
    w.run().on("firewall-cmd", ["--state"]).ok("running\n");
    w.run().on("firewall-cmd", [""; 0]).ok("no\n");
    w.run().on("systemctl", [""; 0]).ok("");
    w.run().on("loginctl", [""; 0]).ok("Linger=no\n");
    w.run().on("update-desktop-database", [""; 0]).ok("");
    w.run().on("systemd-run", [""; 0]).ok("");
    w.run().on("curl", [""; 0]).ok(r#"{"tag_name":"v0.10.5"}"#);
    w.run()
        .on("podman", ["--version"])
        .ok("podman version 5.0.0\n");
    w.run().podman();
    for program in ["pasta", "nvidia-ctk", "nvidia-smi", "modinfo"] {
        w.run().on(program, [""; 0]).not_found();
    }
    w.run().on("ip", ["-V"]).not_found();
    w.run().on("nsenter", ["--version"]).not_found();
    let ctx = ctx(&w);
    let host = host(&w);
    let local = Caller::Local;

    udev::stage(&ctx, &host).unwrap();
    podstage_core::setup::install_unit(&ctx).unwrap();
    unit::sync(&ctx).unwrap();
    for mode in [LoginStart::Tray, LoginStart::Off] {
        desktop::autostart(&ctx, mode).unwrap();
    }
    desktop::menu_entry(&ctx, true).unwrap();
    podstage_core::setup::refresh_entries(&ctx, &Install::of(&ctx.paths)).unwrap();
    desktop::move_appimage(&ctx).unwrap();
    let rows = report(vec![
        row("udev-rules", UDEV_INSTALL, Warn),
        row("stream-firewall", FIREWALL_OPEN, Warn),
        row("web-firewall", FIREWALL_OPEN, Warn),
        row("mdns-firewall", FIREWALL_OPEN, Warn),
        row("ntsync", NTSYNC_LOAD, Warn),
        row("unit", UNIT_INSTALL, Warn),
        row("linger", LINGER_ENABLE, Warn),
        row("desktop-entries", DESKTOP_REFRESH, Warn),
    ]);
    let all = fix::all_of(&ctx, &host, local.clone(), &rows).unwrap();
    assert!(all.root_shell.is_some());
    let staged = fix::staged_of(&ctx, &host, &rows).unwrap();
    assert_eq!(Some(staged.line()), all.root_shell.as_deref());
    fix::setup_plan(&ctx, &host, &rows).unwrap();
    fix::all(&ctx, &host, local.clone(), &Quiet).unwrap();
    for check in [
        "udev-rules",
        "stream-firewall",
        "ntsync",
        "discovery",
        "linger",
        "unit",
    ] {
        // A check that is fine on this tree has nothing to fix; that is
        // an answer too.
        let _ = fix::plan(&ctx, &host, check);
        let _ = fix::run(&ctx, &host, local.clone(), check, &Quiet);
    }
    fix::applied(
        &ctx,
        &host,
        &AppliedRequest {
            check: None,
            output: Some(String::new()),
        },
    )
    .unwrap();
    let shared = UninstallRequest {
        sandboxes: false,
        shared: true,
        sandbox_ids: confirmed(),
    };
    uninstall::inventory(&ctx, &host, &shared)
        .unwrap()
        .root_steps();
    let _ = uninstall::staged(&ctx, &host, &shared);
    uninstall::run(&ctx, &host, &UninstallRequest::default(), &Quiet).unwrap();
    let _ = update::check(&ctx);

    // The service's way in, on this machine's files: only what each asks
    // of the fake runner is looked at.
    let _ = ops::setup::fix_plan(
        &ctx,
        local.clone(),
        FixQuery {
            check: "ntsync".into(),
        },
    );
    let _ = ops::setup::fix(
        &ctx,
        local.clone(),
        FixRequest {
            check: "linger".into(),
        },
        &Quiet,
    );
    let _ = ops::setup::applied(
        &ctx,
        local.clone(),
        AppliedRequest {
            check: None,
            output: Some(String::new()),
        },
    );
    let _ = ops::setup::plan(&ctx, local.clone(), &Quiet);
    let _ = ops::setup::fix_all(&ctx, local.clone(), &Quiet);
    let _ = ops::setup::build_image(&ctx, local.clone(), &Quiet);
    let _ = ops::setup::prune_images(&ctx, local.clone());
    for patch in [("lan", true), ("login_start", true), ("menu_entry", false)] {
        let mut change = ops::settings::SettingsPatch::default();
        match patch {
            ("lan", on) => change.web.lan = Some(on),
            ("login_start", _) => change.app.login_start = Some(LoginStart::Tray),
            (_, on) => change.app.menu_entry = Some(on),
        }
        let _ = ops::settings::patch(&ctx, local.clone(), change);
    }
    let _ = ops::settings::appimage_place(&ctx, local.clone(), &Quiet);
    let _ = ops::setup::uninstall_inventory(&ctx, local.clone(), UninstallRequest::default());
    let _ = ops::setup::uninstall(&ctx, local.clone(), UninstallRequest::default());
    let _ = ops::setup::update(&ctx, local.clone());

    let calls = w.run().calls();
    assert!(calls.len() > 20, "{} calls", calls.len());
    for call in calls {
        let program = Path::new(&call.program)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(!ELEVATING.contains(&program.as_str()), "{}", call.display());
        assert!(
            !ROOT_STEPS.contains(&program.as_str()),
            "{}",
            call.display()
        );
        if program == "sh" || program == "bash" {
            panic!("a shell ran: {}", call.display());
        }
        if program == "firewall-cmd" {
            assert!(
                !call.args.iter().any(|a| {
                    let a = a.to_string_lossy();
                    a.starts_with("--permanent") || a.starts_with("--add") || a == "--reload"
                }),
                "{}",
                call.display()
            );
        }
        if program == "systemctl" {
            // Only the user manager, and never a system unit.
            assert!(
                call.args.first().is_some_and(|a| a == "--user")
                    || call.args.first().is_some_and(|a| a == "show"),
                "{}",
                call.display()
            );
        }
        if program == "systemd-run" {
            assert!(
                call.args.first().is_some_and(|a| a == "--user"),
                "{}",
                call.display()
            );
        }
    }
}
