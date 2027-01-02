//! The Controller page (F-RMT-10, F-RMT-12): what every session sees this
//! device's pads as, the pad buttons that open Steam there, and when they
//! count. While it listens the pad's
//! buttons are its own ([`App::pad`]): they are shown while held and taken
//! once all are let go. Each change is saved at once.

use podstage_proto::api::State;
use podstage_sdlui::controller::Controller;
use podstage_sdlui::sdl3::gamepad::Button as PadButton;
use podstage_sdlui::steam::{Origin, Traits};
use podstage_sdlui::steam_button::{
    Buttons, Choice, HOLD_MS, HOLD_STEP_MS, How, MOST, Setting, seconds,
};
use podstage_sdlui::theme::{S8, S12};
use podstage_sdlui::widgets::{Button, color};
use podstage_sdlui::{Action, Bind, Dir, Frame, Hints, Id, Rect, tr};

use super::stream::setting;
use super::{App, Page, SECONDARY_H, Tiles, column, heading_at, left, paragraph, step};

/// Listening ends this long after the last button: a pad that Steam took in
/// between sends no release.
const LISTENS_MS: u64 = 10_000;

pub struct SteamPage {
    pub focus: usize,
    /// The time of a hold, kept while another way is set.
    hold_ms: u32,
    /// The buttons, kept while none opens Steam.
    buttons: Buttons,
    listening: Option<Listening>,
    /// What the last buttons were not taken for.
    refused: Option<Refused>,
    /// The tiles it was opened from, shown again by Back.
    tiles: Tiles,
}

impl SteamPage {
    fn new(set: Setting, tiles: Tiles) -> SteamPage {
        let mut page = SteamPage {
            focus: 0,
            hold_ms: 0,
            buttons: Buttons::default(),
            listening: None,
            refused: None,
            tiles,
        };
        page.keep(Choice::default());
        page.keep(set.0.unwrap_or_default());
        page
    }

    fn keep(&mut self, choice: Choice) {
        self.buttons = choice.buttons();
        if let How::Hold(ms) = choice.how() {
            self.hold_ms = ms;
        }
    }

    pub fn listens(&self) -> bool {
        self.listening.is_some()
    }
}

#[derive(Default)]
struct Listening {
    /// The pad whose button came first.
    pad: Option<u32>,
    /// All of its buttons that are down, one no choice can have included.
    down: Vec<PadButton>,
    /// Those a choice can have, held together at the last press.
    taken: Buttons,
    /// It ends without a choice once all are let go.
    over: bool,
    ends_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refused {
    /// The combination of the player's overlay.
    Overlay,
    /// Steam and Quick Access of a Deck.
    Device,
    Guide,
    Many,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Kind,
    Take,
    When,
    Time,
    Default,
}

impl Refused {
    /// Why `buttons`, with `b` pressed last on a pad of `traits`, are no
    /// choice.
    fn of(buttons: Buttons, b: PadButton, traits: &Traits) -> Option<Refused> {
        let steams = traits.deck() || traits.origin() == Origin::RawSteam;
        match b {
            PadButton::Guide | PadButton::Misc1 if steams => Some(Refused::Device),
            PadButton::Guide => Some(Refused::Guide),
            _ if !Buttons::takes(b) => Some(Refused::Other),
            _ if buttons.open_the_overlay() => Some(Refused::Overlay),
            _ if buttons.count() > MOST => Some(Refused::Many),
            _ => None,
        }
    }

