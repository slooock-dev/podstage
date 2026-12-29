//! The overlay over the picture: a menu (Disconnect, stats on or off, End
//! session on a hold) and the stats chip, drawn with sdlui. The menu's
//! screen and the main loop share one state: the loop opens the menu and
//! takes the choice, the screen answers the input.

use std::cell::RefCell;
use std::rc::Rc;

use podstage_sdlui::chrome::Dialog;
use podstage_sdlui::input::Button as Pad;
use podstage_sdlui::theme::S16;
use podstage_sdlui::widgets::{Align, Button, Part, Text, color};
use podstage_sdlui::{Action, Bind, Frame, Hints, Id, List, Next, Rect, Screen, tr};

use crate::events::Choice;

/// Height of the stats chip over the picture.
const CHIP_H: f32 = 32.0;
const ENTRIES: usize = 2;
const STATS_ENTRY: usize = 1;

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
            s.list.set_focus(0);
        }
    }

    pub fn is_open(&self) -> bool {
        self.0.borrow().open
    }

    pub fn stats(&self) -> bool {
        self.0.borrow().stats
    }

    /// Anything to draw over the picture.
    pub fn visible(&self) -> bool {
        let s = self.0.borrow();
        s.open || s.stats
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

impl Screen for Menu {
    /// Closed: the stats chip over the picture while stats are on. Open:
    /// the panel over the scrim with the session, its figures, the rows,
    /// End session on a hold and the hints at its foot.
    fn view(&self, f: &mut Frame) {
        let s = self.0.borrow();
        if !s.open {
            if s.stats && !s.line.is_empty() {
                let chip = Part::Pill {
                    text: Text::caption(&*s.line).color(color::TEXT),
                    tint: color::SURFACE,
                    dot: None,
                };
                let row = Rect::new(S16, S16, f.width() - 2.0 * S16, CHIP_H);
                f.inline(row, Align::Left, vec![chip]);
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
