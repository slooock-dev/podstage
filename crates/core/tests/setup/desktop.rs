//! Login start, the menu entry, the refresh of moved launchers, the
//! AppImage placement and how the doctor tells this install from another.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use podstage_core::doctor;
use podstage_core::run::Outcome;
use podstage_core::setup::clientpkg::{Packages, Source};
use podstage_core::setup::{Install, Starts, desktop, unit};
use podstage_proto::Code;
use podstage_proto::api::{
    AppImageState, CheckStatus, LoginStart, PlaceLeft, UninstallKey, UninstallState, UninstallWhy,
};
use podstage_testkit::{World, covers};

use super::{ctx, host, lines, read};

fn systemctl_ok(w: &World) {
    w.run().on("systemctl", ["--user"]).ok("");
}

#[test]
fn test_login_start_modes() {
    covers!("F-SET-08", "F-SVC-02");
    let w = World::new();
    systemctl_ok(&w);
    let ctx = ctx(&w);
    let autostart = desktop::autostart_path(&ctx.paths).unwrap();
    let launcher = ctx.paths.appimage.clone().unwrap();
    assert_eq!(desktop::login_start(&ctx).unwrap(), LoginStart::Off);
    assert!(launcher.is_file());

    desktop::autostart(&ctx, LoginStart::Tray).unwrap();
    assert_eq!(desktop::login_start(&ctx).unwrap(), LoginStart::Tray);
    assert!(!autostart.exists(), "tray is the enabled unit, no entry");
    assert!(unit::read(&ctx.paths).unwrap().unwrap().tray);
    assert_eq!(
        lines(&w).last().unwrap(),
        "systemctl --user enable --now podstage.service"
    );

    desktop::autostart(&ctx, LoginStart::Off).unwrap();
    assert_eq!(desktop::login_start(&ctx).unwrap(), LoginStart::Off);
    assert!(!autostart.exists());
    assert!(!unit::read(&ctx.paths).unwrap().unwrap().tray);
    assert_eq!(
        lines(&w).last().unwrap(),
        "systemctl --user disable podstage.service"
    );

    // An entry of another install is no login start of this one.
    fs::create_dir_all(autostart.parent().unwrap()).unwrap();
    let other = w.root().join("opt/podstage-other");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "").unwrap();
    fs::write(
        &autostart,
        format!("[Desktop Entry]\nExec=\"{}\"\n", other.display()),
    )
    .unwrap();
    assert_eq!(desktop::login_start(&ctx).unwrap(), LoginStart::Off);
}

#[test]
fn test_refresh_keeps_tray_and_swaps_launcher() {
    covers!("T-CLI-11", "F-SET-08");
    let w = World::new();
    w.run().on("update-desktop-database", [""; 0]).ok("");
    systemctl_ok(&w);
    let ctx = ctx(&w);
    let autostart = desktop::autostart_path(&ctx.paths).unwrap();
    let menu = desktop::menu_path(&ctx.paths).unwrap();
    let gone = w.root().join("old/podstage.AppImage");
    for (path, tail) in [(&autostart, " --tray"), (&menu, "")] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            format!(
                "[Desktop Entry]\nType=Application\nExec=\"{}\"{tail}\nIcon=podstage\n",
                gone.display()
            ),
        )
        .unwrap();
    }
    let install = Install::of(&ctx.paths);
    let rewritten = podstage_core::setup::refresh_entries(&ctx, &install).unwrap();
    assert_eq!(rewritten, [autostart.clone(), menu.clone()]);
    let launcher = ctx.paths.appimage.clone().unwrap();
    // The tray login start is kept, in the unit: the entry goes.
    assert!(!autostart.exists());
    assert!(unit::read(&ctx.paths).unwrap().unwrap().tray);
    assert_eq!(desktop::login_start(&ctx).unwrap(), LoginStart::Tray);
    assert!(read(&menu).contains(&format!("Exec=\"{}\" open\n", launcher.display())));
    assert!(!read(&menu).contains("--tray"));
    assert!(desktop::icon_path(&ctx.paths).unwrap().is_file());
    // Current entries stay as they are; absent ones stay absent.
    fs::remove_file(&menu).unwrap();
    assert!(
        podstage_core::setup::refresh_entries(&ctx, &install)
            .unwrap()
            .is_empty()
    );
    assert!(!menu.exists());
    assert_eq!(
        lines(&w)
            .iter()
            .filter(|l| l.starts_with("update-desktop-database"))
            .count(),
        1
    );
}

