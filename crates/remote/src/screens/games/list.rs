//! The rows of the list, and of the page that installs, and where the focus
//! is in them. The hosts answer in their own time and orders come and go: a
//! row keeps the focus and the pointer's id by what it is, not by where it
//! stands.

use std::cell::Cell;
use std::collections::HashMap;

use podstage_sdlui::{Dir, Id, List};

use super::merge::{Game, GameKey, Install, Listing, Offer, Order};
use crate::screens::pc::Key;

/// The hosts answer one after the other: for this long after the first rows
/// the focus stays on the first game, then on its row.
const SETTLE_MS: u64 = 1000;
/// The ids of the header's buttons; the rows count up from 0.
pub(super) const BACK: Id = Id::MAX;
pub(super) const UPDATE: Id = Id::MAX - 1;
pub(super) const INSTALL: Id = Id::MAX - 2;
/// A section of more rows has a stop at every first letter.
const LONG: usize = 8;

/// What a row is, wherever it stands.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum RowKey {
    Order(Key, u32),
    Game(GameKey),
    Offer(GameKey),
}

impl RowKey {
    /// The game of Steam it is about.
    fn appid(&self) -> Option<u32> {
        match self {
            RowKey::Order(_, appid) => Some(*appid),
            RowKey::Game(key) | RowKey::Offer(key) => key.appid(),
        }
    }
}

/// A row of the list.
#[derive(Debug, Clone, Copy)]
pub enum Row<'a> {
    Order(&'a Order),
    Game(&'a Game),
    Offer(&'a Offer),
}

impl Row<'_> {
    pub(super) fn key(&self) -> RowKey {
        match self {
            Row::Order(o) => RowKey::Order(o.host, o.order.appid),
            Row::Game(g) => RowKey::Game(g.key.clone()),
            Row::Offer(o) => RowKey::Offer(o.key.clone()),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Row::Order(o) => &o.order.name,
            Row::Game(g) => &g.name,
            Row::Offer(o) => &o.name,
        }
    }

    /// What its section sorts by, for the jump to the next: the digits and
    /// signs before the letters are one.
    fn letter(&self) -> Option<char> {
        let first = self.name().trim_start().chars().next()?;
        first
            .is_alphabetic()
            .then(|| first.to_lowercase().next().unwrap_or(first))
    }
}

/// A button of the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Head {
    /// Opens the page of what is not installed.
    Install,
    /// Orders every update that waits.
    Update,
    Back,
}

#[derive(Default)]
pub struct Games {
    pub orders: Vec<Order>,
    /// The installed games.
    pub games: Vec<Game>,
    /// On the page that installs, its rows.
    pub installs: Vec<Install>,
    /// The list that page was opened from. None: this is the list.
    pub(super) from: Option<Box<Games>>,
    /// There is something to install: the list's header has its button.
    pub(super) offers: bool,
    list: List,
    /// The first row drawn last, and how many were: how far Left and Right
    /// go.
    pub(super) top: Cell<usize>,
    pub(super) shown: Cell<usize>,
    /// The header's button that has the focus.
    head: Option<Head>,
    /// There are updates to order: the header has its button.
    pub(super) updates: usize,
    /// The pointer's id of every row ever listed: a list that changes under
    /// a press never turns it into another one's.
    ids: HashMap<RowKey, Id>,
    /// The pointer was last on a row that is listed no more: the confirm of
    /// that click does nothing.
    pub(super) missed: bool,
    /// The row the focus belongs to, also while its host does not answer.
    kept: Option<RowKey>,
    /// When the first rows came.
    since_ms: Option<u64>,
    /// The game pressed last, which is in no sandbox: its row says so.
    pub(super) told: Option<GameKey>,
    /// The game pressed while a host's first answer was on its way: that
    /// host may hold it too. Its row says so, and the press counts once all
    /// are there ([`App::play_waiting`](super::App::play_waiting)).
    pub(super) waiting: Option<GameKey>,
    /// What an order came to that was not taken.
    pub note: String,
}

