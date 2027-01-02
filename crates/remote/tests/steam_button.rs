//! The *Controller* page: what the pads are sent as, taking the buttons from a pad, when they count,
//! what it refuses and what it says.

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use podstage_remote::screens::{App, Overlay, Page, Pick, Shell};
use podstage_remote::state::ClientState;
use podstage_sdlui::controller::Controller;
use podstage_sdlui::sdl3::gamepad::Button::{self, *};
use podstage_sdlui::steam::Traits;
use podstage_sdlui::steam_button::Setting;
use podstage_sdlui::{Action, Bind, Dir, Router};
use podstage_testkit::covers;
use serde_json::json;
use support::client::*;
use support::*;

const NO_PAD: Traits = Traits {
    vendor: 0,
    product: 0,
    touchpads: 0,
    steam_handle: false,
    accel: false,
    gyro: false,
};
const DECK: Traits = Traits {
    vendor: 0x28de,
    product: 0x1205,
    touchpads: 2,
    ..NO_PAD
};
const SET: &str = "Set the Steam button";

struct Open {
    app: Rc<RefCell<App>>,
    home: Home,
    now: u64,
    _host: FakeHost,
}

impl Open {
    /// The page of a client with `stored` in its file, whose host takes
    /// `own_guide` or is older.
    fn new(stored: Option<&str>, takes: bool) -> Open {
        let host = FakeHost::start(move |r: &Req| {
            let answer = plain(false)(r);
            if r.path != "/api/v1/state" {
                return answer;
            }
            let mut st = state(vec![], vec![sandbox("stream-a", true, json!([]))]);
            if takes {
                st["host"]["own_guide"] = json!(true);
            }
            ok(st)
        });
        let home = Home::new("");
        let state = ClientState {
            steam_button: stored.map_or_else(Setting::default, |c| c.parse().expect("a setting")),
            ..signed_in(&host.base)
        };
        let mut c = Client::of(state, &home);
        c.until("the tiles", |a| !a.shown().is_empty());
        c.app.act(Action::Menu);
        let Some(Overlay::Menu(menu)) = &c.app.overlay else {
            panic!("the menu");
        };
        let at = menu.picks.iter().position(|p| *p == Pick::Controller);
        press(&mut c.app, at.expect("the entry"));
        assert!(matches!(c.app.page, Page::Steam(_)), "the page");
        Open {
            app: Rc::new(RefCell::new(c.app)),
            home,
            now: c.now,
            _host: host,
        }
    }

    fn act(&self, a: Action) {
        self.app.borrow_mut().act(a);
    }

    fn down(&self, b: Button) -> bool {
        self.app.borrow_mut().pad(1, b, true, &NO_PAD)
    }

    fn up(&self, b: Button) -> bool {
        self.app.borrow_mut().pad(1, b, false, &NO_PAD)
    }

    fn tick(&mut self, ms: u64) {
        self.now += ms;
        self.app.borrow_mut().tick(self.now);
    }

    /// Takes `buttons`, pressed one after the other and let go together.
    fn take(&self, buttons: &[Button]) {
        self.listen();
        for b in buttons {
            assert!(self.down(*b), "{b:?} is the page's");
        }
        for b in buttons {
            assert!(self.up(*b), "{b:?} is the page's");
        }
    }

    fn listen(&self) {
        for _ in 0..5 {
            self.act(Action::Move(Dir::Up));
        }
        self.act(Action::Move(Dir::Down));
        self.act(Action::Confirm);
        assert!(self.listens());
    }

    fn listens(&self) -> bool {
        matches!(&self.app.borrow().page, Page::Steam(p) if p.listens())
    }

    fn texts(&self) -> Vec<String> {
        let mut router = Router::new(Box::new(Shell::new(self.app.clone())));
        let frame = router.frame(1280.0, 0);
        frame.texts().into_iter().map(str::to_owned).collect()
    }

    fn says(&self, line: &str) -> bool {
        self.texts().iter().any(|t| t.contains(line))
    }