#[test]
fn test_login_start_window_loads_as_tray() {
    covers!("R-LOC-09");
    let w = World::new();
    systemctl_ok(&w);
    let ctx = ctx(&w);
    podstage_core::setup::install_unit(&ctx).unwrap();
    assert!(!unit::wanted(&ctx).unwrap());
    // The autostart entry 0.10 wrote for its window: there is no window to
    // start, so it reads as tray, and the unit is wanted for it.
    let autostart = super::old_window_entry(&ctx);
    assert_eq!(desktop::login_start(&ctx).unwrap(), LoginStart::Tray);
    assert!(unit::wanted(&ctx).unwrap());
    // `window` is no value of the contract any more: a patch naming it
    // does not decode, so no surface can ask for it.
    let refused = serde_json::from_str::<podstage_proto::api::AppSettingsPatch>(
        r#"{"login_start": "window"}"#,
    );
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(LoginStart::ALL, [LoginStart::Off, LoginStart::Tray]);
    // Choosing tray removes the entry and marks the unit.
    desktop::autostart(&ctx, LoginStart::Tray).unwrap();
    assert!(!autostart.exists());
    assert!(unit::read(&ctx.paths).unwrap().unwrap().tray);
    assert_eq!(desktop::login_start(&ctx).unwrap(), LoginStart::Tray);
}

#[test]
fn test_entries_run_open() {
    covers!("R-LOC-10");
    let w = World::new();
    w.run().on("update-desktop-database", [""; 0]).ok("");
    let ctx = ctx(&w);
    let launcher = ctx.paths.appimage.clone().unwrap();
    desktop::menu_entry(&ctx, true).unwrap();
    let menu = read(&desktop::menu_path(&ctx.paths).unwrap());
    assert!(
        menu.contains(&format!("\nExec=\"{}\" open\n", launcher.display())),
        "{menu}"
    );
    // An instance's entry sets the instance before the launcher.
    let mut dev = ctx.clone();
    dev.paths.instance = "dev".to_owned();
    desktop::menu_entry(&dev, true).unwrap();
    let text = read(&desktop::menu_path(&dev.paths).unwrap());
    assert!(
        text.contains(&format!(
            "\nExec=env PODSTAGE_INSTANCE=dev \"{}\" open\n",
            launcher.display()
        )),
        "{text}"
    );
}

#[test]
fn test_the_menu_entry_belongs_to_this_install() {
    covers!("F-SET-08");
    let w = World::new();
    w.run().on("update-desktop-database", [""; 0]).not_found();
    let ctx = ctx(&w);
    assert!(!desktop::menu_entry_on(&ctx));
    desktop::menu_entry(&ctx, true).unwrap();
    assert!(desktop::menu_entry_on(&ctx));
    let text = read(&desktop::menu_path(&ctx.paths).unwrap());
    assert!(
        text.starts_with("[Desktop Entry]\nType=Application\nName=podstage\n"),
        "{text}"
    );
    assert!(
        text.contains("\nIcon=podstage\n") && text.contains("\nCategories="),
        "{text}"
    );
    // Moved away under it: no longer this install's entry.
    let mut moved = ctx.clone();
    moved.paths.appimage = Some(w.root().join("elsewhere/podstage.AppImage"));
    assert!(!desktop::menu_entry_on(&moved));
    desktop::menu_entry(&ctx, false).unwrap();
    assert!(!desktop::menu_path(&ctx.paths).unwrap().exists());
}