    fn text(self, lang: &str) -> String {
        match self {
            Refused::Overlay => tr(
                lang,
                "Select + Start + L1 + R1 opens the menu of the stream. Choose others.",
                &[],
            ),
            Refused::Device => tr(
                lang,
                "The Steam and Quick Access buttons belong to this device. Choose others.",
                &[],
            ),
            Refused::Guide => tr(
                lang,
                "The Guide button opens Steam already. Choose others.",
                &[],
            ),
            Refused::Many => tr(lang, "Up to four buttons can be held together.", &[]),
            Refused::Other => tr(lang, "This button cannot be taken. Choose others.", &[]),
        }
    }
}

/// The rows of the page with `set`.
fn rows(set: Setting) -> Vec<Row> {
    let mut rows = vec![Row::Kind, Row::Take, Row::When];
    if set.0.is_some_and(|c| matches!(c.how(), How::Hold(_))) {
        rows.push(Row::Time);
    }
    if !set.is_default() {
        rows.push(Row::Default);
    }
    rows
}

impl App {
    /// Opens the page from the tiles.
    pub(super) fn open_steam(&mut self) {
        let page = std::mem::replace(&mut self.page, Page::Missing(Vec::new()));
        let Page::Tiles(tiles) = page else {
            self.page = page;
            return;
        };
        self.go(Page::Steam(SteamPage::new(self.state.steam_button, tiles)));
    }

    fn close_steam(&mut self) {
        let page = std::mem::replace(&mut self.page, Page::Missing(Vec::new()));
        let Page::Steam(steam) = page else {
            self.page = page;
            return;
        };
        self.back_to(steam.tiles);
    }

    pub(super) fn point_steam(&mut self, id: Id) {
        let last = rows(self.state.steam_button).len() - 1;
        if let Page::Steam(page) = &mut self.page {
            page.focus = id.min(last);
        }
    }

    pub(super) fn on_steam(&mut self, a: &Action) {
        let set = self.state.steam_button;
        let now = self.now_ms;
        let Page::Steam(page) = &mut self.page else {
            return;
        };
        if page.listens() {
            // A key or a click: the pad's buttons do not come here.
            if !matches!(a, Action::Move(_) | Action::Text(_)) {
                page.listening = None;
            }
            return;
        }
        let rows = rows(set);
        let row = rows[page.focus.min(rows.len() - 1)];
        let back = match a {
            Action::Back => return self.close_steam(),
            Action::Move(Dir::Up | Dir::Down) => return step(&mut page.focus, rows.len(), a),
            Action::Move(Dir::Left) => true,
            Action::Move(Dir::Right) | Action::Confirm => false,
            _ => return,
        };
        let press = *a == Action::Confirm;
        match row {
            Row::Kind => {
                self.state.controller = self.state.controller.turned(back);
                self.save();
            }
            Row::Take if press => {
                page.refused = None;
                page.listening = Some(Listening {
                    ends_ms: now + LISTENS_MS,
                    ..Listening::default()
                });
            }
            Row::Default if press => {
                page.focus = 1;
                self.set_steam(Setting::default());
            }
            Row::When => {
                let hold = How::Hold(page.hold_ms);
                let ways = [Some(How::Press), Some(hold), Some(How::Twice), None];
                let at = match set.0.map(|c| c.how()) {
                    Some(How::Press) => 0,
                    Some(How::Hold(_)) => 1,
                    Some(How::Twice) => 2,
                    None => 3,
                };
                let next = (at + if back { ways.len() - 1 } else { 1 }) % ways.len();
                let choice = ways[next].and_then(|how| Choice::new(page.buttons, how));
                self.set_steam(Setting(choice));
            }
            Row::Time => {
                let ms = match (back, page.hold_ms) {
                    (true, ms) => ms - HOLD_STEP_MS,
                    // A press goes round, as in the Stream settings.
                    (false, ms) if press && ms == *HOLD_MS.end() => *HOLD_MS.start(),
                    (false, ms) => ms + HOLD_STEP_MS,
                };
                let how = How::Hold(ms.clamp(*HOLD_MS.start(), *HOLD_MS.end()));
                let choice = Choice::new(page.buttons, how);
                self.set_steam(Setting(choice));
            }
            _ => {}
        }
    }

    fn set_steam(&mut self, set: Setting) {
        if let (Page::Steam(page), Some(choice)) = (&mut self.page, set.0) {
            page.keep(choice);
        }
        if self.state.steam_button != set {
            self.state.steam_button = set;
            self.save();
        }
    }

