//! The orders of the list: what they say, what is asked before one goes out
//! or ends, and the calls. The host works on them while nobody plays there.

use podstage_client::ClientError;
use podstage_core::i18n::code_sentence;
use podstage_proto::api::{
    LibraryUpdate, SteamAction, SteamGame, SteamOrder, SteamOrderRequest, SteamWait, SteamWork,
};
use podstage_proto::{Code, Sid};
use podstage_sdlui::tr;
use podstage_sdlui::widgets::color;

use super::merge::{Offer, Order, Room, is_ordered, work};
use crate::screens::choice::{Act, Answer, Choice};
use crate::screens::pc::{Key, Pc, refused};
use crate::screens::{App, Msg};

/// A size in the units of the web UI, whole from 10 GB on.
pub(super) fn size_text(bytes: u64) -> String {
    let gb = bytes as f64 / f64::from(1 << 30);
    if gb >= 9.95 {
        format!("{gb:.0} GB")
    } else if gb >= 1.0 {
        format!("{gb:.1} GB")
    } else {
        format!("{:.0} MB", gb * 1024.0)
    }
}

pub(super) fn request(action: SteamAction, appid: u32, sandbox: &Sid) -> SteamOrderRequest {
    SteamOrderRequest {
        action,
        appid: Some(appid),
        sandbox: Some(sandbox.clone()),
        prefix: false,
    }
}

/// How much of an order is done, 0 to 1, once Steam names its size.
pub(super) fn done(order: &SteamOrder) -> Option<f32> {
    let total = order.total_bytes.filter(|total| *total > 0)?;
    let done = order.done_bytes?.min(total);
    Some((done as f64 / total as f64) as f32)
}

/// What an order that is not worked on waits for, as a row says it.
fn wait_text(lang: &str, waits: SteamWait) -> String {
    match waits {
        SteamWait::Session => tr(lang, "goes on once nobody plays", &[]),
        SteamWait::DesktopSteam => tr(lang, "goes on once Steam on the desktop is closed", &[]),
        SteamWait::SandboxSteam => tr(
            lang,
            "goes on once the sandbox's Steam on the desktop is closed",
            &[],
        ),
        SteamWait::Soon | SteamWait::Other(_) => tr(lang, "starts in a moment", &[]),
    }
}

/// The line of `order` under its name, in a list of orders in the order they
/// go.
pub(super) fn order_text(lang: &str, order: &Order) -> (String, color::Color) {
    let action = order.order.action;
    if order.failed() {
        let why = order.order.why.as_deref();
        let why = why.map(|why| tr(lang, why, &[]));
        let text = why.unwrap_or_else(|| tr(lang, "Steam did not manage it.", &[]));
        return (text, color::DANGER);
    }
    let text = if let Some(waits) = order.waits {
        wait_text(lang, waits)
    } else if order.runs() {
        let doing = match action {
            SteamAction::Update => tr(lang, "is being updated", &[]),
            SteamAction::Remove => tr(lang, "is being removed", &[]),
            SteamAction::Install | SteamAction::Other(_) => tr(lang, "is being installed", &[]),
        };
        match order.order.total_bytes {
            Some(total) => format!("{doing}, {}", size_text(total)),
            None => doing,
        }
    } else {
        match action {
            SteamAction::Update => tr(lang, "is updated after that", &[]),
            SteamAction::Remove => tr(lang, "is removed after that", &[]),
            SteamAction::Install | SteamAction::Other(_) => {
                tr(lang, "is installed after that", &[])
            }
        }
    };
    (text, color::SECONDARY)
}

/// An order the host did not take, in words.
fn not_taken(lang: &str, e: &ClientError) -> String {
    let ClientError::Api(api) = e else {
        return refused(lang, e);
    };
    match (api.code, api.extra.need_bytes, api.extra.free_bytes) {
        (Code::NoSpace, Some(need), Some(free)) => tr(
            lang,
            "Not enough space: {need} are needed, {free} are free.",
            &[("need", &size_text(need)), ("free", &size_text(free))],
        ),
        (Code::DesktopSteam, ..) => tr(
            lang,
            "Steam is open on the PC's desktop. Close it there and try again.",
            &[],
        ),
        (Code::NoSpace | Code::NoLogin | Code::Busy, ..) => {
            code_sentence(lang, api.code).unwrap_or_else(|| api.detail.clone())
        }
        _ => refused(lang, e),
    }
}