#[test]
fn test_the_appimage_moves_once_and_repoints_unit_and_entries() {
    covers!("F-SET-08");
    let w = World::new();
    w.run().on("systemctl", ["--user"]).ok("");
    w.run().on("update-desktop-database", [""; 0]).ok("");
    let ctx = ctx(&w);
    let source = ctx.paths.appimage.clone().unwrap();
    assert_eq!(desktop::appimage_state(&ctx), AppImageState::Outside);
    podstage_core::setup::install_unit(&ctx).unwrap();
    super::old_window_entry(&ctx);
    desktop::menu_entry(&ctx, true).unwrap();

    let placed = desktop::move_appimage(&ctx).unwrap();
    let dest = w.root().join(format!(
        "home/Applications/podstage-{}-x86_64.AppImage",
        env!("CARGO_PKG_VERSION")
    ));
    assert_eq!(PathBuf::from(&placed.path), dest);
    assert!(placed.left.is_empty(), "{:?}", placed.left);
    assert!(!source.exists());
    assert_eq!(fs::read(&dest).unwrap(), b"appimage bytes");
    for text in [
        read(&unit::path(&ctx.paths).unwrap()),
        read(&desktop::autostart_path(&ctx.paths).unwrap()),
        read(&desktop::menu_path(&ctx.paths).unwrap()),
    ] {
        assert!(text.contains(dest.to_str().unwrap()), "{text}");
    }

    // From the new place it is placed; a retry has nothing to do.
    let mut after = ctx.clone();
    after.paths.appimage = Some(dest.clone());
    assert_eq!(desktop::appimage_state(&after), AppImageState::Placed);
    assert_eq!(
        desktop::move_appimage(&after).unwrap_err().code,
        Code::NothingToFix
    );
    // A file of the name with other bytes is refused, the same bytes are
    // the finished move.
    fs::write(&source, b"other bytes").unwrap();
    assert_eq!(
        desktop::move_appimage(&ctx).unwrap_err().code,
        Code::TargetExists
    );
    assert!(source.exists());
    fs::write(&source, b"appimage bytes").unwrap();
    let placed = desktop::move_appimage(&ctx).unwrap();
    assert!(placed.left.is_empty(), "{:?}", placed.left);
    assert!(!source.exists());
    // A step that cannot be finished is named, the move stands.
    fs::write(&source, b"appimage bytes").unwrap();
    fs::remove_file(&dest).unwrap();
    w.run()
        .on("systemctl", ["--user", "daemon-reload"])
        .once()
        .ran(1, "", "Failed to connect to bus");
    let placed = desktop::move_appimage(&ctx).unwrap();
    assert_eq!(placed.left, [PlaceLeft::Unit]);
    assert!(dest.is_file() && !source.exists());
    // Outside an AppImage there is nothing to move.
    let mut plain = ctx.clone();
    plain.paths.appimage = None;
    assert_eq!(desktop::appimage_state(&plain), AppImageState::None);
    assert_eq!(
        desktop::move_appimage(&plain).unwrap_err().code,
        Code::NotFound
    );
}

#[test]
fn test_the_client_package_follows_the_moved_appimage() {
    covers!("F-UPD-01", "F-SET-08");
    let w = World::new();
    systemctl_ok(&w);
    w.run().on("update-desktop-database", [""; 0]).ok("");
    let ctx = ctx(&w);
    let packages = Packages::default();
    let before = packages.locate(&ctx.paths).expect("the running AppImage");
    assert_eq!(before.source, Source::Running);
    let placed = desktop::move_appimage(&ctx).unwrap();
    // The same context: the service has not restarted.
    let after = packages.locate(&ctx.paths).expect("the moved AppImage");
    assert_eq!(after.source, Source::Running);
    assert_eq!(after.path, PathBuf::from(placed.path));
    assert_eq!(after.sha256, before.sha256);
}

