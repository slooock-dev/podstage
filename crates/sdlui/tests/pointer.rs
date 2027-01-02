//! The pointer, the redraw gate and pictures, without a window.

use std::cell::RefCell;
use std::rc::Rc;

use podstage_sdlui::input::{Key, PadButton, Raw, StickAxis};
use podstage_sdlui::theme::FOCUS_MS;
use podstage_sdlui::widgets::{self, Frame, Image};
use podstage_sdlui::{Action, Id, List, Next, Rect, Router, Screen};

fn pad(button: PadButton, down: bool) -> Raw {
    Raw::Pad {
        pad: 1,
        button,
        down,
    }
}

fn key(key: Key, down: bool) -> Raw {
    Raw::Key {
        key,
        down,
        repeat: false,
    }
}

/// What a screen saw.
type Log = Rc<RefCell<Vec<String>>>;

struct Probe {
    name: &'static str,
    log: Log,
}

impl Screen for Probe {
    fn view(&self, f: &mut Frame) {
        let ok = widgets::Button::new("Ok");
        f.button(Rect::new(0.0, 0.0, 100.0, 64.0), 7, &ok);
        f.hold_button(Rect::new(0.0, 100.0, 100.0, 64.0), "Stop");
    }

    fn on(&mut self, a: Action) -> Next {
        self.log.borrow_mut().push(format!("{} {a:?}", self.name));
        match a {
            Action::Menu => Next::Push(Box::new(Probe {
                name: "menu",
                log: self.log.clone(),
            })),
            Action::Back => Next::Pop,
            _ => Next::Stay,
        }
    }

    fn point(&mut self, id: Id) {
        self.log
            .borrow_mut()
            .push(format!("{} point {id}", self.name));
    }
}

fn probe() -> (Router, Log) {
    let log = Log::default();
    let router = Router::new(Box::new(Probe {
        name: "home",
        log: log.clone(),
    }));
    (router, log)
}

fn taken(log: &Log) -> Vec<String> {
    log.borrow_mut().drain(..).collect()
}

fn tap(r: &mut Router, x: f32, y: f32, now: u64) {
    r.input(Raw::PointerDown { x, y }, now);
    r.input(Raw::PointerUp { x, y }, now + 50);
}

#[test]
fn a_tap_confirms_the_widget_under_it_and_a_hold_button_needs_the_hold() {
    let (mut r, log) = probe();
    r.frame(1280.0, 0);
    tap(&mut r, 10.0, 10.0, 0);
    assert_eq!(taken(&log), ["home point 7", "home Confirm"]);
    // Released elsewhere, or beside every widget: nothing.
    r.input(Raw::PointerDown { x: 10.0, y: 10.0 }, 100);
    r.input(Raw::PointerUp { x: 500.0, y: 10.0 }, 150);
    tap(&mut r, 500.0, 500.0, 200);
    assert!(taken(&log).is_empty());

    // A tap on a hold button does nothing and never focuses it.
    tap(&mut r, 10.0, 110.0, 300);
    r.tick(5000);
    assert!(taken(&log).is_empty());
    r.input(Raw::PointerDown { x: 10.0, y: 110.0 }, 6000);
    r.tick(7000);
    assert_eq!(taken(&log), ["home Hold(Y)"]);
    r.input(Raw::PointerUp { x: 10.0, y: 110.0 }, 7100);
    assert!(taken(&log).is_empty());
    // Sliding off ends the hold.
    r.input(Raw::PointerDown { x: 10.0, y: 110.0 }, 8000);
    r.input(Raw::PointerMove { x: 500.0, y: 110.0 }, 8100);
    r.tick(9500);
    assert!(taken(&log).is_empty());
}

#[test]
fn a_screen_change_ends_a_running_hold() {
    let (mut r, log) = probe();
    r.frame(1280.0, 0);
    r.input(pad(PadButton::North, true), 0);
    r.input(pad(PadButton::Start, true), 500);
    assert_eq!(taken(&log), ["home Press(Y)", "home Menu"]);
    // The hold began on the screen below: it must not act on this one.
    r.tick(2000);
    assert!(taken(&log).is_empty());
    // A tap before the new screen drew hits nothing of the old one.
    tap(&mut r, 10.0, 10.0, 2100);
    assert!(taken(&log).is_empty());
    assert!(r.input(pad(PadButton::East, true), 2200));
    assert_eq!(taken(&log), ["menu Back"]);
    // The last screen gone ends the loop.
    assert!(!r.input(key(Key::Escape, true), 2300));
}

