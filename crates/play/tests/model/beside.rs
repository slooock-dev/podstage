//! The overlay with a second device: the question in the menu, the mark and
//! the row that name who is there, and the menu of that device itself.

use podstage_play::slow::{Cause, sentence};
use podstage_proto::host::beside::{ASK_S, Beside, Over, Sends, ToClient, ToHost};
use podstage_sdlui::chrome::clipped;

use super::*;

fn ask(id: u64, name: &str) -> ToClient {
    ToClient::Ask {
        id,
        name: name.to_owned(),
        sends: Sends::Pads,
    }
}

fn there(name: &str) -> ToClient {
    ToClient::Beside(Some(Beside {
        name: name.to_owned(),
        sends: Sends::Watch,
    }))
}

fn down(r: &mut Router, steps: usize) {
    for _ in 0..steps {
        r.act(Action::Move(podstage_sdlui::Dir::Down));
    }
}

/// Another device's question takes no input: the menu answers it, below the
/// entries it always has, and only one opened while it waits.
#[test]
fn the_menu_answers_a_question() {
    covers!("F-BSD-04");
    let (hud, mut r) = hud();
    hud.hears(ask(1, "Phone"), 1_000);
    assert!(hud.visible() && !hud.is_open());
    r.act(Action::Confirm);
    assert_eq!(hud.take_answer(), None, "a button pressed in the game");
    hud.open();
    r.act(Action::Confirm);
    assert_eq!(hud.take_choice(), Some(Choice::Disconnect), "the first row");

    for (id, steps, allow) in [(1, 2, true), (2, 3, false)] {
        let (hud, mut r) = hud_of(false);
        hud.hears(ask(id, "Phone"), 1_000);
        hud.open();
        down(&mut r, steps);
        r.act(Action::Confirm);
        assert_eq!(hud.take_answer(), Some(ToHost::Answer { id, allow }));
        assert!(!hud.is_open() && !hud.visible() && hud.take_choice().is_none());
    }
}

/// The question and the way to answer it are read whole on the smallest
/// screen, in both languages and with the longest name.
#[test]
fn the_question_fits_over_the_picture() {
    covers!("F-BSD-04");
    for (lang, way) in [
        (
            "en",
            "Answer in the menu: hold Select + Start + L1 + R1 or press Ctrl + Alt + Shift + M",
        ),
        (
            "de",
            "Im Menü antworten: Select + Start + L1 + R1 halten oder Strg + Alt + Umschalt + M drücken",
        ),
    ] {
        let hud = Hud::new(lang, "stream-a", false);
        let mut r = Router::new(hud.screen());
        hud.hears(ask(1, &"n".repeat(60)), 1_000);
        let drawn = format!("{:?}", r.frame(1280.0, 0));
        let texts = drawn.split("text: \"").skip(1);
        let texts: Vec<_> = texts.filter_map(|t| t.split('"').next()).collect();
        assert!(texts.contains(&way), "{texts:?}");
        for text in texts {
            assert_eq!(clipped(text, 19.0, 1280.0 - 2.0 * 16.0), text);
        }
    }
}

/// The menu says all it has to say: the question, who is there, then what
/// slows the stream.
#[test]
fn the_menu_says_who_asks_who_is_there_and_what_slows() {
    covers!("F-BSD-04");
    let (hud, mut r) = hud();
    hud.hears(there("Phone"), 1_000);
    hud.hears(ask(1, "Phone"), 1_000);
    hud.set_slow(Some(Cause::Pc));
    hud.open();
    let drawn = format!("{:?}", r.frame(1280.0, 0));
    let at = |text: &str| {
        drawn
            .find(text)
            .unwrap_or_else(|| panic!("{text}: {drawn}"))
    };
    let slow = sentence("en", Cause::Pc, false);
    let order = [
        at("Phone wants to play along"),
        at("Phone watches"),
        at(&slow),
    ];
    assert!(order.is_sorted(), "{order:?}");
}

