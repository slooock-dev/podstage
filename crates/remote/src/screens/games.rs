//! The list "Games" (F-CLT-13): the orders the hosts' Steams work on and
//! every installed game once, by name, with the PCs that hold it. A press on
//! a game plays it in the sandbox that contains it, several are asked about
//! ([`places`]). What the Steam accounts there own besides is on a page of
//! its own, the same [`Games`] with other rows: a press orders the install
//! ([`orders`]), and the row says what becomes of it. The list is there with
//! several hosts, and with one whose sandbox is signed in to Steam.

use podstage_proto::Sid;
use podstage_proto::api::{PlaySandbox, Surface};
use podstage_sdlui::input::Button;
use podstage_sdlui::{Action, Bind, Hints, tr};

use super::pc::{Key, Pc};
use super::session::{Do, Row as SessionRow, Session};
use super::{App, Overlay, Page};

mod list;
mod merge;
mod one;
mod orders;
mod places;
mod shelf;
mod view;

use list::Head;
pub use list::{Games, Row};
pub use merge::{Game, Install, Offer, Order, Place, Room};
use merge::{Listing, Stock};
pub use one::{OneGame, OneRow};
pub use places::Places;
pub use shelf::Shelf;

/// The game a connect was pressed for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    /// The start names it, and the session starts with it.
    pub id: Option<String>,
    /// What is left to the person while the session starts, if anything.
    pub line: Option<String>,
}

/// What a start of `sandbox` leaves to the person who asked for `game`,
/// where it does not go straight into it ([`Place::direct`]).
fn left_to_do(lang: &str, game: &Game, sandbox: &PlaySandbox) -> Option<String> {
    let name = [("name", game.name.as_str())];
    if sandbox.steam && sandbox.surface != Surface::Podstage {
        return Some(tr(lang, "Choose {name} in Steam.", &name));
    }
    // An own game the launcher does not start has its reason there.
    game.is_steam().then(|| {
        tr(
            lang,
            "{name} is a Steam game: set Surface to Big Picture to play it.",
            &name,
        )
    })
}

impl App {
    /// Opens the list, or goes back to `page`, which a session was opened
    /// from.
    pub(super) fn open_games(&mut self, page: Games) {
        for pc in &mut self.pcs {
            (pc.polled_ms, pc.shelf.polled_ms) = (None, None);
        }
        self.go(Page::Games(page));
        self.list_games();
    }

    /// The games of `pc` are in the list: it answers, and has the query.
    fn gives_games(&self, pc: &Pc) -> bool {
        self.lists(pc) && pc.state.as_ref().is_some_and(|s| s.host.library)
    }

    /// The games of `pc` are still on their way for the first time. One
    /// that is silent, or answered without a list, is waited for no more.
    pub fn reads_games(&self, pc: &Pc) -> bool {
        self.lists(pc)
            && match &pc.state {
                None => pc.note.is_empty(),
                Some(s) => s.host.library && pc.shelf.games.is_none() && !pc.shelf.failed,
            }
    }

    /// The list, when it or the page of a game shows, has what the hosts
    /// last answered, and an open question keeps to it.
    pub(super) fn list_games(&mut self) {
        if !matches!(self.page, Page::Games(_) | Page::OneGame(_)) {
            return;
        }
        let giving = self.pcs.iter().filter(|pc| self.gives_games(pc));
        let answers: Vec<_> = giving.map(|pc| (pc, pc.steam_games())).collect();
        let listing = Listing::of(answers.iter().map(|(pc, steam)| {
            let library = pc.shelf.games.as_deref();
            Stock {
                host: pc.key,
                library: library.unwrap_or_default(),
                steam: if library.is_some() { steam } else { &[] },
                work: merge::work(pc),
            }
        }));
        let (updates, now) = (self.updates().len(), self.now_ms);
        let page = match &mut self.page {
            Page::Games(page) => page,
            Page::OneGame(one) => &mut one.list,
            _ => return,
        };
        page.set(listing, updates, now);
        if let Some(Overlay::Places(question)) = &mut self.overlay {
            question.keep_to(&page.games);
        }
        self.keep_one();
    }

    pub(super) fn on_games(&mut self, a: &Action) {
        let Page::Games(page) = &mut self.page else {
            return;
        };
        if std::mem::take(&mut page.missed) && *a == Action::Confirm {
            return;
        }
        match a {
            Action::Back => self.close_games(),
            Action::Confirm => match page.head() {
                Some(Head::Back) => self.close_games(),
                Some(Head::Update) => self.order_updates(),
                Some(Head::Install) => self.open_installs(),
                None => self.press_listed(),
            },
            Action::Extra => self.ask_one(),
            Action::Press(Button::Y) => self.open_installs(),
            Action::Move(dir) => page.step(*dir),
            Action::Jump(dir) => page.jump(*dir),
            _ => {}
        }
    }

    /// The page of what is not installed, while there is something.
    fn open_installs(&mut self) {
        if let Page::Games(page) = &mut self.page
            && page.offers
        {
            page.keep();
            let list = std::mem::take(page);
            self.go(Page::Games(Games::installing(list)));
            self.list_games();
        }
    }