    /// The setting in the file, `None` for the default.
    fn saved(&self) -> Option<String> {
        let set = ClientState::load(&self.home.dirs().state_file()).steam_button;
        (set != Setting::default()).then(|| set.to_string())
    }
}

#[test]
fn test_a_button_is_taken_when_it_is_let_go() {
    covers!("F-RMT-10", "F-CLT-07");
    let page = Open::new(None, true);
    assert!(page.says("Steam: hold Select for 2 s") && page.says(SET));
    assert!(page.says("After a hold") && page.says("Hold time"));
    assert!(!page.says("Default"), "it is the default");
    // The press that began it belongs to no choice, nor does its release.
    page.listen();
    assert!(!page.up(South), "the router's");
    assert!(page.down(LeftPaddle1));
    assert!(page.says("L4"), "{:?}", page.texts());
    assert_eq!(page.saved(), None, "not before it is let go");
    assert!(page.up(LeftPaddle1));
    assert!(!page.listens());
    // When they count stays as the page shows it.
    assert_eq!(page.saved().as_deref(), Some("l4:hold=2000"));
    assert!(page.says("Steam: hold L4 for 2 s"), "{:?}", page.texts());
    // The pad is the page's again.
    assert!(!page.down(South) && !page.up(South));
}

#[test]
fn test_a_combination_is_what_was_held_together() {
    covers!("F-RMT-10");
    let page = Open::new(None, true);
    page.take(&[RightShoulder, LeftShoulder]);
    assert_eq!(page.saved().as_deref(), Some("l1+r1:hold=2000"));
    // Let go of one and press another: what was held last.
    page.listen();
    for (b, down) in [
        (Back, true),
        (LeftShoulder, true),
        (LeftShoulder, false),
        (North, true),
        (Back, false),
        (North, false),
    ] {
        let app = &page.app;
        assert!(app.borrow_mut().pad(1, b, down, &NO_PAD));
    }
    assert_eq!(page.saved().as_deref(), Some("select+y:hold=2000"));
    page.take(&[South, East, West, North]);
    assert_eq!(page.saved().as_deref(), Some("a+b+x+y:hold=2000"));
}

#[test]
fn test_when_they_count_is_set_beside_them() {
    covers!("F-RMT-10");
    let page = Open::new(Some("l4:hold=1000"), true);
    let right = || page.act(Action::Move(Dir::Right));
    let left = || page.act(Action::Move(Dir::Left));
    page.act(Action::Move(Dir::Down));
    page.act(Action::Move(Dir::Down));
    page.act(Action::Move(Dir::Down));
    left();
    left();
    assert_eq!(page.saved().as_deref(), Some("l4:hold=500"), "no less");
    for _ in 0..20 {
        right();
    }
    assert_eq!(page.saved().as_deref(), Some("l4:hold=5000"), "no more");
    left();
    page.act(Action::Move(Dir::Up));
    let never = "never reaches the game";
    assert!(!page.says(never));
    right();
    assert_eq!(page.saved().as_deref(), Some("l4:twice"));
    assert!(!page.says("Hold time") && !page.says(never));
    right();
    assert_eq!(page.saved().as_deref(), Some("off"));
    right();
    assert_eq!(page.saved().as_deref(), Some("l4:press"));
    assert!(page.says(never), "{:?}", page.texts());
    // Another button keeps the way, a combination never loses its parts.
    page.take(&[LeftPaddle1, RightPaddle1]);
    assert_eq!(page.saved().as_deref(), Some("l4+r4:press"));
    assert!(!page.says(never));
    // The way back to the hold is with its time.
    right();
    assert_eq!(page.saved().as_deref(), Some("l4+r4:hold=4500"));
}

