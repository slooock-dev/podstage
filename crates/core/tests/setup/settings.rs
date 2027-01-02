//! The settings that live on the disk instead of the config, through
//! `ops::settings`: login start, the menu entry, LAN access's unit and the
//! AppImage's place, for the local app and refused for a device.

use std::fs;

use podstage_core::ops::settings::{self, SettingsPatch};
use podstage_core::run::Caller;
use podstage_core::setup::{desktop, unit};
use podstage_proto::Code;
use podstage_proto::api::{AppImageState, LoginStart, PlaceLeft};
use podstage_testkit::{World, contract, covers};

use super::{Quiet, ctx, device, lines, read};

fn login_start(mode: LoginStart) -> SettingsPatch {
    let mut patch = SettingsPatch::default();
    patch.app.login_start = Some(mode);
    patch
}

#[test]
fn test_login_start_and_menu_entry_read_back_through_get() {
    covers!("F-SET-08", "F-SVC-02");
    let w = World::new();
    w.run().on("systemctl", ["--user"]).ok("");
    w.run().on("update-desktop-database", [""; 0]).ok("");
    let ctx = ctx(&w);
    let now = settings::get(&ctx, Caller::Local).unwrap();
    assert_eq!(
        (now.app.login_start, now.app.menu_entry, now.app.appimage),
        (LoginStart::Off, false, AppImageState::Outside)
    );
    for mode in [LoginStart::Tray, LoginStart::Off] {
        let answered = settings::patch(&ctx, Caller::Local, login_start(mode)).unwrap();
        assert_eq!(answered.app.login_start, mode);
        assert_eq!(
            settings::get(&ctx, Caller::Local).unwrap().app.login_start,
            mode
        );
    }
    let mut patch = SettingsPatch::default();
    patch.app.menu_entry = Some(true);
    assert!(
        settings::patch(&ctx, Caller::Local, patch)
            .unwrap()
            .app
            .menu_entry
    );
    assert!(desktop::menu_path(&ctx.paths).unwrap().is_file());
    // Read from the disk, never remembered: an entry removed by hand is gone.
    fs::remove_file(desktop::menu_path(&ctx.paths).unwrap()).unwrap();
    assert!(!settings::get(&ctx, Caller::Local).unwrap().app.menu_entry);

    // LAN access syncs the unit: on enables it.
    let mut patch = SettingsPatch::default();
    patch.web.lan = Some(true);
    let before = lines(&w).len();
    settings::patch(&ctx, Caller::Local, patch).unwrap();
    // Then the sync asks whether the unit serves an older build.
    let calls = lines(&w)[before..].to_vec();
    assert_eq!(
        calls[..2],
        [
            "systemctl --user enable --now podstage.service",
            "systemctl --user show --property=MainPID --property=ExecStart podstage.service"
        ],
        "{calls:?}"
    );
}

#[test]
fn test_a_device_changes_no_local_only_field() {
    covers!("F-SET-08");
    let w = World::new();
    let ctx = ctx(&w);
    // A first write, so that the config file exists to compare.
    let mut first = SettingsPatch::default();
    first.host.max_sessions = Some(2);
    settings::patch(&ctx, Caller::Local, first).unwrap();
    let before = fs::read(ctx.paths.config_file()).unwrap();
    let mut lan = SettingsPatch::default();
    lan.web.lan = Some(true);
    let mut menu = SettingsPatch::default();
    menu.app.menu_entry = Some(true);
    for mut patch in [lan, login_start(LoginStart::Tray), menu] {
        // The patch's other fields go nowhere either.
        patch.host.max_sessions = Some(7);
        let err = settings::patch(&ctx, device(), patch).unwrap_err();
        assert_eq!(err.code, Code::LocalOnly, "{err}");
        assert_eq!(fs::read(ctx.paths.config_file()).unwrap(), before);
        assert!(!unit::path(&ctx.paths).unwrap().exists());
        assert!(!desktop::autostart_path(&ctx.paths).unwrap().exists());
        assert!(!desktop::menu_path(&ctx.paths).unwrap().exists());
    }
    assert!(lines(&w).is_empty(), "{:?}", lines(&w));
    // Reading stays open to a device.
    assert_eq!(
        settings::get(&ctx, device()).unwrap().app.login_start,
        LoginStart::Off
    );
    assert_eq!(
        settings::appimage_place(&ctx, device(), &Quiet)
            .unwrap_err()
            .code,
        Code::LocalOnly
    );
}

