//! The item's icon: the monochrome mark for every state, the state as an
//! overlay.

use ksni::{Icon, Tray};
use podstage_service::tray::menu;

use super::*;

fn item(state: IconState) -> menu::Item {
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let mut m = model::model(&super::state(vec![], vec![]), &Extras::default(), "en");
    m.icon = state;
    menu::Item::new("dev", "podstage-dev-symbolic".to_owned(), m, tx)
}

fn alpha(icon: &Icon, x: i32, y: i32) -> u8 {
    icon.data[usize::try_from((y * icon.width + x) * 4).unwrap()]
}

#[test]
fn test_every_state_names_the_symbolic_mark_and_overlays_the_state() {
    covers!("F-TRY-01");
    for state in [IconState::Idle, IconState::Running, IconState::Attention] {
        assert_eq!(
            item(state).icon_name(),
            "podstage-dev-symbolic",
            "{state:?}"
        );
        // The fallback of a panel without the themed name.
        let pixmaps = item(state).icon_pixmap();
        let sizes: Vec<i32> = pixmaps.iter().map(|i| i.width).collect();
        assert_eq!(sizes, menu::SIZES, "{state:?}");
        assert!(pixmaps.iter().all(|i| i.data.iter().any(|&b| b != 0)));
    }
    assert!(item(IconState::Idle).overlay_icon_pixmap().is_empty());

    // The badge fills the overlay: a host draws it into the bottom right
    // quarter of the icon. A dot is opaque in the middle, a ring is not.
    for (state, centre) in [(IconState::Running, 255), (IconState::Attention, 0)] {
        let overlay = item(state).overlay_icon_pixmap();
        let big = overlay.iter().find(|i| i.width == 64).unwrap();
        assert_eq!(alpha(big, 32, 32), centre, "{state:?}");
        assert_eq!(alpha(big, 32, 6), 255, "{state:?}");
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