#[test]
fn a_picture_is_cropped_to_the_centre() {
    let square = Rect::new(0.0, 0.0, 100.0, 100.0);
    assert_eq!(
        widgets::cover(200, 100, square),
        Rect::new(50.0, 0.0, 100.0, 100.0)
    );
    assert_eq!(
        widgets::cover(100, 200, square),
        Rect::new(0.0, 50.0, 100.0, 100.0)
    );
}

/// A screen of 20 rows, three of them visible.
struct Rows {
    list: Rc<RefCell<List>>,
    log: Log,
    stale: Rc<std::cell::Cell<bool>>,
}

const ROWS_AREA: Rect = Rect::new(0.0, 0.0, 400.0, 220.0);

impl Screen for Rows {
    fn view(&self, f: &mut Frame) {
        let items: Vec<String> = (0..20).map(|i| format!("row {i}")).collect();
        f.list(ROWS_AREA, 100, &self.list.borrow(), &items);
        f.hold_button(Rect::new(500.0, 0.0, 100.0, 64.0), "Stop");
    }

    fn on(&mut self, a: Action) -> Next {
        if let Action::Move(d) = a {
            self.list.borrow_mut().go(d);
        }
        self.log.borrow_mut().push(format!("{a:?}"));
        Next::Stay
    }

    fn point(&mut self, id: Id) {
        self.list.borrow_mut().set_focus(id - 100);
    }

    fn tick(&mut self, _now: u64) -> Next {
        if self.stale.take() {
            Next::Redraw
        } else {
            Next::Stay
        }
    }
}

struct RowsFix {
    r: Router,
    list: Rc<RefCell<List>>,
    log: Log,
    stale: Rc<std::cell::Cell<bool>>,
}

fn rows() -> RowsFix {
    let list = Rc::new(RefCell::new(List::new(20)));
    let log = Log::default();
    let stale = Rc::new(std::cell::Cell::new(false));
    let mut r = Router::new(Box::new(Rows {
        list: list.clone(),
        log: log.clone(),
        stale: stale.clone(),
    }));
    r.frame(1280.0, 0);
    RowsFix {
        r,
        list,
        log,
        stale,
    }
}

fn visible(list: &List) -> Vec<usize> {
    let cells = list.cells(ROWS_AREA, 64.0, 12.0);
    cells.iter().map(|(i, _)| *i).collect()
}

#[test]
fn the_wheel_reaches_every_row_and_keeps_it_in_view() {
    let mut x = rows();
    for _ in 0..19 {
        x.r.input(Raw::Wheel { y: -1.0 }, 0);
        x.r.frame(1280.0, 0);
    }
    assert_eq!(x.list.borrow().focus(), 19);
    assert_eq!(visible(&x.list.borrow()), [17, 18, 19]);
    // Parts of a notch add up; upwards the other way.
    x.r.input(Raw::Wheel { y: 0.5 }, 0);
    assert_eq!(x.list.borrow().focus(), 19);
    x.r.input(Raw::Wheel { y: 0.5 }, 0);
    assert_eq!(x.list.borrow().focus(), 18);
    // The window of visible rows moves only when the focus leaves it.
    assert_eq!(visible(&x.list.borrow()), [17, 18, 19]);
    x.r.input(Raw::Wheel { y: f32::NAN }, 0);
    x.r.input(Raw::Wheel { y: -1.0 }, 0);
    assert_eq!(x.list.borrow().focus(), 19);
}

#[test]
fn a_touch_drag_scrolls_and_does_not_tap() {
    let mut x = rows();
    x.r.input(Raw::PointerDown { x: 10.0, y: 200.0 }, 0);
    // Finger up, content up: the focus goes down, one row per row height.
    x.r.input(Raw::PointerMove { x: 10.0, y: 40.0 }, 10);
    assert_eq!(x.list.borrow().focus(), 2);
    x.r.input(Raw::PointerMove { x: 10.0, y: -300.0 }, 20);
    assert_eq!(x.list.borrow().focus(), 6);
    x.r.input(Raw::PointerUp { x: 10.0, y: -300.0 }, 30);
    assert!(!taken(&x.log).contains(&"Confirm".to_owned()));
    // And back down.
    x.r.frame(1280.0, 40);
    x.r.input(Raw::PointerDown { x: 10.0, y: 10.0 }, 40);
    x.r.input(Raw::PointerMove { x: 10.0, y: 170.0 }, 50);
    x.r.input(Raw::PointerUp { x: 10.0, y: 170.0 }, 60);
    assert_eq!(x.list.borrow().focus(), 4);
    assert!(!taken(&x.log).contains(&"Confirm".to_owned()));
    // A drag that begins on a hold button scrolls nothing.
    x.r.input(Raw::PointerDown { x: 510.0, y: 10.0 }, 100);
    x.r.input(Raw::PointerMove { x: 510.0, y: 400.0 }, 110);
    assert_eq!(x.list.borrow().focus(), 4);
    x.r.tick(2000);
    assert!(taken(&x.log).is_empty());
}