#[test]
fn test_a_failed_unit_write_answers_unit_failed() {
    covers!("F-SVC-02", "T-SVC-02");
    let w = World::new();
    w.run()
        .on("systemctl", ["--user", "daemon-reload"])
        .ran(1, "", "Failed to connect to bus");
    w.run().on("systemctl", ["--user"]).ok("");
    let ctx = ctx(&w);
    let mut patch = SettingsPatch::default();
    patch.web.lan = Some(true);
    let err = settings::patch(&ctx, Caller::Local, patch).unwrap_err();
    assert_eq!(err.code, Code::UnitFailed, "{err}");
    // No unit, and LAN access back to undecided: the config claims no
    // unit state that did not come.
    assert!(!unit::path(&ctx.paths).unwrap().exists());
    assert_eq!(settings::get(&ctx, Caller::Local).unwrap().web.lan, None);

    let err = settings::patch(&ctx, Caller::Local, login_start(LoginStart::Tray)).unwrap_err();
    assert_eq!(err.code, Code::UnitFailed, "{err}");
    assert!(!desktop::autostart_path(&ctx.paths).unwrap().exists());
    assert_eq!(
        settings::get(&ctx, Caller::Local).unwrap().app.login_start,
        LoginStart::Off
    );
}

#[test]
fn test_a_refused_patch_writes_none_of_its_fields() {
    covers!("F-SVC-02", "T-SVC-02");
    let w = World::new();
    w.run()
        .on("systemctl", ["--user", "daemon-reload"])
        .ran(1, "", "Failed to connect to bus");
    w.run().on("systemctl", ["--user"]).ok("");
    w.run().on("update-desktop-database", [""; 0]).ok("");
    let ctx = ctx(&w);
    let mut first = SettingsPatch::default();
    first.host.max_sessions = Some(2);
    settings::patch(&ctx, Caller::Local, first).unwrap();
    let before = read(&ctx.paths.config_file());
    let mut lan = SettingsPatch::default();
    lan.web.lan = Some(true);
    let mut menu_and_off = login_start(LoginStart::Off);
    menu_and_off.app.menu_entry = Some(true);
    for mut patch in [lan, login_start(LoginStart::Tray), menu_and_off] {
        patch.host.max_sessions = Some(7);
        patch.app.language = Some(podstage_core::config::Language::De);
        let err = settings::patch(&ctx, Caller::Local, patch).unwrap_err();
        assert_eq!(err.code, Code::UnitFailed, "{err}");
        assert_eq!(read(&ctx.paths.config_file()), before);
        assert!(!desktop::autostart_path(&ctx.paths).unwrap().exists());
        assert!(!desktop::menu_path(&ctx.paths).unwrap().exists());
    }
}

#[test]
fn test_the_placement_names_what_is_left_and_refuses_another_file() {
    covers!("F-SET-08");
    let w = World::new();
    w.run().on("systemctl", ["--user"]).ok("");
    w.run().on("update-desktop-database", [""; 0]).ok("");
    let ctx = ctx(&w);
    let source = ctx.paths.appimage.clone().unwrap();
    podstage_core::setup::install_unit(&ctx).unwrap();
    desktop::menu_entry(&ctx, true).unwrap();
    let dest = placed_dest(&w);

    // Another file of the name: refused, nothing moved.
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    fs::write(&dest, b"other bytes").unwrap();
    let err = settings::appimage_place(&ctx, Caller::Local, &Quiet).unwrap_err();
    assert_eq!(err.code, Code::TargetExists);
    assert!(source.is_file());
    assert_eq!(fs::read(&dest).unwrap(), b"other bytes");
    fs::remove_file(&dest).unwrap();

    // The unit cannot be repointed: the file is in place, the job is done
    // and names the step.
    w.run()
        .on("systemctl", ["--user", "daemon-reload"])
        .once()
        .ran(1, "", "Failed to connect to bus");
    let placed = settings::appimage_place(&ctx, Caller::Local, &Quiet).unwrap();
    assert_eq!(placed.path, dest.to_string_lossy());
    assert_eq!(placed.left, [PlaceLeft::Unit]);
    assert!(dest.is_file() && !source.exists());
    let unit_text = read(&unit::path(&ctx.paths).unwrap());
    assert!(unit_text.contains(source.to_str().unwrap()), "{unit_text}");
    let menu = read(&desktop::menu_path(&ctx.paths).unwrap());
    assert!(menu.contains(dest.to_str().unwrap()), "{menu}");
}

/// Unit, autostart and menu entry of the world's install, LAN access on.
/// The autostart entry is 0.10's (no mode of this program writes one).
fn integrated(w: &World, ctx: &podstage_core::run::Ctx) {
    w.run().on("systemctl", ["--user"]).ok("");
    w.run().on("update-desktop-database", [""; 0]).ok("");
    podstage_core::setup::install_unit(ctx).unwrap();
    super::old_window_entry(ctx);
    let mut patch = SettingsPatch::default();
    patch.app.menu_entry = Some(true);
    patch.web.lan = Some(true);
    settings::patch(ctx, Caller::Local, patch).unwrap();
}

