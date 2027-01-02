//! The games of several hosts as one list: the orders their Steams work
//! on, every installed game once, with the hosts that hold it and the
//! sandboxes it can be played in; and what their accounts own besides, with
//! the installs that are ordered.

use std::collections::{HashMap, HashSet};

use podstage_proto::api::{
    GameSource, LibraryGame, LibrarySource, LibraryUpdate, SteamAction, SteamGame, SteamGames,
    SteamOrder, SteamOrderState, SteamPlace, SteamWait, SteamWork,
};
use podstage_proto::{GameId, Sid};

use crate::screens::pc::{Key, Pc};

/// What makes two entries one game. A Steam game has the same id on every
/// host; the id of an own game is its host's, and two hosts may give one id
/// to two games.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum GameKey {
    Steam(String),
    Own(String, String),
}

impl GameKey {
    fn of(game: &LibraryGame) -> GameKey {
        match game.source {
            LibrarySource::Steam => GameKey::Steam(game.id.clone()),
            _ => GameKey::Own(game.id.clone(), game.name.clone()),
        }
    }

    fn app(appid: u32) -> GameKey {
        GameKey::Steam(format!("steam:{appid}"))
    }

    /// It is the own game `id` of a host.
    pub(super) fn is_own(&self, id: &GameId) -> bool {
        matches!(self, GameKey::Own(own, _) if own == id.as_str())
    }

    pub(super) fn appid(&self) -> Option<u32> {
        match self {
            GameKey::Steam(id) => id.strip_prefix("steam:")?.parse().ok(),
            GameKey::Own(..) => None,
        }
    }
}

/// A sandbox of a host that contains the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub host: Key,
    pub sandbox: Sid,
    /// The game's id there, where a start goes straight into it.
    pub direct: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub(super) key: GameKey,
    pub name: String,
    /// Where an own game was added from, as the first host that knows it
    /// says.
    pub(super) origin: Option<GameSource>,
    /// The hosts that hold it, in the order of the start page.
    pub hosts: Vec<Key>,
    /// Those of them where Steam updates it now, and where an update waits.
    pub updating: Vec<Key>,
    pub waiting: Vec<Key>,
    pub places: Vec<Place>,
    /// As the first host that knows it counts it.
    pub size: Option<u64>,
    /// The hosts where this device orders its update and its end and says
    /// which sandboxes show it: where it has a page.
    pub managed: Vec<Key>,
}

impl Game {
    fn new(key: &GameKey, name: &str) -> Game {
        Game {
            key: key.clone(),
            name: name.to_owned(),
            origin: None,
            hosts: Vec::new(),
            updating: Vec::new(),
            waiting: Vec::new(),
            places: Vec::new(),
            size: None,
            managed: Vec::new(),
        }
    }

    pub(super) fn is_steam(&self) -> bool {
        matches!(self.key, GameKey::Steam(_))
    }
}

/// Where a game that is not installed can go: the folder of a host, or the
/// HOME of one sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    pub host: Key,
    /// Whose account the order is for.
    pub sandbox: Sid,
    /// It goes into the HOME of this sandbox alone.
    pub own: bool,
    /// What it takes, where Steam says so.
    pub size: Option<u64>,
    pub free: Option<u64>,
    /// What stays free beside it.
    pub spare: u64,
}

impl Room {
    /// It fits, as far as both sides are known.
    pub fn fits(&self) -> bool {
        let known = self.size.zip(self.free);
        known.is_none_or(|(size, free)| size.saturating_add(self.spare) <= free)
    }
}

/// A game an account owns that is not installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub(super) key: GameKey,
    pub appid: u32,
    pub name: String,
    pub rooms: Vec<Room>,
}

/// An order of a host.
#[derive(Debug, Clone, PartialEq)]
pub struct Order {
    pub host: Key,
    pub order: SteamOrder,
    /// Why the host works on none, at the order it goes on with.
    pub waits: Option<SteamWait>,
}