#[test]
fn test_the_doctor_tells_another_install_from_a_gone_one() {
    covers!("F-SET-08");
    let w = World::new();
    w.run().on("id", ["-un"]).ok("player\n");
    w.run()
        .on("systemctl", ["--user", "show"])
        .ok("LoadState=loaded\nActiveState=inactive\nUnitFileState=disabled\n");
    let ctx = ctx(&w);
    let host = host(&w);
    let autostart = desktop::autostart_path(&ctx.paths).unwrap();
    fs::create_dir_all(autostart.parent().unwrap()).unwrap();
    let other = w.root().join("opt/podstage-other");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "").unwrap();
    let entry = |exec: &std::path::Path| format!("[Desktop Entry]\nExec=\"{}\"\n", exec.display());

    fs::write(&autostart, entry(&other)).unwrap();
    let row = doctor::run_on(&ctx, &host, "desktop-entries").unwrap();
    assert_eq!(row.status, CheckStatus::Info, "{}", row.detail);
    assert!(
        row.detail.contains("another podstage install"),
        "{}",
        row.detail
    );
    assert!(row.fix.is_none());
    assert_eq!(Install::of(&ctx.paths).starts(&other), Starts::Other);

    fs::write(&autostart, entry(&w.root().join("gone/podstage"))).unwrap();
    let row = doctor::run_on(&ctx, &host, "desktop-entries").unwrap();
    assert_eq!(row.status, CheckStatus::Warn, "{}", row.detail);
    assert!(row.fix.is_some());

    // An entry of this install: login start belongs to the unit now.
    fs::write(&autostart, entry(ctx.paths.appimage.as_ref().unwrap())).unwrap();
    let row = doctor::run_on(&ctx, &host, "desktop-entries").unwrap();
    assert_eq!(row.status, CheckStatus::Warn, "{}", row.detail);
    assert!(row.detail.contains("login start"), "{}", row.detail);
    fs::remove_file(&autostart).unwrap();
    let row = doctor::run_on(&ctx, &host, "desktop-entries").unwrap();
    assert_eq!(row.status, CheckStatus::Ok, "{}", row.detail);

    // The unit: another install is said as such and can be taken over;
    // a gone program is a warning.
    let path = unit::path(&ctx.paths).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, unit::text(&ctx.paths, &other, false).unwrap()).unwrap();
    let row = doctor::run_on(&ctx, &host, "unit").unwrap();
    assert_eq!(row.status, CheckStatus::Info, "{}", row.detail);
    assert!(
        row.detail.contains("another podstage install"),
        "{}",
        row.detail
    );
    assert!(row.fix.is_some());
    fs::write(
        &path,
        unit::text(&ctx.paths, &w.root().join("gone/podstage"), false).unwrap(),
    )
    .unwrap();
    let row = doctor::run_on(&ctx, &host, "unit").unwrap();
    assert_eq!(row.status, CheckStatus::Warn, "{}", row.detail);
    assert!(row.detail.contains("which is gone"), "{}", row.detail);
    fs::write(
        &path,
        unit::text(&ctx.paths, ctx.paths.appimage.as_ref().unwrap(), false).unwrap(),
    )
    .unwrap();
    let row = doctor::run_on(&ctx, &host, "unit").unwrap();
    assert_eq!(row.status, CheckStatus::Ok, "{}", row.detail);
}

#[test]
fn test_a_failed_unit_write_puts_the_entry_back() {
    covers!("F-SET-08", "T-SVC-02");
    let w = World::new();
    systemctl_ok(&w);
    let ctx = ctx(&w);
    podstage_core::setup::install_unit(&ctx).unwrap();
    let autostart = super::old_window_entry(&ctx);
    let entry = fs::read(&autostart).unwrap();
    let unit_before = fs::read(unit::path(&ctx.paths).unwrap()).unwrap();

    // Tray would remove the entry; the unit write fails: both stay.
    w.run()
        .on("systemctl", ["--user", "daemon-reload"])
        .once()
        .ran(1, "", "Failed to connect to bus");
    let err = desktop::autostart(&ctx, LoginStart::Tray).unwrap_err();
    assert_eq!(err.code, Code::UnitFailed, "{err}");
    assert_eq!(fs::read(&autostart).unwrap(), entry);
    assert_eq!(
        fs::read(unit::path(&ctx.paths).unwrap()).unwrap(),
        unit_before
    );
    assert_eq!(desktop::login_start(&ctx).unwrap(), LoginStart::Tray);

    // From no entry, a failed Tray leaves none.
    desktop::autostart(&ctx, LoginStart::Off).unwrap();
    w.run()
        .on("systemctl", ["--user", "daemon-reload"])
        .once()
        .ran(1, "", "Failed to connect to bus");
    let err = desktop::autostart(&ctx, LoginStart::Tray).unwrap_err();
    assert_eq!(err.code, Code::UnitFailed);
    assert!(!autostart.exists());

    // The entry cannot be put back either: the detail says that the entry
    // and the unit disagree. Off removes the entry before the unit write;
    // the failing reload then closes the folder to its return.
    super::old_window_entry(&ctx);
    let dir = autostart.parent().unwrap().to_path_buf();
    w.run()
        .on("systemctl", ["--user", "daemon-reload"])
        .once()
        .answer_with(move |_| {
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
            Outcome::Ran {
                status: 1,
                out: String::new(),
                err: "Failed to connect to bus".into(),
                truncated: false,
            }
        });
    let err = desktop::autostart(&ctx, LoginStart::Off).unwrap_err();
    assert_eq!(err.code, Code::UnitFailed);
    assert!(err.detail.contains("disagree"), "{}", err.detail);
}

/// Another install's program file, and an entry text that starts `exec`.
fn other_install(w: &World) -> PathBuf {
    let other = w.root().join("opt/other/podstage");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "").unwrap();
    other
}

fn entry_of(exec: &std::path::Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nExec=\"{}\"\nIcon=podstage\n",
        exec.display()
    )
}