/// Its update waits and can be ordered. A host before `updatable` says it
/// with `removable` alone.
pub(super) fn can_update(game: &SteamGame) -> bool {
    game.installed
        && (game.updatable || game.removable)
        && game.update == Some(LibraryUpdate::Waiting)
}

impl App {
    /// Every update that waits and can be ordered: its host and the account
    /// it is ordered with.
    pub(super) fn updates(&self) -> Vec<(Key, Sid, u32)> {
        let mut all: Vec<(Key, Sid, u32)> = Vec::new();
        for pc in self.pcs.iter().filter(|pc| self.gives_games(pc)) {
            for (sandbox, answer) in pc.steam_games() {
                for game in &answer.games {
                    let waits = can_update(game)
                        && !is_ordered(work(pc), game.appid)
                        && !all.iter().any(|u| (u.0, u.2) == (pc.key, game.appid));
                    if waits {
                        all.push((pc.key, sandbox.clone(), game.appid));
                    }
                }
            }
        }
        all
    }

    /// Orders every update that waits, with one order for each account.
    pub(super) fn order_updates(&mut self) {
        let mut asked: Vec<(Key, Sid)> = Vec::new();
        for (host, sandbox, _) in self.updates() {
            if asked.contains(&(host, sandbox.clone())) {
                continue;
            }
            asked.push((host, sandbox.clone()));
            let every = SteamOrderRequest {
                action: SteamAction::Update,
                appid: None,
                sandbox: Some(sandbox),
                prefix: false,
            };
            self.order(host, every);
        }
    }

    pub(in crate::screens) fn order(&mut self, host: Key, request: SteamOrderRequest) {
        if let Some(client) = self.pc(host).and_then(|pc| pc.client.clone()) {
            self.ask(host, move || Msg::SteamWork(client.steam_order(&request)));
        }
    }

    pub(in crate::screens) fn cancel_order(&mut self, host: Key, appid: u32) {
        if let Some(client) = self.pc(host).and_then(|pc| pc.client.clone()) {
            self.ask(host, move || Msg::SteamWork(client.steam_cancel(appid)));
        }
    }

    /// The host's orders after one was added or taken away.
    pub(in crate::screens) fn work_answered(
        &mut self,
        host: Key,
        answer: Result<SteamWork, ClientError>,
    ) {
        match answer {
            Ok(work) => {
                let Some(pc) = self.pc_mut(host) else { return };
                pc.shelf.polled_ms = None;
                if let Some(state) = &mut pc.state {
                    state.steam = Some(work);
                }
                self.list_games();
            }
            Err(e) => {
                if !self.failed(host, &e) {
                    let text = not_taken(self.lang(), &e);
                    self.note(self.of_host(host, text));
                }
            }
        }
        self.poll_soon(host);
    }

    /// `text` with the name of `host` before it where there are several.
    pub(super) fn of_host(&self, host: Key, text: String) -> String {
        match self.pc(host).filter(|_| self.several()) {
            Some(pc) => format!("{}: {text}", self.pc_name(pc)),
            None => text,
        }
    }

    /// Whether an open order ends, and what is done about a failed one.
    pub(super) fn order_question(&self, asked: &Order) -> Choice {
        let (lang, order) = (self.lang(), &asked.order);
        let name = [("name", order.name.as_str())];
        let end = Act::Cancel(asked.host, order.appid);
        if asked.failed() {
            let (why, ink) = order_text(lang, asked);
            let again = SteamOrderRequest {
                prefix: order.prefix,
                ..request(order.action, order.appid, &order.sandbox)
            };
            let answers = vec![
                Answer::new(tr(lang, "Try again", &[]), Act::Order(asked.host, again)),
                Answer::new(tr(lang, "Remove from the list", &[]), end),
                self.leave(),
            ];
            return Choice::new(order.name.clone(), vec![(why, ink)], answers);
        }
        let title = match order.action {
            SteamAction::Update => tr(lang, "Cancel the update of {name}?", &name),
            SteamAction::Remove => tr(lang, "Keep {name}?", &name),
            SteamAction::Install | SteamAction::Other(_) => {
                tr(lang, "Cancel the install of {name}?", &name)
            }
        };
        let answers = vec![
            Answer::new(tr(lang, "Yes", &[]), end),
            Answer::new(tr(lang, "No", &[]), Act::Close),
        ];
        Choice::new(title, Vec::new(), answers)
    }

