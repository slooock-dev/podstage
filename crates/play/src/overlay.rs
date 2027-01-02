//! The overlay over the picture: a menu (Disconnect, stats on or off, End
//! session on a hold), the stats chip and, over the first pictures, how to
//! open the menu, drawn with sdlui. The menu's
//! screen and the main loop share one state: the loop opens the menu and
//! takes the choice, the screen answers the input.
//!
//! Another device that wants to stream beside this one shows as a line over
//! the picture, one that does as a mark. Both take no input: a button
//! pressed in the game lets nobody in. The answer is an entry of the menu,
//! below the usual ones, and the menu opens on its first entry as always.

use std::cell::RefCell;
use std::rc::Rc;

use podstage_proto::host::Sends;
use podstage_proto::host::beside::{ASK_S, Beside, Over, ToClient, ToHost};
use podstage_sdlui::chrome::Dialog;
use podstage_sdlui::input::Button as Pad;
use podstage_sdlui::steam_button::Choice as SteamButton;
use podstage_sdlui::theme::{FADE_MS, S8, S16, S48, ease};
use podstage_sdlui::widgets::{Align, Button, Part, Text, color};
use podstage_sdlui::{Action, Bind, Frame, Hints, Id, List, Next, Rect, Screen, tr};

use crate::events::Choice;
use crate::slow::{self, Cause};

/// Height of the stats chip over the picture.
const CHIP_H: f32 = 32.0;
/// How long the way back shows, and how long it takes to go.
const TIP_MS: u64 = 5000;
const TIP_OUT_MS: u64 = 1000;
/// Its text: larger than the figures, it has seconds to be read.
const TIP_TEXT: f32 = 19.0;
/// How long a question waits for its answer.
const ASK_MS: u64 = ASK_S * 1000;
/// More of a device's name does not fit a line over the picture.
const NAME: usize = 40;

/// The menu's rows, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Disconnect,
    Stats,
    /// Ends the stream beside this one.
    EndBeside,
    /// The answers to question `id`, and to no later one.
    LetIn(u64),
    Refuse(u64),
}

/// Another device asks to stream beside this one.
struct Asked {
    id: u64,
    by: Beside,
    since: u64,
}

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
    slow: Option<Cause>,
    /// The stream lowers its bitrate on a bad network.
    lowers: bool,
    choice: Option<Choice>,
    /// A final choice was made: the menu does not open again.
    chosen: bool,
    /// The rows of the open menu; none comes while it is open, so the focus
    /// stays on the row it is on.
    entries: Vec<Entry>,
    list: List,
    tip: Tip,
    steam: Option<SteamButton>,
    asked: Option<Asked>,
    /// Who streams beside this one.
    beside: Option<Beside>,
    answer: Option<ToHost>,
    /// This device streams beside another.
    guest: bool,
}

impl State {
    fn label(&self, entry: Entry) -> String {
        let lang = &self.lang;
        match entry {
            Entry::Disconnect => tr(lang, "Disconnect", &[]),
            Entry::Stats if self.stats => tr(lang, "Hide stats", &[]),
            Entry::Stats => tr(lang, "Show stats", &[]),
            Entry::EndBeside => tr(lang, "Disconnect the second device", &[]),
            Entry::LetIn(_) => tr(lang, "Let it in", &[]),
            Entry::Refuse(_) => tr(lang, "Refuse", &[]),
        }
    }

    /// The rows that hold now.
    fn rows(&self) -> Vec<Entry> {
        let mut rows = vec![Entry::Disconnect, Entry::Stats];
        rows.extend(self.beside.as_ref().map(|_| Entry::EndBeside));
        if let Some(asked) = &self.asked {
            rows.extend([Entry::LetIn(asked.id), Entry::Refuse(asked.id)]);
        }
        rows
    }