    /// A pad's button, before the screens read it as an action. True: the
    /// Controller page took it.
    pub fn pad(&mut self, pad: u32, b: PadButton, down: bool, traits: &Traits) -> bool {
        let before = self.state.steam_button;
        let now = self.now_ms;
        let Page::Steam(page) = &mut self.page else {
            return false;
        };
        if self.overlay.is_some() {
            page.listening = None;
        }
        let Some(ear) = &mut page.listening else {
            return false;
        };
        ear.ends_ms = now + LISTENS_MS;
        if *ear.pad.get_or_insert(pad) != pad {
            return true;
        }
        if down {
            if ear.over || ear.down.contains(&b) {
                return true;
            }
            ear.down.push(b);
            let held = ear.down.iter().fold(Buttons::default(), |h, b| h.with(*b));
            page.refused = Refused::of(held, b, traits);
            ear.over = page.refused.is_some();
            // Quick Access is no Share: the line names it, not the row.
            ear.taken = match page.refused {
                Some(Refused::Device) => held.without(b),
                _ => held,
            };
            return true;
        }
        let Some(at) = ear.down.iter().position(|one| *one == b) else {
            // Pressed before it listened: the router waits for this release.
            return false;
        };
        ear.down.swap_remove(at);
        if ear.down.is_empty() {
            let (taken, over) = (ear.taken, ear.over);
            page.listening = None;
            if !over {
                let how = before.0.map_or(How::Hold(page.hold_ms), |c| c.how());
                page.focus = 2;
                self.set_steam(Setting(Choice::new(taken, how)));
            }
        }
        true
    }

    /// The pad is gone: what was held on it is not taken.
    pub fn pad_gone(&mut self, pad: u32) {
        if let Page::Steam(page) = &mut self.page
            && let Some(ear) = &mut page.listening
            && ear.pad == Some(pad)
        {
            *ear = Listening {
                ends_ms: ear.ends_ms,
                ..Listening::default()
            };
        }
    }

    /// Ends a listening nobody answers. True: the page changed.
    pub(super) fn tick_steam(&mut self, now: u64) -> bool {
        let Page::Steam(page) = &mut self.page else {
            return false;
        };
        let ends = page.listening.as_ref().is_some_and(|l| l.ends_ms <= now);
        if ends {
            page.listening = None;
        }
        ends
    }

    pub(super) fn steam_hints(&self, page: &SteamPage, h: Hints) -> Hints {
        let lang = self.lang();
        if page.listens() {
            // For the keyboard and the mouse; a pad's button is an answer.
            return h.hidden(Bind::Back).hidden(Bind::Confirm);
        }
        let rows = rows(self.state.steam_button);
        let confirm = match rows[page.focus.min(rows.len() - 1)] {
            Row::Take | Row::Default => tr(lang, "Select", &[]),
            Row::Kind | Row::When | Row::Time => tr(lang, "Change", &[]),
        };
        h.on(Bind::Confirm, confirm)
            .on(Bind::Back, tr(lang, "Back", &[]))
    }

    /// The hosts whose own rule stays on beside the choice.
    fn older_hosts(&self) -> Vec<String> {
        let older = |s: &State| !s.host.own_guide;
        let hosts = self.pcs.iter();
        hosts
            .filter(|pc| pc.state.as_ref().is_some_and(older))
            .map(|pc| self.pc_name(pc))
            .collect()
    }

