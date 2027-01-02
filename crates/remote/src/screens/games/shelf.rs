//! What the hosts answered for the list: their libraries and, where this
//! device manages, what the Steam accounts of their sandboxes own. Both are
//! asked for only while the list or the page of one of its games shows.

use podstage_client::ClientError;
use podstage_proto::Sid;
use podstage_proto::api::{
    GameLibrary, LibraryGame, State, SteamGame, SteamGames, SteamGamesQuery, SteamOrderState,
};

use crate::screens::pc::{Key, Pc};
use crate::screens::{App, Msg, Page};

/// How often a host is asked while the list shows.
const LIBRARY_MS: u64 = 30_000;

/// The games of a host as it last answered.
#[derive(Default)]
pub struct Shelf {
    /// None before its first answer.
    pub(super) games: Option<Vec<LibraryGame>>,
    /// The last call got no list.
    pub(super) failed: bool,
    polling: bool,
    pub(super) polled_ms: Option<u64>,
    /// An answer for each sandbox signed in to Steam.
    steam: Vec<SteamGames>,
    steam_failed: bool,
    steam_polling: bool,
}

/// What of a state changes the lists: the sandboxes signed in to Steam and
/// the orders, one of which ended or began when this does.
fn marks(state: &State) -> (Vec<Sid>, Vec<(u32, SteamOrderState)>) {
    let orders = state.steam.iter().flat_map(|work| &work.orders);
    (
        signed_in(state),
        orders.map(|o| (o.appid, o.state)).collect(),
    )
}

/// The sandboxes signed in to Steam that this device may open.
fn signed_in(state: &State) -> Vec<Sid> {
    let open = state.sandboxes.iter();
    let open = open.filter(|s| s.allowed && s.steam_login);
    open.map(|s| s.name.clone()).collect()
}

impl Shelf {
    /// The list of this host is asked for with the next tick: its `state`
    /// says that it is another one than `before`.
    pub(in crate::screens) fn follow(&mut self, before: Option<&State>, state: &State) {
        if before.is_some_and(|before| marks(before) != marks(state)) {
            self.polled_ms = None;
        }
    }

    pub(super) fn misses(&self) -> bool {
        self.failed || self.steam_failed
    }
}

impl Pc {
    /// A sandbox this device may open is signed in to Steam.
    pub(in crate::screens) fn has_steam(&self) -> bool {
        self.state
            .as_ref()
            .is_some_and(|s| !signed_in(s).is_empty())
    }

    /// The sandboxes whose accounts this device may order with: none on a
    /// host without the routes, or where it only plays.
    fn accounts(&self) -> Vec<Sid> {
        let state = self.state.as_ref();
        let state = state.filter(|s| s.right.manages() && s.host.steam_orders);
        state.map(signed_in).unwrap_or_default()
    }

    /// What the accounts of this host own, one answer for each.
    pub(super) fn steam_games(&self) -> Vec<(&Sid, &SteamGames)> {
        let accounts = self.accounts();
        let all = self.shelf.steam.iter();
        all.filter_map(|games| {
            let sandbox = games.sandbox.as_ref();
            let sandbox = sandbox.filter(|sid| accounts.contains(sid))?;
            Some((sandbox, games))
        })
        .collect()
    }

    /// App `appid` in each account that owns it, installed or not.
    pub(super) fn steam_game(&self, appid: u32) -> Vec<(&Sid, &SteamGame)> {
        let all = self.steam_games().into_iter();
        all.filter_map(|(sid, answer)| {
            let game = answer.games.iter().find(|g| g.appid == appid)?;
            Some((sid, game))
        })
        .collect()
    }
}

impl App {
    /// The list is there beside the sandboxes: with several hosts, and with
    /// one that has a sandbox signed in to Steam.
    pub(in crate::screens) fn has_games(&self) -> bool {
        self.several() || self.pcs[0].has_steam()
    }

    /// A signed-in Steam is part of the list: its rows say sizes.
    pub(super) fn lists_steam(&self) -> bool {
        self.pcs.iter().any(Pc::has_steam)
    }

    /// Asks host `key` for its games when the list opened, from time to time
    /// after that, when it came back and when an order of it ended.
    pub(in crate::screens) fn poll_library(&mut self, key: Key, now: u64) {
        if !matches!(self.page, Page::Games(_) | Page::OneGame(_)) || !self.has_games() {
            return;
        }
        let gives = self.pc(key).is_some_and(|pc| self.gives_games(pc));
        let Some(pc) = self.pc_mut(key) else { return };
        let last = pc.shelf.polled_ms.filter(|_| gives);
        pc.shelf.polled_ms = last;
        let due = last.is_none_or(|at| now.saturating_sub(at) >= LIBRARY_MS);
        let busy = pc.shelf.polling || pc.shelf.steam_polling;
        let Some(client) = pc.client.clone().filter(|_| gives && due && !busy) else {
            return;
        };
        let accounts = pc.accounts();
        (pc.shelf.polling, pc.shelf.polled_ms) = (true, Some(now));
        pc.shelf.steam_polling = !accounts.is_empty();
        let library = client.clone();
        self.ask(key, move || Msg::Library(library.play_library()));
        if !accounts.is_empty() {
            self.ask(key, move || {
                let of = |sandbox| client.steam_games(&SteamGamesQuery { sandbox });
                Msg::SteamGames(accounts.into_iter().map(Some).map(of).collect())
            });
        }
    }

    pub(in crate::screens) fn library_answered(
        &mut self,
        key: Key,
        answer: Result<GameLibrary, ClientError>,
    ) {
        let Some(pc) = self.pc_mut(key) else { return };
        (pc.shelf.polling, pc.shelf.failed) = (false, answer.is_err());
        match answer {
            Ok(library) => pc.shelf.games = Some(library.games),
            Err(e) => self.unread(key, &e),
        }
        self.list_games();
    }

    pub(in crate::screens) fn steam_answered(
        &mut self,
        key: Key,
        answer: Result<Vec<SteamGames>, ClientError>,
    ) {
        let Some(pc) = self.pc_mut(key) else { return };
        (pc.shelf.steam_polling, pc.shelf.steam_failed) = (false, answer.is_err());
        match answer {
            Ok(games) => pc.shelf.steam = games,
            Err(e) => self.unread(key, &e),
        }
        self.list_games();
    }

    fn unread(&mut self, key: Key, e: &ClientError) {
        if let Some(pc) = self.pc(key) {
            log::warn!("no games of {}: {e}", pc.base);
        }
        // Whether the host is gone is its state's to say: a library on a
        // disk that wakes up can take longer than a call.
        if !matches!(e, ClientError::Down(_)) {
            self.failed(key, e);
        }
    }
}