    /// Takes the rows out of the open menu that no longer hold. A focus on
    /// one of them goes to the figures: a press meant for that row ends
    /// nothing.
    fn prune(&mut self) {
        let hold = self.rows();
        if self.entries.iter().all(|e| hold.contains(e)) {
            return;
        }
        let focused = self.entries.get(self.list.focus()).copied();
        self.entries.retain(|e| hold.contains(e));
        let row = |of: Entry| self.entries.iter().position(|e| *e == of);
        let at = focused.and_then(row).or_else(|| row(Entry::Stats));
        self.list = List::new(self.entries.len());
        self.list.set_focus(at.unwrap_or(0));
    }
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
            slow: None,
            lowers: false,
            choice: None,
            chosen: false,
            entries: Vec::new(),
            list: List::new(0),
            tip: Tip::Waits,
            steam: None,
            asked: None,
            beside: None,
            answer: None,
            guest: false,
        })))
    }

    /// The Steam button of this device's own, which the way back names too.
    pub fn with_steam(self, steam: Option<SteamButton>) -> Hud {
        self.0.borrow_mut().steam = steam;
        self
    }

    /// Whether the stream lowers its bitrate on a bad network by itself.
    pub fn with_lowering(self, lowers: bool) -> Hud {
        self.0.borrow_mut().lowers = lowers;
        self
    }

    /// With `guest`, another device plays the session: no End session, and
    /// nobody asks this one.
    pub fn beside(self, guest: bool) -> Hud {
        self.0.borrow_mut().guest = guest;
        self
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
            s.entries = s.rows();
            s.list = List::new(s.entries.len());
            s.list.set_focus(0);
        }
    }

    /// What the host says about a device beside another, at `now`. Why this
    /// stream ends, when it is the one beside.
    pub fn hears(&self, message: ToClient, now: u64) -> Option<Over> {
        let mut s = self.0.borrow_mut();
        match message {
            ToClient::Over(why) => return Some(why),
            _ if s.guest => {}
            ToClient::Ask { id, name, sends } => {
                let by = shown(Beside { name, sends });
                let since = now;
                s.asked = Some(Asked { id, by, since });
            }
            ToClient::Beside(beside) => s.beside = beside.map(shown),
        }
        s.prune();
        None
    }

    /// The question's time is over at `now`. True: it was on the screen.
    pub fn lapse(&self, now: u64) -> bool {
        let mut s = self.0.borrow_mut();
        let late = |a: &mut Asked| now.saturating_sub(a.since) >= ASK_MS;
        let over = s.asked.take_if(late).is_some();
        if over {
            s.prune();
        }
        over
    }

    /// What the menu says to the host, once.
    pub fn take_answer(&self) -> Option<ToHost> {
        self.0.borrow_mut().answer.take()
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
        let beside = s.asked.is_some() || s.beside.is_some();
        s.open || s.stats || beside || matches!(s.tip, Tip::Shows { .. })
    }

    pub fn set_line(&self, line: String) {
        self.0.borrow_mut().line = line;
    }

    /// What holds the stream up: a line of the open menu.
    pub fn set_slow(&self, slow: Option<Cause>) {
        self.0.borrow_mut().slow = slow;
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
        let h = h
            .on(Bind::Confirm, tr(&s.lang, "Select", &[]))
            .on(Bind::Back, tr(&s.lang, "Close", &[]))
            .hidden(Bind::Menu);
        if s.guest {
            return h;
        }
        h.on(Bind::Hold, tr(&s.lang, "End session", &[]))
    }

    fn choose(&self, choice: Choice) -> Next {
        let mut s = self.0.borrow_mut();
        (s.choice, s.chosen, s.open) = (Some(choice), true, false);
        Next::Redraw
    }

    /// The menu's word to the host; it closes.
    fn say(&self, message: ToHost) -> Next {
        let mut s = self.0.borrow_mut();
        if let ToHost::Answer { id, .. } = message {
            s.asked.take_if(|a| a.id == id);
        }
        (s.answer, s.open) = (Some(message), false);
        Next::Redraw
    }
}

/// Its name as it fits a line: the service took it from the register, where
/// a device names itself.
fn shown(beside: Beside) -> Beside {
    let name = beside.name.chars().filter(|c| !c.is_control());
    Beside {
        name: name.take(NAME).collect(),
        ..beside
    }
}

/// Who is there, for the mark.
fn mark(lang: &str, beside: &Beside) -> String {
    let name = [("name", beside.name.as_str())];
    match beside.sends {
        Sends::Watch => tr(lang, "{name} watches", &name),
        Sends::Pads => tr(lang, "{name} plays along", &name),
    }
}

/// What the other device wants. One with pads reaches everything a pad does,
/// Steam's own screens included.
fn wants(lang: &str, by: &Beside) -> String {
    let name = [("name", by.name.as_str())];
    match by.sends {
        Sends::Watch => tr(lang, "{name} wants to watch", &name),
        Sends::Pads => tr(
            lang,
            "{name} wants to play along and use Steam with its gamepads",
            &name,
        ),
    }
}

fn way_to_answer(lang: &str) -> String {
    tr(
        lang,
        "Answer in the menu: hold Select + Start + L1 + R1 or press Ctrl + Alt + Shift + M",
        &[],
    )
}