impl Order {
    /// It is worked on no more and waits for a new try or its end.
    pub fn failed(&self) -> bool {
        self.order.state == SteamOrderState::Failed
    }

    pub(super) fn runs(&self) -> bool {
        self.order.state == SteamOrderState::Running
    }

    /// Others are worked on before it.
    pub(super) fn is_later(&self) -> bool {
        self.waits.is_none() && !self.runs() && !self.failed()
    }
}

/// An entry of the page that installs: a game to order, or its order.
#[derive(Debug, Clone, PartialEq)]
pub enum Install {
    Order(Order),
    Offer(Offer),
}

impl Install {
    /// By name, the orders of a game before the PCs it can still go to.
    fn place(&self) -> (String, u32, bool) {
        match self {
            Install::Order(o) => (o.order.name.to_lowercase(), o.order.appid, false),
            Install::Offer(o) => (o.name.to_lowercase(), o.appid, true),
        }
    }
}

/// What of a host goes into the list.
#[derive(Debug, Clone, Copy)]
pub(super) struct Stock<'a> {
    pub host: Key,
    pub library: &'a [LibraryGame],
    pub steam: &'a [(&'a Sid, &'a SteamGames)],
    pub work: Option<&'a SteamWork>,
}

/// The list, in the order of its sections, and the page that installs.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Listing {
    pub orders: Vec<Order>,
    pub games: Vec<Game>,
    pub installs: Vec<Install>,
}

impl Listing {
    /// One list of `hosts`, its games by name. A game named differently on
    /// two hosts has the name of the first.
    pub(super) fn of<'a>(hosts: impl Iterator<Item = Stock<'a>> + Clone) -> Listing {
        let orders: Vec<Order> = hosts.clone().flat_map(orders).collect();
        let ordered = orders.iter();
        let ordered = ordered.filter(|o| o.order.action == SteamAction::Install);
        let ordered = ordered.cloned().map(Install::Order);
        let offers = offers(hosts.clone()).into_iter().map(Install::Offer);
        let mut installs: Vec<Install> = ordered.chain(offers).collect();
        installs.sort_by_cached_key(Install::place);
        Listing {
            orders,
            games: installed(hosts),
            installs,
        }
    }
}

/// The orders `pc` works on or did not manage, where this device may give
/// them.
pub(super) fn work(pc: &Pc) -> Option<&SteamWork> {
    let state = pc.state.as_ref().filter(|s| s.right.manages())?;
    state.steam.as_ref()
}

/// An order on `appid` is still to be worked on.
pub(super) fn is_ordered(work: Option<&SteamWork>, appid: u32) -> bool {
    let mut orders = work.into_iter().flat_map(|work| &work.orders);
    orders.any(|o| o.appid == appid && o.state != SteamOrderState::Failed)
}

fn orders(stock: Stock) -> Vec<Order> {
    let Some(work) = stock.work else {
        return Vec::new();
    };
    let at = |state| work.orders.iter().position(|o| o.state == state);
    let next = at(SteamOrderState::Waiting);
    // Steam comes up, or the next run does.
    let soon = at(SteamOrderState::Running).is_none();
    let waits = work.waits.or(soon.then_some(SteamWait::Soon));
    let all = work.orders.iter().enumerate();
    all.map(|(i, order)| Order {
        host: stock.host,
        order: order.clone(),
        waits: waits.filter(|_| Some(i) == next),
    })
    .collect()
}