/// Select held is a choice like any other, and no button at all is one too.
#[test]
fn test_no_button_opens_steam_where_it_is_set_so() {
    covers!("F-RMT-10");
    let page = Open::new(None, true);
    page.act(Action::Move(Dir::Down));
    page.act(Action::Move(Dir::Down));
    page.act(Action::Move(Dir::Right));
    assert_eq!(page.saved().as_deref(), Some("select:twice"));
    page.act(Action::Move(Dir::Right));
    assert_eq!(page.saved().as_deref(), Some("off"));
    assert!(page.says("Never") && page.says("No button is set for Steam."));
    assert!(!page.says("Hold time") && page.says("Default"));
    // On again it is the button it was, with its time.
    page.act(Action::Move(Dir::Left));
    page.act(Action::Move(Dir::Left));
    assert_eq!(page.saved(), None);
    assert!(!page.says("Default"), "{:?}", page.texts());

    // Also in a page opened while it is off, and a button taken then counts.
    let page = Open::new(Some("off"), true);
    page.take(&[RightPaddle1]);
    assert_eq!(page.saved().as_deref(), Some("r4:hold=2000"));
    page.act(Action::Move(Dir::Left));
    page.act(Action::Move(Dir::Left));
    assert_eq!(page.saved().as_deref(), Some("off"));
    page.act(Action::Move(Dir::Right));
    assert_eq!(page.saved().as_deref(), Some("r4:press"));
}

#[test]
fn test_what_the_pads_are_sent_as_is_set_first() {
    covers!("F-RMT-12", "F-CLT-07");
    let page = Open::new(None, true);
    let saved = || ClientState::load(&page.home.dirs().state_file()).controller;
    assert!(page.says("Sent as") && page.says("Automatic"));
    for (turn, controller, name) in [
        (Action::Confirm, Controller::Xbox, "Xbox"),
        (
            Action::Move(Dir::Right),
            Controller::PlayStation,
            "PlayStation",
        ),
        (Action::Confirm, Controller::Automatic, "Automatic"),
        (
            Action::Move(Dir::Left),
            Controller::PlayStation,
            "PlayStation",
        ),
        (Action::Move(Dir::Left), Controller::Xbox, "Xbox"),
    ] {
        page.act(turn);
        assert_eq!(saved(), controller);
        assert!(page.says(name), "{:?}", page.texts());
    }
    assert!(!page.listens());
    assert_eq!(page.saved(), None, "the Steam button stays");
}

#[test]
fn test_default_puts_select_held_back() {
    covers!("F-RMT-10");
    let page = Open::new(Some("l4:press"), true);
    assert!(page.says("Default"));
    for _ in 0..5 {
        page.act(Action::Move(Dir::Down));
    }
    page.act(Action::Confirm);
    assert_eq!(page.saved(), None);
    assert!(page.says("Steam: hold Select for 2 s") && !page.says("Default"));
    page.act(Action::Confirm);
    assert!(page.listens(), "the focus is on the row left");
    page.act(Action::Back);
    assert!(!page.listens(), "Escape ends it");
    page.act(Action::Back);
    assert!(matches!(page.app.borrow().page, Page::Tiles(_)));
}

#[test]
fn test_what_cannot_be_taken_is_said_and_changes_nothing() {
    covers!("F-RMT-10");
    let stored = Some("l4:press");
    for (buttons, traits, line) in [
        (
            &[Back, Start, LeftShoulder, RightShoulder][..],
            NO_PAD,
            "Select + Start + L1 + R1 opens the menu of the stream",
        ),
        (&[Guide], DECK, "belong to this device"),
        (&[Misc1], DECK, "belong to this device"),
        (&[Guide], NO_PAD, "opens Steam already"),
        (
            &[South, East, West, North, LeftShoulder],
            NO_PAD,
            "Up to four buttons",
        ),
        (&[Touchpad], NO_PAD, "cannot be taken"),
    ] {
        let page = Open::new(stored, true);
        page.listen();
        for b in buttons {
            page.app.borrow_mut().pad(1, *b, true, &traits);
        }
        assert!(page.says(line), "{buttons:?}: {:?}", page.texts());
        // The row never stands without a word.
        let waits = page.says("Waiting for a button");
        assert_eq!(waits, buttons.len() == 1, "{buttons:?}");
        for b in buttons {
            assert!(page.app.borrow_mut().pad(1, *b, false, &traits), "{b:?}");
        }
        assert!(!page.listens() && page.says(line), "{buttons:?}");
        assert_eq!(page.saved(), None, "the file was not written");
        let set = page.app.borrow().state.steam_button.to_string();
        assert_eq!(Some(set.as_str()), stored);
        // The next try starts without it.
        page.listen();
        assert!(!page.says(line));
    }
}

