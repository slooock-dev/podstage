//! The item's icon: the monochrome mark for every state, the state as an
//! overlay.

use std::fs;

use ksni::{Icon, Tray};
use podstage_core::setup::desktop;
use podstage_service::tray::menu;
use podstage_testkit::World;

use super::*;
use crate::common;

fn item(state: IconState) -> menu::Item {
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let mut m = model::model(&super::state(vec![], vec![]), &Extras::default(), "en");
    m.icon = state;
    menu::Item::new(
        "dev",
        [
            "podstage-dev-symbolic".to_owned(),
            "podstage-dev-badged-symbolic".to_owned(),
        ],
        m,
        tx,
    )
}

fn alpha(icon: &Icon, x: i32, y: i32) -> u8 {
    icon.data[usize::try_from((y * icon.width + x) * 4).unwrap()]
}

#[test]
fn test_every_state_names_the_symbolic_mark_and_overlays_the_state() {
    covers!("F-TRY-01");
    for state in [IconState::Idle, IconState::Running, IconState::Attention] {
        // With a state, the mark that leaves the badge its room.
        let name = match state {
            IconState::Idle => "podstage-dev-symbolic",
            _ => "podstage-dev-badged-symbolic",
        };
        assert_eq!(item(state).icon_name(), name, "{state:?}");
        // The fallback of a panel without the themed name.
        let pixmaps = item(state).icon_pixmap();
        let sizes: Vec<i32> = pixmaps.iter().map(|i| i.width).collect();
        assert_eq!(sizes, menu::SIZES, "{state:?}");
        assert!(pixmaps.iter().all(|i| i.data.iter().any(|&b| b != 0)));
    }
    assert!(item(IconState::Idle).overlay_icon_pixmap().is_empty());

    // A host draws the overlay into the bottom right quarter of the icon:
    // the badge sits where the pixmap has it, inside the cut of the badged
    // mark. A dot is opaque in the middle, a ring is not.
    for (state, centre) in [(IconState::Running, 255), (IconState::Attention, 0)] {
        let overlay = item(state).overlay_icon_pixmap();
        let big = overlay.iter().find(|i| i.width == 64).unwrap();
        assert_eq!(alpha(big, 33, 33), centre, "{state:?}");
        assert_eq!(alpha(big, 33, 7), 255, "{state:?}");
        assert_eq!(alpha(big, 1, 33), 0, "{state:?}");
        assert_eq!(alpha(big, 0, 0), 0, "{state:?}");
    }

    // Bare in the pixmap too when idle; with a state, the badge is baked
    // into the bottom right for a host that ignores overlays.
    let at = |state| {
        let p = item(state).icon_pixmap();
        let i = p.iter().find(|i| i.width == 64).unwrap();
        alpha(i, 49, 49)
    };
    assert_eq!(at(IconState::Running), 255);
    assert_eq!(at(IconState::Attention), 0);
}

/// GTK recolours paths, circles and rects of a symbolic icon only: another
/// shape keeps its own colour, unreadable on a dark panel.
#[test]
fn test_the_marks_hold_only_shapes_a_panel_recolours() {
    covers!("F-TRY-01");
    for svg in [
        include_str!("../../../../packaging/podstage-symbolic.svg"),
        include_str!("../../../../packaging/podstage-badged-symbolic.svg"),
    ] {
        for shape in ["<ellipse", "<polygon", "<mask", "<clipPath"] {
            assert!(!svg.contains(shape), "{shape}");
        }
        assert!(svg.contains("current-color-scheme"));
    }
}

/// A replaced install brings other marks: a service start writes them
/// beside an existing menu entry, without an `open`.
#[test]
fn test_a_service_start_writes_this_builds_marks() {
    covers!("F-TRY-01", "F-SET-08");
    let world = World::new();
    world.config("schema = 1\n\n[web]\nlan = false\n");
    world.run().on("update-desktop-database", [""; 0]).ok("");
    let program = world.root().join("podstage");
    fs::write(&program, "program").unwrap();
    let ctx = || {
        let mut ctx = world.ctx();
        ctx.paths.exe = Some(program.clone());
        ctx
    };
    let paths = ctx().paths;
    let mark = desktop::symbolic_icon_path(&paths).unwrap();
    let badged = desktop::badged_icon_path(&paths).unwrap();
    let start = || podstage_service::start(ctx(), common::opts()).expect("start");
    // No menu entry: nothing is installed.
    start().stop().unwrap();
    assert!(!mark.exists() && !badged.exists());

    desktop::menu_entry(&ctx(), true).unwrap();
    fs::write(&mark, "<svg/>").unwrap();
    fs::remove_file(&badged).unwrap();
    start().stop().unwrap();
    assert_eq!(
        fs::read_to_string(&mark).unwrap(),
        include_str!("../../../../packaging/podstage-symbolic.svg")
    );
    assert_eq!(
        fs::read_to_string(&badged).unwrap(),
        include_str!("../../../../packaging/podstage-badged-symbolic.svg")
    );
    // An entry that starts another copy that exists: its marks stay.
    let other = world.root().join("podstage-other");
    fs::write(&other, "another copy").unwrap();
    let entry = desktop::menu_path(&paths).unwrap();
    let ours = fs::read_to_string(&entry).unwrap();
    let theirs = ours.replace(program.to_str().unwrap(), other.to_str().unwrap());
    assert_ne!(theirs, ours);
    fs::write(&entry, theirs).unwrap();
    fs::write(&mark, "<svg/>").unwrap();
    fs::remove_file(&badged).unwrap();
    start().stop().unwrap();
    assert_eq!(fs::read_to_string(&mark).unwrap(), "<svg/>");
    assert!(!badged.exists());
}