fn placed_dest(w: &World) -> std::path::PathBuf {
    w.root().join(format!(
        "home/Applications/podstage-{}-x86_64.AppImage",
        env!("CARGO_PKG_VERSION")
    ))
}

#[test]
fn test_the_running_install_follows_its_moved_appimage() {
    covers!("F-SET-08");
    let w = World::new();
    let ctx = ctx(&w);
    integrated(&w, &ctx);
    let read_back = |ctx: &podstage_core::run::Ctx| {
        let now = settings::get(ctx, Caller::Local).unwrap();
        (now.app.login_start, now.app.menu_entry, now.web.lan)
    };
    let before = read_back(&ctx);
    assert_eq!(before, (LoginStart::Tray, true, Some(true)));
    assert_eq!(
        settings::get(&ctx, Caller::Local).unwrap().app.appimage,
        AppImageState::Outside
    );

    let placed = settings::appimage_place(&ctx, Caller::Local, &Quiet).unwrap();
    assert!(placed.left.is_empty(), "{:?}", placed.left);
    let dest = placed_dest(&w);
    assert!(!ctx.paths.appimage.as_ref().unwrap().exists());

    // The same context, as the running service holds it: its launcher is
    // the placed file, and the settings read as before.
    assert_eq!(
        podstage_core::setup::Install::of(&ctx.paths)
            .launcher()
            .unwrap(),
        dest
    );
    assert_eq!(read_back(&ctx), before);
    assert_eq!(
        settings::get(&ctx, Caller::Local).unwrap().app.appimage,
        AppImageState::Placed
    );
    let again = settings::appimage_place(&ctx, Caller::Local, &Quiet).unwrap_err();
    assert_eq!(again.code, Code::NothingToFix, "{again}");
    // A unit rewrite now names the placed file.
    settings::patch(&ctx, Caller::Local, login_start(LoginStart::Tray)).unwrap();
    let unit_text = read(&unit::path(&ctx.paths).unwrap());
    assert!(unit_text.contains(dest.to_str().unwrap()), "{unit_text}");
}

#[test]
fn test_a_link_at_the_target_is_no_finished_move() {
    covers!("F-SET-08");
    let w = World::new();
    let ctx = ctx(&w);
    integrated(&w, &ctx);
    let source = ctx.paths.appimage.clone().unwrap();
    let dest = placed_dest(&w);
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    // A link to the source itself: its bytes are the source's, yet the
    // source is the only file.
    std::os::unix::fs::symlink(&source, &dest).unwrap();
    let err = settings::appimage_place(&ctx, Caller::Local, &Quiet).unwrap_err();
    assert_eq!(err.code, Code::TargetExists, "{err}");
    assert_eq!(fs::read(&source).unwrap(), b"appimage bytes");
    assert!(dest.is_symlink());
    let menu = read(&desktop::menu_path(&ctx.paths).unwrap());
    assert!(menu.contains(source.to_str().unwrap()), "{menu}");
}

#[test]
fn test_the_source_itself_at_the_target_is_in_place_and_stays() {
    covers!("F-SET-08");
    let w = World::new();
    let ctx = ctx(&w);
    integrated(&w, &ctx);
    let source = ctx.paths.appimage.clone().unwrap();
    let dest = placed_dest(&w);
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    // The same file under the target's name (a hard link, or a bind mount
    // of the folder): removing the source could remove the only copy.
    fs::hard_link(&source, &dest).unwrap();
    let placed = settings::appimage_place(&ctx, Caller::Local, &Quiet).unwrap();
    assert!(placed.left.is_empty(), "{:?}", placed.left);
    assert!(source.is_file() && dest.is_file());
    for path in [
        unit::path(&ctx.paths).unwrap(),
        desktop::autostart_path(&ctx.paths).unwrap(),
        desktop::menu_path(&ctx.paths).unwrap(),
    ] {
        let text = read(&path);
        assert!(text.contains(dest.to_str().unwrap()), "{text}");
    }
    assert_eq!(
        settings::get(&ctx, Caller::Local).unwrap().app.appimage,
        AppImageState::Placed
    );
}

#[test]
fn test_the_source_goes_last_after_unit_and_entries() {
    covers!("F-SET-08");
    let w = World::new();
    let ctx = ctx(&w);
    let source = ctx.paths.appimage.clone().unwrap();
    let menu = desktop::menu_path(&ctx.paths).unwrap();
    // The menu entry is the last step before the source: when its rewrite
    // is announced, the source must still exist. Declared first, so it
    // answers every call.
    let seen = source.clone();
    w.run()
        .on("update-desktop-database", [""; 0])
        .answer_with(move |_| {
            assert!(seen.exists(), "the source went before the entries");
            podstage_core::run::Outcome::Ran {
                status: 0,
                out: String::new(),
                err: String::new(),
                truncated: false,
            }
        });
    integrated(&w, &ctx);
    // A copy of an earlier try lies at the target: the source is removed,
    // not renamed, so the order shows.
    let dest = placed_dest(&w);
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    fs::write(&dest, b"appimage bytes").unwrap();
    let placed = settings::appimage_place(&ctx, Caller::Local, &Quiet).unwrap();
    assert!(placed.left.is_empty(), "{:?}", placed.left);
    assert!(!source.exists());
    assert!(read(&menu).contains(placed.path.as_str()));
}