/// Three of the overlay's four are a choice; the fourth makes it the
/// overlay's.
#[test]
fn test_a_part_of_the_overlay_s_combination_is_a_choice() {
    covers!("F-RMT-10");
    let page = Open::new(None, true);
    page.take(&[Back, Start, LeftShoulder]);
    assert_eq!(page.saved().as_deref(), Some("select+start+l1:hold=2000"));
}

#[test]
fn test_listening_ends_by_itself() {
    covers!("F-RMT-10");
    let mut page = Open::new(None, true);
    page.listen();
    page.tick(9_000);
    assert!(page.listens());
    page.down(LeftPaddle1);
    page.tick(9_000);
    assert!(page.listens(), "from the last press");
    page.tick(1_100);
    assert!(!page.listens(), "a release that never came");
    assert_eq!(page.saved(), None);

    // The pad goes while its button is held: nothing is taken, and another
    // pad can be used.
    page.listen();
    page.down(LeftPaddle1);
    assert!(page.app.borrow_mut().pad(2, South, true, &NO_PAD));
    page.app.borrow_mut().pad_gone(1);
    assert!(page.listens() && !page.says("L4"), "{:?}", page.texts());
    assert_eq!(page.saved(), None);
    page.app.borrow_mut().pad(2, West, true, &NO_PAD);
    page.app.borrow_mut().pad(2, West, false, &NO_PAD);
    assert_eq!(page.saved().as_deref(), Some("x:hold=2000"));
}

/// While it listens no button does anything else, and none is named.
#[test]
fn test_the_buttons_are_the_page_s_only_while_it_listens() {
    covers!("F-RMT-10");
    let page = Open::new(None, true);
    assert!(!page.down(East) && !page.up(East));
    assert!(page.app.borrow().hints().has(Bind::Confirm));
    page.listen();
    let shown = page.app.borrow().hints();
    assert!(shown.has(Bind::Back), "for Escape");
    assert_eq!(
        shown.shown(Default::default()).count(),
        0,
        "no pad button is named"
    );
    page.take_nothing();
}

impl Open {
    fn take_nothing(&self) {
        self.act(Action::Move(Dir::Down));
        assert!(self.listens(), "a stick is no answer");
        self.act(Action::Confirm);
        assert!(!self.listens(), "a click elsewhere ends it");
        assert_eq!(self.saved(), None);
    }
}

#[test]
fn test_an_older_host_is_named_where_a_choice_is_set() {
    covers!("F-RMT-10");
    let line = "Select held opens Steam there as well";
    for (stored, takes, says) in [
        (None, false, false),
        (Some("off"), true, false),
        (Some("off"), false, true),
        (Some("l4:press"), true, false),
        (Some("l4:press"), false, true),
    ] {
        let page = Open::new(stored, takes);
        assert_eq!(page.says(line), says, "{stored:?} {takes}");
    }
}

#[test]
fn test_the_page_says_what_only_steam_reads() {
    covers!("F-RMT-10", "F-CLT-09");
    let page = Open::new(None, true);
    assert!(!page.says("Steam Input off"));
    page.app.borrow_mut().env.steams_pad = true;
    assert!(page.says("Steam Input off"));
    // An Xbox pad has none of what the line names.
    page.act(Action::Confirm);
    assert!(page.says("Xbox") && !page.says("Steam Input off"));
}