#[test]
fn pointer_motion_moves_the_focus_without_scrolling() {
    let mut x = rows();
    x.list.borrow_mut().set_focus(10);
    x.r.frame(1280.0, 0);
    assert_eq!(visible(&x.list.borrow()), [8, 9, 10]);
    // Over the first visible row, then tapping it: the rows stay put.
    x.r.input(Raw::PointerMove { x: 10.0, y: 10.0 }, 0);
    assert_eq!(x.list.borrow().focus(), 8);
    x.r.frame(1280.0, 0);
    tap(&mut x.r, 10.0, 10.0, 0);
    assert_eq!(x.list.borrow().focus(), 8);
    assert_eq!(visible(&x.list.borrow()), [8, 9, 10]);
    // A hold that ran is not for the row the pointer then moves to.
    x.r.input(pad(PadButton::North, true), 100);
    x.r.input(Raw::PointerMove { x: 10.0, y: 90.0 }, 200);
    taken(&x.log);
    x.r.tick(2000);
    assert!(taken(&x.log).is_empty());
}

/// A menu that opens frees the pointer, and the desktop names its place once:
/// that is no movement, and the focus stays on the first entry.
#[test]
fn a_pointer_that_rests_takes_no_focus_after_a_reset() {
    let (mut r, log) = probe();
    r.frame(1280.0, 0);
    r.reset();
    let to = |x, y| Raw::PointerMove { x, y };
    r.input(to(10.0, 10.0), 100);
    r.input(to(10.0, 10.0), 110);
    r.input(to(12.0, 11.0), 120);
    assert!(taken(&log).is_empty(), "it rests");
    r.input(to(30.0, 12.0), 200);
    assert_eq!(taken(&log), ["home point 7"], "it moves");
    // A press needs no movement before it.
    r.reset();
    tap(&mut r, 10.0, 10.0, 300);
    assert_eq!(taken(&log), ["home point 7", "home Confirm"]);
}

#[test]
fn an_idle_screen_is_not_drawn_again() {
    let mut x = rows();
    assert!(!x.r.redraw_due(10_000));
    // Input that does nothing draws nothing.
    x.r.input(
        Raw::Stick {
            pad: 1,
            axis: StickAxis::X,
            value: 500,
        },
        100,
    );
    x.r.input(Raw::PointerMove { x: 900.0, y: 700.0 }, 110);
    x.r.tick(120);
    assert!(!x.r.redraw_due(10_000));
    // An action draws, and again while the focus eases in, not faster than
    // the frame rate; then nothing more.
    x.r.input(key(Key::Down, true), 200);
    assert!(x.r.redraw_due(200));
    x.r.frame(1280.0, 200);
    x.r.input(key(Key::Down, true), 201);
    assert!(!x.r.redraw_due(201));
    assert!(x.r.redraw_due(240));
    x.r.frame(1280.0, 240);
    assert!(x.r.redraw_due(273), "the focus eases in");
    x.r.frame(1280.0, 240 + FOCUS_MS);
    assert!(!x.r.redraw_due(10_000));
    // What the screen says changed by itself.
    x.stale.set(true);
    x.r.tick(400);
    assert!(x.r.redraw_due(400));
    x.r.frame(1280.0, 400);
    // A running hold moves; its end is drawn once more.
    x.r.input(pad(PadButton::North, true), 1000);
    x.r.frame(1280.0, 1040);
    assert!(x.r.redraw_due(1080));
    x.r.frame(1280.0, 1080);
    x.r.input(pad(PadButton::North, false), 1100);
    assert!(x.r.redraw_due(1140));
    x.r.frame(1280.0, 1140);
    assert!(!x.r.redraw_due(10_000));
}

#[test]
fn a_picture_above_the_size_limit_is_refused() {
    let png = |w: u32, h: u32| {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Grayscale);
        let mut wr = enc.write_header().unwrap();
        wr.write_image_data(&vec![0; (w * h) as usize]).unwrap();
        wr.finish().unwrap();
        out
    };
    assert!(Image::from_png(&png(4096, 1)).is_ok());
    assert!(Image::from_png(&png(4097, 1)).is_err());
    assert!(Image::from_png(&png(1, 4097)).is_err());
    assert!(Image::from_png(&png(20_000, 800)).is_err());
}
