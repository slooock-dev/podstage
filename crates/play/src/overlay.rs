//! The overlay over the picture: a menu (Disconnect, stats on or off, End
//! session on a hold), the stats chip and, over the first pictures, how to
//! open the menu, drawn with sdlui. The menu's
//! screen and the main loop share one state: the loop opens the menu and
//! takes the choice, the screen answers the input.

use std::cell::RefCell;
use std::rc::Rc;

use podstage_sdlui::chrome::Dialog;
use podstage_sdlui::input::Button as Pad;
use podstage_sdlui::theme::{FADE_MS, S16, S48, ease};
use podstage_sdlui::widgets::{Align, Button, Part, Text, color};
use podstage_sdlui::{Action, Bind, Frame, Hints, Id, List, Next, Rect, Screen, tr};

use crate::events::Choice;

/// Height of the stats chip over the picture.
const CHIP_H: f32 = 32.0;
/// How long the way back shows, and how long it takes to go.
const TIP_MS: u64 = 5000;
const TIP_OUT_MS: u64 = 1000;
/// Its text: larger than the figures, it has seconds to be read.
const TIP_TEXT: f32 = 19.0;
const ENTRIES: usize = 2;
const STATS_ENTRY: usize = 1;

/// The way back to the client over the first pictures.
#[derive(Clone, Copy)]
enum Tip {
    /// No picture yet.
    Waits,
    Shows {
        pad: bool,
        since: u64,
    },
    Gone,
}

impl Tip {
    /// How much of it shows at `now`, 0 to 1.
    fn opacity(since: u64, now: u64) -> f32 {
        let at = now.saturating_sub(since);
        let part = |ms: u64, of: u64| ms as f32 / of as f32;
        if at < TIP_MS {
            ease(part(at, FADE_MS))
        } else {
            1.0 - part(at - TIP_MS, TIP_OUT_MS).min(1.0)
        }
    }
}

struct State {
    lang: String,
    title: String,
    open: bool,
    stats: bool,
    line: String,
    choice: Option<Choice>,
    /// A final choice was made: the menu does not open again.
    chosen: bool,
    list: List,
    tip: Tip,
}

/// The main loop's handle of the overlay.
pub struct Hud(Rc<RefCell<State>>);

impl Hud {
    /// `title`: the sandbox. `stats`: the stats line shows from the start.
    pub fn new(lang: &str, title: &str, stats: bool) -> Hud {
        Hud(Rc::new(RefCell::new(State {
            lang: lang.to_owned(),
            title: title.to_owned(),
            open: false,
            stats,
            line: String::new(),
            choice: None,
            chosen: false,
            list: List::new(ENTRIES),
            tip: Tip::Waits,
        })))
    }

    /// The screen for a [`Router`](podstage_sdlui::Router).
    pub fn screen(&self) -> Box<dyn Screen> {
        Box::new(Menu(self.0.clone()))
    }

    /// Opens the menu on its first entry, unless a final choice was made.
    pub fn open(&self) {
        let mut s = self.0.borrow_mut();
        if !s.chosen {
            s.open = true;
            s.tip = Tip::Gone;
            s.list.set_focus(0);
        }
    }

    pub fn is_open(&self) -> bool {
        self.0.borrow().open
    }

    /// A picture is on the screen: the first one starts the way back, the
    /// buttons with a `pad`, else the keys. True: the overlay changed.
    pub fn pictured(&self, pad: bool, now: u64) -> bool {
        let mut s = self.0.borrow_mut();
        let first = matches!(s.tip, Tip::Waits);
        if first {
            s.tip = Tip::Shows { pad, since: now };
        }
        first
    }

    /// Something on it moves: the loop looks more often.
    pub fn moves(&self) -> bool {
        let s = self.0.borrow();
        s.open || matches!(s.tip, Tip::Shows { .. })
    }

    pub fn stats(&self) -> bool {
        self.0.borrow().stats
    }

    /// Anything to draw over the picture.
    pub fn visible(&self) -> bool {
        let s = self.0.borrow();
        s.open || s.stats || matches!(s.tip, Tip::Shows { .. })
    }

    pub fn set_line(&self, line: String) {
        self.0.borrow_mut().line = line;
    }

    /// The final choice, once.
    pub fn take_choice(&self) -> Option<Choice> {
        self.0.borrow_mut().choice.take()
    }
}