    /// The lines over the rows of the Steam button, with their colour.
    fn steam_lines(&self, page: &SteamPage) -> Vec<(String, color::Color)> {
        let lang = self.lang();
        let refused = page.refused.map(|r| (r.text(lang), color::DANGER));
        if page.listens() {
            let how = tr(
                lang,
                "Hold one button, or up to four together, and let go.",
                &[],
            );
            let ends = tr(lang, "Without a button it ends after 10 seconds.", &[]);
            let lines = [(how, color::TEXT), (ends, color::SECONDARY)];
            return lines.into_iter().chain(refused).collect();
        }
        let set = self.state.steam_button;
        let choice = set.0;
        let says = match choice {
            Some(choice) => choice.says(lang),
            None => tr(lang, "No button is set for Steam.", &[]),
        };
        let mut lines = vec![(says, color::TEXT)];
        lines.extend(refused);
        let single = choice.filter(|c| c.how() == How::Press && c.buttons().count() == 1);
        if let Some(choice) = single {
            let button = choice.buttons().shown(lang);
            lines.push((
                tr(
                    lang,
                    "{button} never reaches the game then.",
                    &[("button", &button)],
                ),
                color::SECONDARY,
            ));
        }
        let older = self.older_hosts();
        if !set.is_default() && !older.is_empty() {
            let line = if self.several() {
                tr(
                    lang,
                    "podstage is older on {hosts}: Select held opens Steam there as well.",
                    &[("hosts", &older.join(", "))],
                )
            } else {
                tr(
                    lang,
                    "podstage is older on the host: Select held opens Steam there as well.",
                    &[],
                )
            };
            lines.push((line, color::SECONDARY));
        }
        // Of what it names, a pad sent as another one has the gyro at most.
        let whole = self.state.controller.is_automatic();
        if let Some(note) = self.steams_pad_note().filter(|_| whole) {
            lines.push((note, color::SECONDARY));
        }
        lines
    }

    pub(super) fn view_steam(&self, page: &SteamPage, f: &mut Frame) {
        let lang = self.lang();
        let set = self.state.steam_button;
        let lines = self.steam_lines(page);
        let take = match &page.listening {
            None => tr(lang, "Set the Steam button", &[]),
            Some(ear) if ear.taken.count() == 0 => tr(lang, "Waiting for a button", &[]),
            Some(ear) => ear.taken.shown(lang),
        };
        super::page(f, |f, top| {
            let mut y = heading_at(f, top, &tr(lang, "Controller", &[]));
            let every = tr(
                lang,
                "For every pad of this device, from the next connection.",
                &[],
            );
            y = paragraph(f, y, &every, color::SECONDARY) + S8;
            for (i, row) in rows(set).iter().enumerate() {
                if *row == Row::Take {
                    for (line, color) in &lines {
                        y = paragraph(f, y, line, *color) + S8;
                    }
                }
                let at = Rect::new(left(f), y, column(f), SECONDARY_H);
                let focused = i == page.focus;
                let how = set.0.map(|c| c.how());
                match (row, how) {
                    (Row::Kind, _) => {
                        let value = match self.state.controller {
                            Controller::Automatic => tr(lang, "Automatic", &[]),
                            Controller::Xbox => "Xbox".to_owned(),
                            Controller::PlayStation => "PlayStation".to_owned(),
                        };
                        setting(f, at, i, &tr(lang, "Sent as", &[]), &value, focused);
                    }
                    (Row::When, how) => {
                        let value = match how {
                            Some(How::Press) => tr(lang, "At a press", &[]),
                            Some(How::Hold(_)) => tr(lang, "After a hold", &[]),
                            Some(How::Twice) => tr(lang, "When pressed twice", &[]),
                            None => tr(lang, "Never", &[]),
                        };
                        setting(f, at, i, &tr(lang, "Opens Steam", &[]), &value, focused);
                    }
                    (Row::Time, Some(How::Hold(ms))) => {
                        let name = tr(lang, "Hold time", &[]);
                        setting(f, at, i, &name, &seconds(ms, lang), focused);
                    }
                    (Row::Default, _) => {
                        let label = tr(lang, "Default", &[]);
                        f.button(at, i, &Button::new(label).focused(focused));
                    }
                    _ => f.button(at, i, &Button::new(take.as_str()).focused(focused)),
                }
                y += SECONDARY_H + S12;
            }
            y - S12
        });
    }
}
