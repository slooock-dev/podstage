//! A start of this copy and the menu entry (`setup::take_over`): one of a
//! gone launcher is taken over, this install's older one rewritten, one of
//! another copy that exists left as it is.

use std::fs;
use std::path::PathBuf;

use podstage_core::setup::{Install, desktop};
use podstage_testkit::{World, covers};

use super::{ctx, lines, read};

/// The menu entry this build writes for the world's program, then removed.
fn current_menu(ctx: &podstage_core::run::Ctx) -> (PathBuf, String) {
    desktop::menu_entry(ctx, true).unwrap();
    let path = desktop::menu_path(&ctx.paths).unwrap();
    let text = read(&path);
    fs::remove_file(&path).unwrap();
    fs::remove_file(desktop::icon_path(&ctx.paths).unwrap()).unwrap();
    (path, text)
}

fn menu_refreshes(w: &World) -> usize {
    lines(w)
        .iter()
        .filter(|l| l.starts_with("update-desktop-database"))
        .count()
}

#[test]
fn test_menu_entry_of_a_gone_launcher_is_taken_over() {
    covers!("F-SET-08", "T-CLI-11");
    let w = World::new();
    w.run().on("update-desktop-database", [""; 0]).ok("");
    let ctx = ctx(&w);
    let (path, current) = current_menu(&ctx);
    let gone = w.root().join("old/podstage.AppImage");
    fs::write(
        &path,
        format!(
            "[Desktop Entry]\nType=Application\nName=podstage\nExec=\"{}\" open\n",
            gone.display()
        ),
    )
    .unwrap();
    let before = menu_refreshes(&w);
    assert_eq!(
        podstage_core::setup::take_over(&ctx),
        std::slice::from_ref(&path)
    );
    assert_eq!(read(&path), current);
    assert!(desktop::menu_entry_on(&ctx));
    assert!(desktop::icon_path(&ctx.paths).unwrap().is_file());
    assert_eq!(menu_refreshes(&w), before + 1);
}

#[test]
fn test_menu_entry_of_this_launcher_is_rewritten_when_outdated() {
    covers!("F-SET-08");
    let w = World::new();
    w.run().on("update-desktop-database", [""; 0]).ok("");
    let ctx = ctx(&w);
    let (path, current) = current_menu(&ctx);
    let older = current.replace("Keywords=stream;moonlight;steam;\n", "");
    assert_ne!(older, current);
    fs::write(&path, &older).unwrap();
    assert_eq!(
        podstage_core::setup::take_over(&ctx),
        std::slice::from_ref(&path)
    );
    assert_eq!(read(&path), current);
    // Current: neither written nor announced again.
    let before = menu_refreshes(&w);
    assert!(podstage_core::setup::take_over(&ctx).is_empty());
    assert_eq!(menu_refreshes(&w), before);
    // The doctor's refresh rewrites it the same way.
    fs::write(&path, &older).unwrap();
    let rewritten = podstage_core::setup::refresh_entries(&ctx, &Install::of(&ctx.paths)).unwrap();
    assert_eq!(rewritten, std::slice::from_ref(&path));
    assert_eq!(read(&path), current);
}

#[test]
fn test_menu_entry_of_another_existing_copy_is_never_touched() {
    covers!("F-SET-08");
    let w = World::new();
    w.run().on("update-desktop-database", [""; 0]).ok("");
    let ctx = ctx(&w);
    let path = desktop::menu_path(&ctx.paths).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let other = w.root().join("opt/podstage-other");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "another copy").unwrap();
    for text in [
        format!("[Desktop Entry]\nExec=\"{}\" open\n", other.display()),
        // A bare name: the search path decides, nothing here can judge it.
        "[Desktop Entry]\nExec=podstage open\n".to_owned(),
        "[Desktop Entry]\nName=podstage\n".to_owned(),
    ] {
        fs::write(&path, &text).unwrap();
        assert!(podstage_core::setup::take_over(&ctx).is_empty(), "{text}");
        assert_eq!(read(&path), text);
    }
    assert_eq!(menu_refreshes(&w), 0);
}

#[test]
fn test_the_symbolic_mark_is_installed_beside_the_icon_and_removed_with_it() {
    covers!("F-SET-08");
    let w = World::new();
    w.run().on("update-desktop-database", [""; 0]).ok("");
    let ctx = ctx(&w);
    desktop::menu_entry(&ctx, true).unwrap();
    let mark = desktop::symbolic_icon_path(&ctx.paths).unwrap();
    assert!(mark.ends_with("icons/hicolor/symbolic/apps/podstage-symbolic.svg"));
    // A host that recolours it needs the KDE color scheme class.
    assert!(read(&mark).contains("current-color-scheme"));

    let badged = desktop::badged_icon_path(&ctx.paths).unwrap();
    assert!(badged.ends_with("icons/hicolor/symbolic/apps/podstage-badged-symbolic.svg"));
    assert!(read(&badged).contains("current-color-scheme"));

    // An entry of an install without a mark, or with another build's,
    // gains this one at the next refresh.
    let refresh = || podstage_core::setup::refresh_entries(&ctx, &Install::of(&ctx.paths)).unwrap();
    for path in [&mark, &badged] {
        let ours = read(path);
        fs::remove_file(path).unwrap();
        assert_eq!(refresh().len(), 1);
        assert_eq!(read(path), ours);
        fs::write(path, "<svg/>").unwrap();
        assert_eq!(refresh().len(), 1);
        assert_eq!(read(path), ours);
    }
    assert!(refresh().is_empty());
}