struct Menu(Rc<RefCell<State>>);

impl Menu {
    /// The open menu's binds; closed it takes none.
    fn hints_of(s: &State) -> Hints {
        let h = Hints::new(&s.lang);
        if !s.open {
            return h;
        }
        h.on(Bind::Confirm, tr(&s.lang, "Select", &[]))
            .on(Bind::Back, tr(&s.lang, "Close", &[]))
            .hidden(Bind::Menu)
            .on(Bind::Hold, tr(&s.lang, "End session", &[]))
    }

    fn choose(&self, choice: Choice) -> Next {
        let mut s = self.0.borrow_mut();
        (s.choice, s.chosen, s.open) = (Some(choice), true, false);
        Next::Redraw
    }
}

/// A line in a capsule over the picture.
fn chip(f: &mut Frame, y: f32, align: Align, text: Text) {
    let chip = Part::Pill {
        text: text.color(color::TEXT),
        tint: color::SURFACE,
        dot: None,
    };
    let row = Rect::new(S16, y, f.width() - 2.0 * S16, CHIP_H);
    f.inline(row, align, vec![chip]);
}

impl Menu {
    /// The way back while its time runs. The frame after it draws nothing
    /// and ends it, so none of it stays on a still picture.
    fn tip(&self, f: &mut Frame) {
        let mut s = self.0.borrow_mut();
        let Tip::Shows { pad, since } = s.tip else {
            return;
        };
        if f.now().saturating_sub(since) >= TIP_MS + TIP_OUT_MS {
            s.tip = Tip::Gone;
            return;
        }
        let text = if pad {
            tr(
                &s.lang,
                "Back to the client: hold Select + Start + L1 + R1",
                &[],
            )
        } else {
            tr(&s.lang, "Back to the client: Ctrl + Alt + Shift + M", &[])
        };
        f.animate();
        f.faded(Tip::opacity(since, f.now()), |f| {
            let y = f.height() - S48 - CHIP_H;
            chip(f, y, Align::Center, Text::new(text).size(TIP_TEXT));
        });
    }
}

impl Screen for Menu {
    /// Closed: the stats chip over the picture while stats are on, and the
    /// way back over the first pictures. Open:
    /// the panel over the scrim with the session, its figures, the rows,
    /// End session on a hold and the hints at its foot.
    fn view(&self, f: &mut Frame) {
        self.tip(f);
        let s = self.0.borrow();
        if !s.open {
            if s.stats && !s.line.is_empty() {
                chip(f, S16, Align::Left, Text::caption(&*s.line));
            }
            return;
        }
        f.scrim();
        let stats = if s.stats {
            tr(&s.lang, "Hide stats", &[])
        } else {
            tr(&s.lang, "Show stats", &[])
        };
        let rows = [tr(&s.lang, "Disconnect", &[]), stats];
        let buttons: Vec<Button> = rows
            .into_iter()
            .enumerate()
            .map(|(i, label)| Button::new(label).focused(i == s.list.focus()))
            .collect();
        let hold = tr(&s.lang, "End session", &[]);
        let hints = Menu::hints_of(&s);
        f.dialog(&Dialog {
            title: &s.title,
            caption: &s.line,
            buttons: &buttons,
            hold: Some(&hold),
            hints: Some(&hints),
            ..Dialog::default()
        });
    }

    fn hints(&self) -> Option<Hints> {
        Some(Menu::hints_of(&self.0.borrow()))
    }

    fn on(&mut self, a: Action) -> Next {
        if !self.0.borrow().open {
            return Next::Stay;
        }
        match a {
            Action::Confirm => {
                let at = self.0.borrow().list.focus();
                if at == STATS_ENTRY {
                    let mut s = self.0.borrow_mut();
                    s.stats = !s.stats;
                    Next::Redraw
                } else {
                    self.choose(Choice::Disconnect)
                }
            }
            Action::Hold(Pad::Y) => self.choose(Choice::EndSession),
            Action::Back | Action::Menu => {
                self.0.borrow_mut().open = false;
                Next::Redraw
            }
            Action::Move(d) => {
                self.0.borrow_mut().list.go(d);
                Next::Redraw
            }
            Action::Text(_) => Next::Stay,
        }
    }

    fn point(&mut self, id: Id) {
        if id < ENTRIES {
            self.0.borrow_mut().list.set_focus(id);
        }
    }
}