#[test]
fn test_a_copy_that_changed_before_the_source_goes_keeps_the_source() {
    covers!("F-SET-08");
    // The placed copy is written over with the same length, replaced by
    // another file or deleted while the menu entry is rewritten: the last
    // step before the source goes. The first is what every file system
    // shows that gives a new file the number of the one just deleted.
    for (delete, write) in [(false, true), (true, true), (true, false)] {
        let w = World::new();
        let ctx = ctx(&w);
        let source = ctx.paths.appimage.clone().unwrap();
        let dest = placed_dest(&w);
        let armed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (flag, target) = (armed.clone(), dest.clone());
        w.run()
            .on("update-desktop-database", [""; 0])
            .answer_with(move |_| {
                if flag.swap(false, std::sync::atomic::Ordering::SeqCst) {
                    if delete {
                        fs::remove_file(&target).unwrap();
                    }
                    if write {
                        fs::write(&target, b"other  bytes!!").unwrap();
                    }
                }
                podstage_core::run::Outcome::Ran {
                    status: 0,
                    out: String::new(),
                    err: String::new(),
                    truncated: false,
                }
            });
        integrated(&w, &ctx);
        // A copy of an earlier try lies at the target, so the source is
        // removed, not renamed.
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, b"appimage bytes").unwrap();
        let before = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        let copy = fs::File::options().write(true).open(&dest).unwrap();
        copy.set_modified(before).unwrap();
        armed.store(true, std::sync::atomic::Ordering::SeqCst);
        let err = settings::appimage_place(&ctx, Caller::Local, &Quiet).unwrap_err();
        assert_eq!(err.code, Code::MoveFailed, "{err}");
        assert_eq!(fs::read(&source).unwrap(), b"appimage bytes");
        // Unit, entries and the running program name the source again.
        for path in [
            unit::path(&ctx.paths).unwrap(),
            desktop::autostart_path(&ctx.paths).unwrap(),
            desktop::menu_path(&ctx.paths).unwrap(),
        ] {
            let text = read(&path);
            assert!(text.contains(source.to_str().unwrap()), "{text}");
        }
        assert_eq!(
            podstage_core::setup::Install::of(&ctx.paths)
                .launcher()
                .unwrap(),
            source
        );
        assert_eq!(
            settings::get(&ctx, Caller::Local).unwrap().app.appimage,
            AppImageState::Outside
        );
    }
}

#[test]
fn test_a_patch_whose_put_back_cannot_be_read_writes_nothing() {
    covers!("F-SVC-02", "T-SVC-02");
    let w = World::new();
    w.run().on("systemctl", ["--user"]).ok("");
    w.run().on("update-desktop-database", [""; 0]).ok("");
    let ctx = ctx(&w);
    let mut first = SettingsPatch::default();
    first.host.max_sessions = Some(2);
    settings::patch(&ctx, Caller::Local, first).unwrap();
    let before = read(&ctx.paths.config_file());
    // A folder at the menu entry's path: its bytes cannot be kept for a
    // put-back, so the patch is refused before anything is written.
    let menu = desktop::menu_path(&ctx.paths).unwrap();
    fs::create_dir_all(&menu).unwrap();
    let mut patch = SettingsPatch::default();
    patch.app.menu_entry = Some(true);
    patch.host.max_sessions = Some(7);
    let err = settings::patch(&ctx, Caller::Local, patch).unwrap_err();
    assert_eq!(err.code, Code::Internal, "{err}");
    assert_eq!(read(&ctx.paths.config_file()), before);
    assert!(menu.is_dir());
}

#[test]
fn test_local_fields_are_the_contracts_local_only_fields() {
    covers!("F-SET-08", "R-LOC-04");
    let contract = contract::client();
    let patch = &contract.objects["SettingsPatch"];
    let mut listed = Vec::new();
    for (field, ty) in &patch.fields {
        if let Some(object) = contract.objects.get(ty) {
            listed.extend(object.local_only.iter().map(|f| format!("{field}.{f}")));
        }
    }
    listed.sort();
    let mut code = settings::LOCAL_FIELDS.map(str::to_owned).to_vec();
    code.sort();
    assert_eq!(listed, code);
}