    /// Where `offer` goes, with what it takes and what is free there.
    pub(super) fn install_question(&self, offer: &Offer) -> Choice {
        let lang = self.lang();
        let order = |room: &Room| {
            let request = request(SteamAction::Install, offer.appid, &room.sandbox);
            Act::Order(room.host, request)
        };
        let free = |room: &Room| room.free.map(size_text);
        let mut lines = vec![(self.size_line(offer), color::TEXT)];
        let mut answers: Vec<Answer> = match &offer.rooms[..] {
            [room] => {
                if let Some(free) = free(room) {
                    let free = tr(lang, "{size} are free.", &[("size", &free)]);
                    lines[0].0 = format!("{} {free}", lines[0].0);
                }
                vec![Answer::new(tr(lang, "Install", &[]), order(room)).enabled(room.fits())]
            }
            rooms => {
                lines.push((tr(lang, "Where to?", &[]), color::TEXT));
                let label = |room: &Room| {
                    let place = self.room_name(room);
                    match free(room) {
                        Some(free) => tr(
                            lang,
                            "{place}, {size} free",
                            &[("place", &place), ("size", &free)],
                        ),
                        None => place,
                    }
                };
                let answer = |room| Answer::new(label(room), order(room)).enabled(room.fits());
                rooms.iter().map(answer).collect()
            }
        };
        let full = offer.rooms.iter().all(|room| !room.fits());
        if let Some(room) = offer.rooms.first().filter(|_| full) {
            let spare = size_text(room.spare);
            let line = tr(
                lang,
                "That is not enough: {size} have to stay free beside it.",
                &[("size", &spare)],
            );
            lines.push((line, color::WARNING));
        } else if let Some(line) = self.later_line(offer) {
            lines.push((line, color::SECONDARY));
        }
        answers.push(self.leave());
        let title = tr(lang, "Install {name}?", &[("name", &offer.name)]);
        Choice::new(title, lines, answers)
    }

    /// Where somebody plays now, `offer` is installed after that.
    fn later_line(&self, offer: &Offer) -> Option<String> {
        let lang = self.lang();
        let mut hosts: Vec<Key> = offer.rooms.iter().map(|room| room.host).collect();
        hosts.dedup();
        let one = hosts.len() == 1;
        hosts.retain(|host| self.plays_on(*host));
        if hosts.is_empty() {
            return None;
        }
        Some(if one {
            tr(lang, "It is installed once nobody plays there.", &[])
        } else {
            let hosts = [("host", &*self.names_of(&hosts))];
            tr(
                lang,
                "On {host} it is installed once nobody plays there.",
                &hosts,
            )
        })
    }

    /// What `offer` takes, as far as Steam says so.
    fn size_line(&self, offer: &Offer) -> String {
        let lang = self.lang();
        match offer.rooms.iter().find_map(|room| room.size) {
            Some(size) => tr(lang, "It takes {size}.", &[("size", &size_text(size))]),
            None => tr(lang, "Steam does not say yet how much it takes.", &[]),
        }
    }

    /// Where an install goes: a PC, or a sandbox for itself.
    fn room_name(&self, room: &Room) -> String {
        if room.own {
            return self.place_name(room.host, &room.sandbox);
        }
        let pc = self.pc(room.host);
        pc.map_or_else(String::new, |pc| self.pc_name(pc))
    }

    fn plays_on(&self, host: Key) -> bool {
        let state = self.pc(host).and_then(|pc: &Pc| pc.state.as_ref());
        state.is_some_and(|s| !s.sessions.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_size_is_in_the_units_of_the_web_ui_and_short() {
        let gb = 1u64 << 30;
        assert_eq!(size_text(42 * gb), "42 GB");
        assert_eq!(size_text(gb * 3 / 2), "1.5 GB");
        assert_eq!(size_text(600 << 20), "600 MB");
    }
}