    /// From the page of what is not installed to the list, as it was left;
    /// from there to the start page.
    fn close_games(&mut self) {
        let from = match &mut self.page {
            Page::Games(page) => page.from.take(),
            _ => None,
        };
        match from {
            Some(list) => {
                self.go(Page::Games(*list));
                self.list_games();
            }
            None => self.show_tiles(),
        }
    }

    fn press_listed(&mut self) {
        let Page::Games(page) = &mut self.page else {
            return;
        };
        page.keep();
        let question = match page.row() {
            Some(Row::Order(order)) => {
                let order = order.clone();
                self.order_question(&order)
            }
            Some(Row::Offer(offer)) => {
                let offer = offer.clone();
                self.install_question(&offer)
            }
            Some(Row::Game(_)) => return self.press_game(),
            None => return,
        };
        self.open(Overlay::Choice(question));
    }

    fn press_game(&mut self) {
        let Page::Games(page) = &mut self.page else {
            return;
        };
        let Some(game) = page.selected().cloned() else {
            return;
        };
        if self.pcs.iter().any(|pc| self.reads_games(pc)) {
            if let Page::Games(page) = &mut self.page {
                page.waiting = Some(game.key);
            }
            return;
        }
        let Page::Games(page) = &mut self.page else {
            return;
        };
        match &game.places[..] {
            [] => page.told = Some(game.key),
            [place] => self.play(&game, place),
            _ => self.open(Overlay::Places(Places::new(game))),
        }
    }

    /// The press that waited for the hosts' games, once they are there. One
    /// whose game went, or that something else came over, is dropped. True
    /// when none waits any more: the picture changed.
    pub(super) fn play_waiting(&mut self) -> bool {
        let reading = self.pcs.iter().any(|pc| self.reads_games(pc));
        let Page::Games(page) = &mut self.page else {
            return false;
        };
        if reading || page.waiting.is_none() {
            return false;
        }
        let waited = page.waiting.take();
        let there = page.selected().map(|g| &g.key) == waited.as_ref();
        if there && self.overlay.is_none() {
            self.press_game();
        }
        true
    }

    /// Opens the page of `place` and presses Play there for `game`. What
    /// blocks the start is on that page; a session that runs is connected to
    /// as it is.
    fn play(&mut self, game: &Game, place: &Place) {
        let (host, sid) = (place.host, place.sandbox.clone());
        let mut session = Session::new(host, sid.clone());
        session.games = match std::mem::replace(&mut self.page, Page::Missing(Vec::new())) {
            Page::Games(games) => Some(Box::new(games)),
            Page::OneGame(one) => Some(one.list),
            _ => None,
        };
        self.go(Page::Session(session));
        let main = self.rows(&sid).into_iter().find_map(|row| match row {
            SessionRow::Main(main) => Some(main),
            _ => None,
        });
        if matches!(main, Some(Do::Start | Do::Connect | Do::Retry)) {
            let wanted = self.wanted(game, place, &sid);
            self.connect(host, sid, false, Some(wanted));
        }
    }

    fn wanted(&self, game: &Game, place: &Place, sid: &Sid) -> Wanted {
        let starts = place.direct.is_none() && !self.host().runs(sid);
        let sandbox = self.sandbox(sid).filter(|_| starts);
        Wanted {
            id: place.direct.clone(),
            line: sandbox.and_then(|s| left_to_do(self.lang(), game, s)),
        }
    }

    /// The names of `hosts` as one text.
    fn names_of(&self, hosts: &[Key]) -> String {
        let pcs = hosts.iter().filter_map(|key| self.pc(*key));
        let names: Vec<String> = pcs.map(|pc| self.pc_name(pc)).collect();
        names.join(", ")
    }

    pub(super) fn games_hints(&self, page: &Games, h: Hints) -> Hints {
        let lang = self.lang();
        let install = tr(lang, "Install a game", &[]);
        let confirm = match (page.head(), page.row()) {
            (Some(Head::Install), _) => install.clone(),
            (Some(Head::Update), _) => tr(lang, "Update", &[]),
            (Some(Head::Back), _) | (_, None) => self.back_word(page),
            (_, Some(Row::Order(order))) if order.failed() => tr(lang, "Select", &[]),
            (_, Some(Row::Order(_))) => tr(lang, "Cancel", &[]),
            (_, Some(Row::Offer(_))) => tr(lang, "Install", &[]),
            (_, Some(Row::Game(game))) if game.places.is_empty() => tr(lang, "Select", &[]),
            (_, Some(Row::Game(_))) => tr(lang, "Play", &[]),
        };
        let h = h.on(Bind::Confirm, confirm);
        let h = if page.selected().is_some_and(|g| !g.managed.is_empty()) {
            h.on(Bind::Extra, tr(lang, "Manage", &[]))
        } else {
            h
        };
        let h = match page.head() {
            _ if !page.offers => h,
            Some(Head::Install) => h.hidden(Bind::Press),
            _ => h.on(Bind::Press, install),
        };
        h.on(Bind::Back, tr(lang, "Back", &[]))
    }

    /// Where the page leads back to.
    fn back_word(&self, page: &Games) -> String {
        if page.from.is_some() {
            tr(self.lang(), "Games", &[])
        } else {
            tr(self.lang(), "Sandboxes", &[])
        }
    }
}