impl Games {
    /// The page of what is not installed, opened from `list`.
    pub(super) fn installing(list: Games) -> Games {
        Games {
            from: Some(Box::new(list)),
            ..Games::default()
        }
    }

    pub fn rows(&self) -> impl Iterator<Item = Row<'_>> {
        let orders = self.orders.iter().map(Row::Order);
        let games = self.games.iter().map(Row::Game);
        let installs = self.installs.iter().map(|install| match install {
            Install::Order(order) => Row::Order(order),
            Install::Offer(offer) => Row::Offer(offer),
        });
        orders.chain(games).chain(installs)
    }

    /// Where the sections start, each with how many rows it has; empty ones
    /// are none.
    pub(super) fn sections(&self) -> Vec<(usize, usize)> {
        let lens = [self.orders.len(), self.games.len(), self.installs.len()];
        let mut start = 0;
        let mut all = Vec::new();
        for len in lens {
            if len > 0 {
                all.push((start, len));
            }
            start += len;
        }
        all
    }

    /// The row the focus is on; none on a button of the header.
    pub fn row(&self) -> Option<Row<'_>> {
        self.rows()
            .nth(self.list.focus())
            .filter(|_| self.head().is_none())
    }

    /// The installed game the focus is on.
    pub fn selected(&self) -> Option<&Game> {
        match self.row()? {
            Row::Game(game) => Some(game),
            _ => None,
        }
    }

    pub(super) fn focus(&self) -> usize {
        self.list.focus()
    }

    pub(super) fn id(&self, row: &Row) -> Option<Id> {
        self.ids.get(&row.key()).copied()
    }

    /// The header's buttons, from the left.
    fn heads(&self) -> Vec<Head> {
        let install = self.offers.then_some(Head::Install);
        let update = (self.updates > 0).then_some(Head::Update);
        let all = [install, update, Some(Head::Back)];
        all.into_iter().flatten().collect()
    }

    /// The header's button that has the focus, as one does while there is no
    /// row: with nothing installed the one that installs.
    pub(super) fn head(&self) -> Option<Head> {
        let none = if self.offers {
            Head::Install
        } else {
            Head::Back
        };
        self.head.or(self.list.is_empty().then_some(none))
    }

    /// The user put the focus where it is.
    pub(super) fn keep(&mut self) {
        (self.told, self.waiting) = (None, None);
        self.note.clear();
        if let Some(key) = self.row().map(|row| row.key()) {
            self.kept = Some(key);
        }
    }

    /// Lists `listing`, the focus on the row it was on. One that went gives
    /// it to the row below.
    pub(super) fn set(&mut self, listing: Listing, updates: usize, now: u64) {
        let settled = |at: u64| now.saturating_sub(at) >= SETTLE_MS;
        if self.kept.is_none() && self.since_ms.is_some_and(settled) {
            self.kept = self.row().map(|row| row.key());
        }
        let before: Vec<RowKey> = self.rows().map(|row| row.key()).collect();
        if self.from.is_some() {
            self.installs = listing.installs;
        } else {
            (self.orders, self.games) = (listing.orders, listing.games);
            (self.updates, self.offers) = (updates, !listing.installs.is_empty());
        }
        if self.head.is_some_and(|head| !self.heads().contains(&head)) {
            self.head = Some(Head::Back);
        }
        let keys: Vec<RowKey> = self.rows().map(|row| row.key()).collect();
        for key in &keys {
            let next = self.ids.len();
            self.ids.entry(key.clone()).or_insert(next);
        }
        if self.from.is_some()
            && let Some(key) = self
                .kept
                .as_ref()
                .and_then(|k| same_game(k, &before, &keys))
        {
            self.kept = Some(key);
        }
        let at = self.list.focus();
        self.list.set_len(keys.len());
        let place = |key: &RowKey| keys.iter().position(|k| k == key);
        let to = match &self.kept {
            None => Some(self.orders.len()),
            Some(kept) => place(kept).or_else(|| {
                let (above, below) = before.split_at(at.min(before.len()));
                let mut near = below.iter().chain(above.iter().rev());
                near.find_map(place)
            }),
        };
        if let Some(to) = to {
            self.list.set_focus(to);
        }
        if !keys.is_empty() {
            self.since_ms.get_or_insert(now);
        }
    }

    pub(in crate::screens) fn point(&mut self, id: Id) {
        let head = match id {
            BACK => Some(Head::Back),
            UPDATE => Some(Head::Update),
            INSTALL => Some(Head::Install),
            _ => None,
        };
        if let Some(head) = head {
            self.missed = !self.heads().contains(&head);
            if !self.missed {
                self.head = Some(head);
            }
            return;
        }
        let at = self.rows().position(|row| self.id(&row) == Some(id));
        self.missed = at.is_none();
        if let Some(at) = at {
            let moved = self.head.is_some() || at != self.list.focus();
            self.head = None;
            self.list.set_focus(at);
            if moved {
                self.keep();
            }
        }
    }

    /// Left and Right go by the rows shown and stop at the ends: the
    /// header's buttons are above the first row, reached with Up alone.
    pub(super) fn step(&mut self, dir: Dir) {
        let (at, page) = (self.list.focus(), self.shown.get().max(1));
        match (dir, self.head()) {
            (Dir::Left | Dir::Right, Some(head)) => {
                let all = self.heads();
                let at = all.iter().position(|h| *h == head).unwrap_or(0);
                let to = match dir {
                    Dir::Left => at.saturating_sub(1),
                    _ => (at + 1).min(all.len() - 1),
                };
                self.head = Some(all[to]);
            }
            (Dir::Down, Some(_)) => self.head = None,
            (Dir::Up, Some(_)) => {}
            (Dir::Left, None) => self.list.set_focus(at.saturating_sub(page)),
            (Dir::Right, None) => self.list.set_focus(at + page),
            (Dir::Up | Dir::Down, None) => {
                let edge = !self.list.go(dir) && dir == Dir::Up;
                self.head = edge.then_some(Head::Back);
            }
        }
        self.keep();
    }

    /// To the next section, and in a long one to the next first letter.
    pub(super) fn jump(&mut self, dir: Dir) {
        let mut stops = Vec::new();
        let letters: Vec<Option<char>> = self.rows().map(|row| row.letter()).collect();
        for (start, len) in self.sections() {
            stops.push(start);
            if len > LONG {
                let rows = start + 1..start + len;
                stops.extend(rows.filter(|i| letters[*i] != letters[i - 1]));
            }
        }
        let at = self.list.focus();
        let to = match dir {
            _ if self.head().is_some() => stops.first().filter(|_| dir == Dir::Down),
            Dir::Up => stops.iter().rev().find(|stop| **stop < at),
            _ => stops.iter().find(|stop| **stop > at),
        };
        if let Some(to) = to {
            self.head = None;
            self.list.set_focus(*to);
            self.keep();
        }
    }
}

/// The row of `keys` the focus on `kept` belongs to: an order that is new for
/// its game, else the row itself, else what the game has become.
fn same_game(kept: &RowKey, before: &[RowKey], keys: &[RowKey]) -> Option<RowKey> {
    let appid = kept.appid()?;
    let game: Vec<&RowKey> = keys.iter().filter(|k| k.appid() == Some(appid)).collect();
    let ordered = |k: &&&RowKey| matches!(k, RowKey::Order(..)) && !before.contains(k);
    let found = game.iter().find(ordered);
    let found = found.or_else(|| game.iter().find(|k| **k == kept));
    found.or_else(|| game.first()).map(|k| (*k).clone())
}