/// A yes is to the question on the screen: one that comes while the menu is
/// open gets no row in it, and one that replaces another or is over takes
/// that one's rows away.
#[test]
fn the_menu_answers_only_the_question_it_shows() {
    covers!("F-BSD-04");
    let (hud, mut r) = hud();
    hud.open();
    hud.hears(ask(1, "Phone"), 2_000);
    down(&mut r, 9);
    r.act(Action::Confirm);
    assert_eq!(hud.take_answer(), None, "the open menu keeps its rows");
    r.act(Action::Back);

    hud.open();
    down(&mut r, 2);
    hud.hears(ask(2, "Laptop"), 3_000);
    let stats = hud.stats();
    r.act(Action::Confirm);
    assert_eq!(hud.take_answer(), None, "nobody said yes to the laptop");
    assert_eq!(hud.take_choice(), None, "nothing ends");
    assert_ne!(hud.stats(), stats, "the press went to the figures");

    let (hud, mut r) = hud_of(false);
    hud.hears(ask(3, "Phone"), 3_000);
    hud.open();
    down(&mut r, 2);
    let waits = ASK_S * 1000;
    assert!(!hud.lapse(3_000 + waits - 1) && hud.lapse(3_000 + waits));
    assert!(!format!("{:?}", r.frame(1280.0, 0)).contains("Let it in"));
    r.act(Action::Confirm);
    assert_eq!(hud.take_answer(), None);
}

/// While somebody is beside the player its name stays over the picture, and
/// the menu ends it; a name of the other device cannot fill the picture.
#[test]
fn a_mark_and_a_row_name_the_device_beside_the_player() {
    covers!("F-BSD-04");
    let (hud, mut r) = hud();
    let drawn = |r: &mut Router| format!("{:?}", r.frame(1280.0, 0));
    assert_eq!(hud.hears(there("The\nphone"), 1_000), None);
    assert!(hud.visible() && !hud.is_open() && !hud.moves());
    assert!(drawn(&mut r).contains("Thephone watches"));
    hud.open();
    assert!(drawn(&mut r).contains("Disconnect the second device"));
    down(&mut r, 2);
    r.act(Action::Confirm);
    assert_eq!(hud.take_answer(), Some(ToHost::End));
    assert!(!hud.is_open() && hud.visible(), "until the host says so");
    hud.hears(ToClient::Beside(None), 2_000);
    assert!(!hud.visible());

    // Gone while the menu is open: its row goes, and the focus with it.
    hud.hears(there(&"x".repeat(400)), 1_000);
    assert!(!drawn(&mut r).contains(&"x".repeat(41)));
    hud.open();
    down(&mut r, 2);
    hud.hears(ToClient::Beside(None), 2_000);
    r.act(Action::Confirm);
    assert_eq!(hud.take_answer(), None);
    assert!(hud.take_choice().is_none() && hud.stats(), "nothing ends");
}

/// The device beside the player ends its own stream alone, and hears why
/// another ended it.
#[test]
fn a_device_beside_the_player_cannot_end_the_session() {
    covers!("F-BSD-04");
    let (hud, mut r) = hud_of(true);
    hud.hears(ask(1, "Phone"), 1_000);
    hud.hears(there("Phone"), 1_000);
    assert!(!hud.visible(), "nobody asks it or is beside it");
    hud.open();
    let menu = format!("{:?}", r.frame(1280.0, 0));
    assert!(menu.contains("Disconnect") && !menu.contains("End session"));
    r.act(Action::Hold(podstage_sdlui::input::Button::Y));
    assert!(hud.is_open() && hud.take_choice().is_none());
    assert_eq!(hud.hears(ToClient::Over(Over::Left), 1), Some(Over::Left));
}

/// With one device the picture and the menu are what they were.
#[test]
fn a_stream_of_one_device_shows_nothing_new() {
    covers!("F-BSD-04");
    let (hud, mut r) = hud();
    assert!(!hud.visible());
    hud.open();
    let menu = format!("{:?}", r.frame(1280.0, 0));
    for new in [
        "Let it in",
        "Refuse",
        "second device",
        "watch",
        "play along",
    ] {
        assert!(!menu.contains(new), "{new}");
    }
    down(&mut r, 9);
    r.act(Action::Confirm);
    assert!(hud.stats(), "the stats row is the last");
}
