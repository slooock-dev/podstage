//! The unit and the desktop entries have one lock: a settings patch of
//! login start, the unit's install and the desktop refresh wait for a
//! takeover or a sync that holds it.

use std::fs;
use std::thread;
use std::time::Duration;

use podstage_core::doctor::{DESKTOP_REFRESH, UNIT_INSTALL};
use podstage_core::locks;
use podstage_core::ops::settings::{self, SettingsPatch};
use podstage_core::run::{Caller, Ctx};
use podstage_core::setup::{self, Install, desktop, fix, uninstall, unit};
use podstage_proto::api::{CheckStatus, LoginStart, UninstallRequest};
use podstage_testkit::{World, covers};

use super::uninstall::{installed, no_firewall};
use super::{Quiet, ctx, host, report, row};

fn world() -> World {
    let w = World::new();
    w.run().on("systemctl", ["--user"]).ok("");
    w.run().on("update-desktop-database", [""; 0]).ok("");
    w.run().on("id", ["-un"]).ok("player\n");
    w
}

/// Runs `writer` while the lock of the unit and the entries is held:
/// `untouched` stays true until the holder lets go, then the writer ran.
fn waits(ctx: &Ctx, name: &str, untouched: impl Fn() -> bool, writer: impl FnOnce() + Send) {
    let lock = ctx.paths.data_dir.join("runtime/setup-files.lock");
    let held = locks::file_lock(&lock, Duration::from_secs(1)).unwrap();
    assert!(untouched(), "{name}: written before the run");
    thread::scope(|scope| {
        let running = scope.spawn(writer);
        // Under load a writer that ignores the lock may pass here; it
        // never fails a writer that takes it.
        thread::sleep(Duration::from_millis(300));
        assert!(!running.is_finished(), "{name} ran past the lock");
        assert!(untouched(), "{name} wrote under the holder");
        drop(held);
        running.join().unwrap();
    });
    assert!(!untouched(), "{name} wrote nothing");
}

fn no_unit(ctx: &Ctx) -> impl Fn() -> bool {
    let path = unit::path(&ctx.paths).unwrap();
    move || !path.exists()
}

/// An autostart entry of this install: a refresh retires it into the
/// unit's tray mark, so it writes the unit.
fn autostart_entry(ctx: &Ctx) {
    let entry = desktop::autostart_path(&ctx.paths).unwrap();
    let launcher = ctx.paths.appimage.clone().unwrap();
    fs::create_dir_all(entry.parent().unwrap()).unwrap();
    fs::write(
        &entry,
        format!(
            "[Desktop Entry]\nType=Application\nExec=\"{}\"\n",
            launcher.display()
        ),
    )
    .unwrap();
}

#[test]
fn test_a_login_start_patch_waits_for_the_files_lock() {
    covers!("F-SET-05");
    let w = world();
    let ctx = ctx(&w);
    let mut patch = SettingsPatch::default();
    patch.app.login_start = Some(LoginStart::Tray);
    waits(&ctx, "settings.patch", no_unit(&ctx), || {
        settings::patch(&ctx, Caller::Local, patch).unwrap();
    });
}

#[test]
fn test_the_unit_install_waits_for_the_files_lock() {
    covers!("F-SET-04");
    let w = world();
    let ctx = ctx(&w);
    let rows = report(vec![row("unit", UNIT_INSTALL, CheckStatus::Warn)]);
    waits(&ctx, "unit.install", no_unit(&ctx), || {
        let all = fix::all_of(&ctx, &host(&w), Caller::Local, &rows).unwrap();
        assert_eq!(all.done, ["unit"]);
    });
}

#[test]
fn test_the_desktop_refresh_waits_for_the_files_lock() {
    covers!("F-SET-04", "F-SET-05");
    let w = world();
    let ctx = ctx(&w);
    autostart_entry(&ctx);
    let rows = report(vec![row(
        "desktop-entries",
        DESKTOP_REFRESH,
        CheckStatus::Warn,
    )]);
    waits(&ctx, "desktop.refresh", no_unit(&ctx), || {
        let all = fix::all_of(&ctx, &host(&w), Caller::Local, &rows).unwrap();
        assert_eq!(all.done, ["desktop-entries"]);
    });
}

/// `podstage setup` and `podstage desktop refresh` write through these.
#[test]
fn test_the_entry_points_of_the_cli_wait_for_the_files_lock() {
    covers!("F-SET-04", "F-SET-05");
    let w = world();
    let c = ctx(&w);
    waits(&c, "setup::install_unit", no_unit(&c), || {
        setup::install_unit(&c).unwrap();
    });
    let w = world();
    let c = ctx(&w);
    autostart_entry(&c);
    waits(&c, "setup::refresh_entries", no_unit(&c), || {
        setup::refresh_entries(&c, &Install::of(&c.paths)).unwrap();
    });
}

#[test]
fn test_a_menu_entry_patch_waits_for_the_files_lock() {
    covers!("F-SET-05");
    let w = world();
    let ctx = ctx(&w);
    desktop::menu_entry(&ctx, true).unwrap();
    let path = desktop::menu_path(&ctx.paths).unwrap();
    let mut patch = SettingsPatch::default();
    patch.app.menu_entry = Some(false);
    waits(
        &ctx,
        "settings.patch",
        || path.exists(),
        || {
            settings::patch(&ctx, Caller::Local, patch).unwrap();
        },
    );
}

#[test]
fn test_the_marks_of_a_service_start_wait_for_the_files_lock() {
    covers!("F-SET-05");
    let w = world();
    let ctx = ctx(&w);
    desktop::menu_entry(&ctx, true).unwrap();
    let mark = desktop::symbolic_icon_path(&ctx.paths).unwrap();
    fs::remove_file(&mark).unwrap();
    waits(
        &ctx,
        "desktop.refresh_marks",
        || !mark.exists(),
        || {
            desktop::refresh_marks(&ctx).unwrap();
        },
    );
}

#[test]
fn test_the_appimage_move_waits_for_the_files_lock() {
    covers!("F-SET-08");
    let w = world();
    let ctx = ctx(&w);
    let source = ctx.paths.appimage.clone().unwrap();
    waits(
        &ctx,
        "appimage.move",
        || source.exists(),
        || {
            desktop::move_appimage(&ctx).unwrap();
        },
    );
}

#[test]
fn test_the_uninstall_waits_for_the_files_lock() {
    covers!("F-SET-07");
    let w = World::new();
    w.run().podman();
    no_firewall(&w);
    let ctx = ctx(&w);
    installed(&w, &ctx);
    let path = unit::path(&ctx.paths).unwrap();
    waits(
        &ctx,
        "uninstall",
        || path.exists(),
        || {
            uninstall::run(&ctx, &host(&w), &UninstallRequest::default(), &Quiet).unwrap();
        },
    );
}