/// A line in a capsule over the picture, with a dot for what goes on.
fn chip(f: &mut Frame, y: f32, align: Align, text: Text, dot: Option<color::Paint>) {
    let chip = Part::Pill {
        text: text.color(color::TEXT),
        tint: color::SURFACE,
        dot,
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
            let mut y = f.height() - S48 - CHIP_H;
            let mut line = |f: &mut Frame, text| {
                chip(f, y, Align::Center, Text::new(text).size(TIP_TEXT), None);
                y -= CHIP_H + S8;
            };
            line(f, text);
            if let Some(steam) = s.steam.filter(|_| pad) {
                line(f, steam.says(&s.lang));
            }
        });
    }
}

impl Screen for Menu {
    /// Closed: the stats chip over the picture while stats are on, and the
    /// way back over the first pictures. Open:
    /// the panel over the scrim with the session, its figures, another
    /// device that asks or is there, what holds the stream up, the rows,
    /// End session on a hold and the hints at its foot.
    fn view(&self, f: &mut Frame) {
        self.tip(f);
        let s = self.0.borrow();
        if !s.open {
            if s.stats && !s.line.is_empty() {
                chip(f, S16, Align::Left, Text::caption(&*s.line), None);
            }
            if let Some(beside) = &s.beside {
                let text = Text::caption(mark(&s.lang, beside));
                chip(f, S16, Align::Right, text, Some(color::ACCENT.into()));
            }
            if let Some(asked) = &s.asked {
                // Below the chips of the first line, which it would cover. Two
                // lines: a chip is cut at both ends where it is too long.
                let mut y = S16;
                for text in [wants(&s.lang, &asked.by), way_to_answer(&s.lang)] {
                    y += CHIP_H + S8;
                    chip(f, y, Align::Center, Text::new(text).size(TIP_TEXT), None);
                }
            }
            return;
        }
        f.scrim();
        let asks = |e: &Entry| matches!(e, Entry::LetIn(_));
        let asked = s.asked.as_ref().filter(|_| s.entries.iter().any(asks));
        let asked = asked.map(|a| (wants(&s.lang, &a.by), color::TEXT));
        let there = s.beside.as_ref();
        let there = there.map(|b| (mark(&s.lang, b), color::TEXT));
        let slow = s
            .slow
            .map(|c| (slow::sentence(&s.lang, c, s.lowers), color::WARNING));
        let lines: Vec<_> = [asked, there, slow].into_iter().flatten().collect();
        let buttons: Vec<Button> = s
            .entries
            .iter()
            .enumerate()
            .map(|(i, entry)| Button::new(s.label(*entry)).focused(i == s.list.focus()))
            .collect();
        let hold = (!s.guest).then(|| tr(&s.lang, "End session", &[]));
        let hints = Menu::hints_of(&s);
        f.dialog(&Dialog {
            title: &s.title,
            caption: &s.line,
            lines: &lines,
            buttons: &buttons,
            hold: hold.as_deref(),
            hints: Some(&hints),
            // All it has to say at once needs lower rows on a small screen.
            whole: true,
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
                let entry = {
                    let s = self.0.borrow();
                    s.entries.get(s.list.focus()).copied()
                };
                match entry {
                    Some(Entry::Disconnect) => self.choose(Choice::Disconnect),
                    Some(Entry::Stats) => {
                        let mut s = self.0.borrow_mut();
                        s.stats = !s.stats;
                        Next::Redraw
                    }
                    Some(Entry::EndBeside) => self.say(ToHost::End),
                    Some(Entry::LetIn(id)) => self.say(ToHost::Answer { id, allow: true }),
                    Some(Entry::Refuse(id)) => self.say(ToHost::Answer { id, allow: false }),
                    None => Next::Stay,
                }
            }
            Action::Hold(Pad::Y) if !self.0.borrow().guest => self.choose(Choice::EndSession),
            Action::Hold(_) => Next::Stay,
            Action::Back | Action::Menu => {
                self.0.borrow_mut().open = false;
                Next::Redraw
            }
            Action::Move(d) => {
                self.0.borrow_mut().list.go(d);
                Next::Redraw
            }
            Action::Press(_) | Action::Extra | Action::Jump(_) | Action::Text(_) => Next::Stay,
        }
    }

    fn point(&mut self, id: Id) {
        let mut s = self.0.borrow_mut();
        if id < s.entries.len() {
            s.list.set_focus(id);
        }
    }
}