fn installed<'a>(hosts: impl Iterator<Item = Stock<'a>>) -> Vec<Game> {
    let mut all: Vec<Game> = Vec::new();
    let mut at: HashMap<GameKey, usize> = HashMap::new();
    let mut slot = |key: GameKey, name: &str| {
        *at.entry(key).or_insert_with_key(|key| {
            all.push(Game::new(key, name));
            all.len() - 1
        })
    };
    let mut library: Vec<(usize, Key, &LibraryGame)> = Vec::new();
    let mut steam: Vec<(usize, Key, &SteamGame)> = Vec::new();
    for stock in hosts {
        for game in stock.library {
            library.push((slot(GameKey::of(game), &game.name), stock.host, game));
        }
        let owned = stock.steam.iter().flat_map(|(_, answer)| &answer.games);
        for game in owned.filter(|g| g.installed) {
            steam.push((slot(GameKey::app(game.appid), &game.name), stock.host, game));
        }
    }
    for (i, host, entry) in library {
        all[i].is_on(host, entry.update, entry.size_bytes);
        all[i].origin = all[i].origin.or(entry.origin);
        for s in &entry.sandboxes {
            let direct = s.direct.then(|| entry.id.clone());
            all[i].plays_in(host, &s.name, direct);
        }
    }
    // What the library of the host says counts: how a start gets there.
    for (i, host, entry) in steam {
        all[i].is_on(host, entry.update, entry.size_bytes);
        for sandbox in &entry.sandboxes {
            all[i].plays_in(host, sandbox, None);
        }
        if !all[i].managed.contains(&host) {
            all[i].managed.push(host);
        }
    }
    all.sort_by_cached_key(|g| (g.name.to_lowercase(), g.key.clone()));
    all
}

impl Game {
    /// It is on `host`, as one of the host's answers says; the first counts.
    fn is_on(&mut self, host: Key, update: Option<LibraryUpdate>, size: Option<u64>) {
        self.size = self.size.or(size);
        if self.hosts.contains(&host) {
            return;
        }
        self.hosts.push(host);
        match update {
            Some(LibraryUpdate::Running) => self.updating.push(host),
            Some(LibraryUpdate::Waiting) => self.waiting.push(host),
            _ => {}
        }
    }

    fn plays_in(&mut self, host: Key, sandbox: &Sid, direct: Option<String>) {
        let same = |p: &Place| p.host == host && p.sandbox == *sandbox;
        if !self.places.iter().any(same) {
            self.places.push(Place {
                host,
                sandbox: sandbox.clone(),
                direct,
            });
        }
    }
}

/// What the accounts own that is neither on their host nor ordered there: in
/// its folder one install is for every sandbox, in a HOME for that sandbox
/// alone.
fn offers<'a>(hosts: impl Iterator<Item = Stock<'a>>) -> Vec<Offer> {
    let mut all: Vec<Offer> = Vec::new();
    let mut at: HashMap<u32, usize> = HashMap::new();
    for stock in hosts {
        let (there, ordered) = (stock.installed(), stock.ordered());
        for (sandbox, answer) in stock.steam {
            let own = answer.place == SteamPlace::Sandbox;
            for game in answer.games.iter().filter(|g| !g.installed) {
                let appid = game.appid;
                if ordered.contains(&appid) || (!own && there.contains(&appid)) {
                    continue;
                }
                let i = *at.entry(game.appid).or_insert_with(|| {
                    all.push(Offer {
                        key: GameKey::app(game.appid),
                        appid: game.appid,
                        name: game.name.clone(),
                        rooms: Vec::new(),
                    });
                    all.len() - 1
                });
                let rooms = &mut all[i].rooms;
                if own || !rooms.iter().any(|room| room.host == stock.host) {
                    rooms.push(Room {
                        host: stock.host,
                        sandbox: (*sandbox).clone(),
                        own,
                        size: game.size_bytes,
                        free: answer.free_bytes,
                        spare: answer.spare_bytes,
                    });
                }
            }
        }
    }
    all
}

impl Stock<'_> {
    /// What any answer of the host has installed.
    fn installed(&self) -> HashSet<u32> {
        let steam = self.steam.iter().flat_map(|(_, answer)| &answer.games);
        let steam = steam.filter(|g| g.installed).map(|g| g.appid);
        let library = self.library.iter();
        steam
            .chain(library.filter_map(|g| GameKey::of(g).appid()))
            .collect()
    }

    /// What it has an order for, also one that failed.
    fn ordered(&self) -> HashSet<u32> {
        let orders = self.work.iter().flat_map(|work| &work.orders);
        orders.map(|o| o.appid).collect()
    }
}

#[cfg(test)]
mod tests;