#[test]
fn test_refresh_leaves_an_entry_of_another_install() {
    covers!("F-SET-08");
    let w = World::new();
    w.run().on("update-desktop-database", [""; 0]).ok("");
    let ctx = ctx(&w);
    let other = other_install(&w);
    let menu = desktop::menu_path(&ctx.paths).unwrap();
    let autostart = desktop::autostart_path(&ctx.paths).unwrap();
    for path in [&menu, &autostart] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
    }
    fs::write(&menu, entry_of(&other)).unwrap();
    // A bare name is looked up on the search path: not judged, kept too.
    fs::write(&autostart, "[Desktop Entry]\nExec=podstage --tray\n").unwrap();
    let rewritten = podstage_core::setup::refresh_entries(&ctx, &Install::of(&ctx.paths)).unwrap();
    assert!(rewritten.is_empty(), "{rewritten:?}");
    assert_eq!(read(&menu), entry_of(&other));
    assert_eq!(read(&autostart), "[Desktop Entry]\nExec=podstage --tray\n");
}

#[test]
fn test_the_move_leaves_an_entry_of_another_install() {
    covers!("F-SET-08");
    let w = World::new();
    w.run().on("systemctl", ["--user"]).ok("");
    w.run().on("update-desktop-database", [""; 0]).ok("");
    let ctx = ctx(&w);
    let other = other_install(&w);
    super::old_window_entry(&ctx);
    let menu = desktop::menu_path(&ctx.paths).unwrap();
    fs::create_dir_all(menu.parent().unwrap()).unwrap();
    fs::write(&menu, entry_of(&other)).unwrap();
    let placed = desktop::move_appimage(&ctx).unwrap();
    // The other install's entry is no step of this move: nothing is left.
    assert!(placed.left.is_empty(), "{:?}", placed.left);
    assert_eq!(read(&menu), entry_of(&other));
    let autostart = read(&desktop::autostart_path(&ctx.paths).unwrap());
    assert!(autostart.contains(&placed.path), "{autostart}");
}

#[test]
fn test_uninstall_keeps_an_entry_of_another_install_and_the_icon() {
    covers!("F-SET-07", "F-SET-08");
    let w = World::new();
    w.run().on("systemctl", ["--user"]).ok("");
    w.run().on("update-desktop-database", [""; 0]).ok("");
    w.run().on("firewall-cmd", [""; 0]).not_found();
    w.run().podman();
    let ctx = ctx(&w);
    let other = other_install(&w);
    super::old_window_entry(&ctx);
    let menu = desktop::menu_path(&ctx.paths).unwrap();
    let icon = desktop::icon_path(&ctx.paths).unwrap();
    let autostart = desktop::autostart_path(&ctx.paths).unwrap();
    fs::create_dir_all(menu.parent().unwrap()).unwrap();
    fs::write(&menu, entry_of(&other)).unwrap();
    assert!(icon.is_file());

    let items = podstage_core::setup::uninstall::inventory(&ctx, &host(&w), &Default::default())
        .unwrap()
        .to_api()
        .items;
    // This install's entry goes; the other install's entry stays, and
    // the icon with it, each listed as kept with its reason.
    let entries: Vec<(UninstallState, Option<UninstallWhy>, String)> = items
        .iter()
        .filter(|i| i.key == UninstallKey::Desktop)
        .map(|i| (i.state, i.why, i.detail.clone()))
        .collect();
    let shown = |p: &std::path::Path| p.to_string_lossy().into_owned();
    assert_eq!(
        entries,
        [
            (UninstallState::Removed, None, shown(&autostart)),
            (
                UninstallState::Kept,
                Some(UninstallWhy::OtherInstall),
                shown(&menu)
            ),
            (
                UninstallState::Kept,
                Some(UninstallWhy::ShowsKeptEntry),
                shown(&icon)
            ),
        ]
    );
    let removed =
        podstage_core::setup::uninstall::run(&ctx, &host(&w), &Default::default(), &super::Quiet)
            .unwrap();
    assert!(
        removed
            .removed
            .iter()
            .any(|i| i.key == UninstallKey::Desktop),
        "{removed:?}"
    );
    assert!(!autostart.exists());
    assert_eq!(read(&menu), entry_of(&other));
    assert!(icon.is_file());
    let kept: Vec<&str> = removed
        .left
        .iter()
        .filter(|i| i.key == UninstallKey::Desktop)
        .map(|i| i.detail.as_str())
        .collect();
    assert_eq!(kept, [shown(&menu), shown(&icon)], "{removed:?}");
}
