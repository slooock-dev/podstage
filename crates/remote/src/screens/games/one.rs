//! The page of an installed Steam game on a host this device manages: play
//! it, order its update and its end, say which sandboxes show it and which
//! session starts with it. The sandboxes are read when the page opens.

use std::cell::Cell;

use podstage_client::ClientError;
use podstage_proto::Sid;
use podstage_proto::api::{Sandbox, SandboxPatch, SteamAction, SteamApp, SteamGame, SteamPlace};
use podstage_sdlui::{Action, Bind, Hints, Id, tr};

use super::merge::{Game, Place, is_ordered, work};
use super::orders::{can_update, request, size_text};
use super::{Games, Places};
use crate::screens::choice::{Act, Answer, Choice};
use crate::screens::pc::{Key, refused};
use crate::screens::{App, Msg, Overlay, Page, step};
use podstage_sdlui::widgets::color;

mod view;

pub struct OneGame {
    pub(in crate::screens) host: Key,
    pub(super) appid: u32,
    pub(super) name: String,
    /// The list it was opened from.
    pub(super) list: Box<Games>,
    /// The host's sandboxes with Steam, once they are read.
    boxes: Option<Vec<Sandbox>>,
    /// The apps a sandbox that shows every game shows.
    library: Vec<SteamApp>,
    focus: OneRow,
    pub(super) top: Cell<usize>,
    /// A change is on its way: no second one until it is answered.
    saving: bool,
    /// What a change came to that was not taken.
    pub note: String,
}

/// A row of the page. Its pointer id says what it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OneRow {
    Play,
    Update,
    /// Whether this sandbox shows the game.
    Shown(Sid),
    /// The session that starts with it.
    Start,
    Remove,
}

/// Every sandbox counts up from here.
const FIRST_BOX: Id = 10;

impl OneGame {
    fn id(&self, row: &OneRow) -> Id {
        match row {
            OneRow::Play => 0,
            OneRow::Update => 1,
            OneRow::Start => 2,
            OneRow::Remove => 3,
            OneRow::Shown(sid) => {
                let mut all = self.boxes.iter().flatten();
                FIRST_BOX + all.position(|b| b.name == *sid).unwrap_or_default()
            }
        }
    }

    fn sandbox(&self, sid: &Sid) -> Option<&Sandbox> {
        self.boxes.iter().flatten().find(|b| b.name == *sid)
    }

    /// `sandbox` shows the game, which lies where every sandbox can.
    fn shows(&self, sandbox: &Sandbox) -> bool {
        sandbox.apps.is_empty() || sandbox.apps.contains(&self.appid)
    }

    fn game(&self) -> Option<&Game> {
        let mut games = self.list.games.iter();
        games.find(|g| g.key.appid() == Some(self.appid))
    }

    /// Where it can be played on this host.
    fn places(&self) -> Vec<Place> {
        let places = self.game().into_iter().flat_map(|g| &g.places);
        places.filter(|p| p.host == self.host).cloned().collect()
    }

    /// The apps of `sandbox` without this one; none for the last one: an
    /// empty selection shows every game.
    fn without(&self, sandbox: &Sandbox) -> Option<Vec<u32>> {
        let every: Vec<u32> = self.library.iter().map(|app| app.appid).collect();
        let apps = if sandbox.apps.is_empty() {
            every
        } else {
            sandbox.apps.clone()
        };
        let left: Vec<u32> = apps.into_iter().filter(|id| *id != self.appid).collect();
        (!left.is_empty()).then_some(left)
    }
}

impl App {
    /// The game's page, asked about where several managed PCs have it.
    pub(super) fn ask_one(&mut self) {
        let Page::Games(page) = &mut self.page else {
            return;
        };
        page.keep();
        let Some(game) = page.selected() else { return };
        let Some(appid) = game.key.appid() else {
            return;
        };
        match game.managed[..] {
            [] => {}
            [host] => self.open_one(host, appid),
            _ => {
                let (title, hosts) = (game.name.clone(), game.managed.clone());
                let lang = self.lang();
                let pcs = hosts.iter().filter_map(|host| self.pc(*host));
                let mut answers: Vec<Answer> = pcs
                    .map(|pc| Answer::new(self.pc_name(pc), Act::Page(pc.key, appid)))
                    .collect();
                answers.push(self.leave());
                let lines = vec![(tr(lang, "On which PC?", &[]), color::TEXT)];
                self.open(Overlay::Choice(Choice::new(title, lines, answers)));
            }
        }
    }

    pub(in crate::screens) fn open_one(&mut self, host: Key, appid: u32) {
        let Some(client) = self.pc(host).and_then(|pc| pc.client.clone()) else {
            return;
        };
        let page = std::mem::replace(&mut self.page, Page::Missing(Vec::new()));
        let Page::Games(list) = page else {
            self.page = page;
            return;
        };
        let name = list.games.iter().find(|g| g.key.appid() == Some(appid));
        let name = name.map(|g| g.name.clone()).unwrap_or_default();
        self.go(Page::OneGame(OneGame {
            host,
            appid,
            name,
            list: Box::new(list),
            boxes: None,
            library: Vec::new(),
            focus: OneRow::Play,
            top: Cell::new(0),
            saving: false,
            note: String::new(),
        }));
        self.ask(host, move || {
            let read = client.sandboxes_list().and_then(|all| {
                let library = client.sandboxes_steam_library()?;
                Ok((all.sandboxes, library.apps))
            });
            Msg::Boxes(read)
        });
    }

    fn close_one(&mut self) {
        let page = std::mem::replace(&mut self.page, Page::Missing(Vec::new()));
        match page {
            Page::OneGame(one) => {
                self.go(Page::Games(*one.list));
                self.list_games();
            }
            page => self.page = page,
        }
    }

    /// The page closes once its game is gone from the host: removed here or
    /// by somebody else.
    pub(super) fn keep_one(&mut self) {
        let Page::OneGame(one) = &self.page else {
            return;
        };
        let answers = self.pc(one.host).is_some_and(|pc| self.gives_games(pc));
        let there = one.game().is_some_and(|g| g.managed.contains(&one.host));
        if answers && !there {
            self.close_one();
        }
    }

    pub(in crate::screens) fn boxes_answered(
        &mut self,
        host: Key,
        answer: Result<(Vec<Sandbox>, Vec<SteamApp>), ClientError>,
    ) {
        match answer {
            Ok((boxes, library)) => {
                let with_steam = boxes.into_iter().filter(|b| b.steam).collect();
                if let Page::OneGame(one) = &mut self.page
                    && one.host == host
                {
                    (one.boxes, one.library) = (Some(with_steam), library);
                    self.generation += 1;
                }
            }
            Err(e) => self.one_failed(host, &e),
        }
    }

    pub(in crate::screens) fn box_answered(
        &mut self,
        host: Key,
        answer: Result<Sandbox, ClientError>,
    ) {
        let Page::OneGame(one) = &mut self.page else {
            return;
        };
        one.saving = false;
        match answer {
            Ok(changed) => {
                let mut boxes = one.boxes.iter_mut().flatten();
                if let Some(old) = boxes.find(|b| b.name == changed.name) {
                    *old = changed;
                }
                if let Some(pc) = self.pc_mut(host) {
                    pc.shelf.polled_ms = None;
                }
            }
            Err(e) => self.one_failed(host, &e),
        }
    }

    fn one_failed(&mut self, host: Key, e: &ClientError) {
        if !self.failed(host, e) {
            let text = refused(self.lang(), e);
            self.note(text);
        }
    }

    /// The game as the accounts of the host have it: installed in one of
    /// them, the one with saves in a prefix first.
    fn one_steam(&self, one: &OneGame) -> Vec<(&Sid, &SteamGame)> {
        let all = self.pc(one.host).map(|pc| pc.steam_game(one.appid));
        let mut all: Vec<_> = all.unwrap_or_default();
        all.retain(|(_, game)| game.installed);
        all
    }

    /// The rows of the page, each while it does something.
    pub fn one_rows(&self, one: &OneGame) -> Vec<OneRow> {
        let steam = self.one_steam(one);
        let mut rows = Vec::new();
        if !one.places().is_empty() {
            rows.push(OneRow::Play);
        }
        let ordered = is_ordered(self.pc(one.host).and_then(work), one.appid);
        if !ordered && steam.iter().any(|(_, g)| can_update(g)) {
            rows.push(OneRow::Update);
        }
        if !self.is_alone(one) {
            let boxes = one.boxes.iter().flatten();
            rows.extend(boxes.map(|b| OneRow::Shown(b.name.clone())));
        }
        if !self.players(one).is_empty() {
            rows.push(OneRow::Start);
        }
        if !ordered && steam.iter().any(|(_, g)| g.removable) {
            rows.push(OneRow::Remove);
        }
        rows
    }

    /// It lies in the HOME of a sandbox, which alone can show it.
    fn is_alone(&self, one: &OneGame) -> bool {
        let steam = self.one_steam(one);
        steam
            .iter()
            .all(|(_, g)| g.place == Some(SteamPlace::Sandbox))
    }

    /// The sandboxes whose session can start with it.
    fn players<'a>(&self, one: &'a OneGame) -> Vec<&'a Sandbox> {
        let alone = self.is_alone(one);
        let places = one.places();
        let boxes = one.boxes.iter().flatten();
        boxes
            .filter(|b| match alone {
                true => places.iter().any(|p| p.sandbox == b.name),
                false => one.shows(b),
            })
            .collect()
    }

    pub(in crate::screens) fn point_one(&mut self, id: Id) {
        let Page::OneGame(one) = &self.page else {
            return;
        };
        let rows = self.one_rows(one);
        let row = rows.into_iter().find(|row| one.id(row) == id);
        if let (Some(row), Page::OneGame(one)) = (row, &mut self.page) {
            one.focus = row;
        }
    }

    /// Where the focus is in `rows`: a row that went gives it to the first.
    fn one_focus(one: &OneGame, rows: &[OneRow]) -> usize {
        rows.iter().position(|r| *r == one.focus).unwrap_or(0)
    }

    pub(in crate::screens) fn on_one(&mut self, a: &Action) {
        let Page::OneGame(one) = &self.page else {
            return;
        };
        let rows = self.one_rows(one);
        let mut at = Self::one_focus(one, &rows);
        step(&mut at, rows.len(), a);
        let row = rows.get(at).cloned();
        if let Page::OneGame(one) = &mut self.page {
            one.focus = row.clone().unwrap_or(OneRow::Play);
            one.note.clear();
        }
        match (a, row) {
            (Action::Back, _) => self.close_one(),
            (Action::Confirm, Some(row)) => self.press_one(&row),
            _ => {}
        }
    }

    fn press_one(&mut self, row: &OneRow) {
        let Page::OneGame(one) = &self.page else {
            return;
        };
        let (host, appid) = (one.host, one.appid);
        match row {
            OneRow::Play => {
                let places = one.places();
                let Some(game) = one.game().cloned() else {
                    return;
                };
                match &places[..] {
                    [] => {}
                    [place] => self.play(&game, place),
                    _ => self.open(Overlay::Places(Places::new(Game { places, ..game }))),
                }
            }
            OneRow::Update => {
                let steam = self.one_steam(one);
                if let Some((sandbox, _)) = steam.iter().find(|(_, g)| can_update(g)) {
                    let request = request(SteamAction::Update, appid, sandbox);
                    self.order(host, request);
                }
            }
            OneRow::Shown(sandbox) => self.show_in(&sandbox.clone()),
            OneRow::Start => self.press_start(),
            OneRow::Remove => {
                let question = self.remove_question(one);
                self.open(Overlay::Choice(question));
            }
        }
    }

    /// The game is taken into what `sandbox` shows, or out of it.
    fn show_in(&mut self, sandbox: &Sid) {
        let lang = self.lang().to_owned();
        let Page::OneGame(one) = &mut self.page else {
            return;
        };
        let Some(b) = one.sandbox(sandbox) else {
            return;
        };
        let apps = if one.shows(b) {
            one.without(b)
        } else {
            let with = b.apps.iter().copied().chain([one.appid]);
            Some(with.collect())
        };
        let Some(apps) = apps else {
            one.note = tr(
                &lang,
                "The last game of a sandbox cannot be taken out of it.",
                &[],
            );
            return;
        };
        self.patch(
            sandbox,
            SandboxPatch {
                apps: Some(apps),
                ..SandboxPatch::default()
            },
        );
    }

    fn patch(&mut self, sandbox: &Sid, patch: SandboxPatch) {
        let Page::OneGame(one) = &mut self.page else {
            return;
        };
        let host = one.host;
        if std::mem::replace(&mut one.saving, true) {
            return;
        }
        let client = self.pc(host).and_then(|pc| pc.client.clone());
        let Some(client) = client else { return };
        let sandbox = sandbox.clone();
        self.ask(host, move || {
            Msg::BoxPatched(client.sandboxes_patch(sandbox.as_str(), &patch))
        });
    }

    /// What `sandbox` starts with instead of this game, by name.
    fn starts_other(&self, one: &OneGame, sandbox: &Sandbox) -> Option<String> {
        if let Some(app) = sandbox.autostart_app {
            let named = one.library.iter().find(|a| a.appid == app);
            let name = named.map_or_else(|| app.to_string(), |a| a.name.clone());
            return (app != one.appid).then_some(name);
        }
        let id = sandbox.autostart_game.as_ref()?.as_str();
        let pc = self.pc(one.host)?;
        let named = pc.shelf.games.iter().flatten().find(|g| g.id == id);
        Some(named.map_or_else(|| id.to_owned(), |g| g.name.clone()))
    }

    /// One sandbox turns on or off at once; several are asked about, and so
    /// is one that starts with another game now.
    fn press_start(&mut self) {
        let Page::OneGame(one) = &self.page else {
            return;
        };
        let lang = self.lang();
        let players = self.players(one);
        let on = |b: &Sandbox| b.autostart_app == Some(one.appid);
        if let [only] = players[..]
            && (on(only) || self.starts_other(one, only).is_none())
        {
            let (sandbox, start) = (only.name.clone(), !on(only));
            return self.start_with(&sandbox, start);
        }
        let label = |b: &Sandbox| {
            let sandbox = [("sandbox", b.name.as_str())];
            if on(b) {
                tr(lang, "{sandbox}: no longer", &sandbox)
            } else if let Some(other) = self.starts_other(one, b) {
                tr(
                    lang,
                    "{sandbox}: in place of {name}",
                    &[("sandbox", b.name.as_str()), ("name", &other)],
                )
            } else {
                b.name.to_string()
            }
        };
        let answer = |b: &&Sandbox| Answer::new(label(b), Act::StartWith(b.name.clone(), !on(b)));
        let mut answers: Vec<Answer> = players.iter().map(answer).collect();
        answers.push(self.leave());
        let line = tr(lang, "The session of which sandbox starts with it?", &[]);
        let question = Choice::new(one.name.clone(), vec![(line, color::TEXT)], answers);
        self.open(Overlay::Choice(question));
    }

    /// The session of `sandbox` starts with the game, or no more. A
    /// selection has to name what its session starts with.
    pub(in crate::screens) fn start_with(&mut self, sandbox: &Sid, on: bool) {
        let Page::OneGame(one) = &self.page else {
            return;
        };
        let Some(b) = one.sandbox(sandbox) else {
            return;
        };
        let with = || b.apps.iter().copied().chain([one.appid]).collect();
        let patch = SandboxPatch {
            apps: (on && !one.shows(b)).then(with),
            autostart_app: Some(on.then_some(one.appid)),
            ..SandboxPatch::default()
        };
        self.patch(sandbox, patch);
    }

    /// Whether the game goes, and with which saves: those in a prefix stay
    /// unless an answer names them.
    fn remove_question(&self, one: &OneGame) -> Choice {
        let lang = self.lang();
        let steam = self.one_steam(one);
        let mut lines = Vec::new();
        if let Some(size) = steam.iter().find_map(|(_, g)| g.size_bytes) {
            let line = tr(lang, "{size} get free.", &[("size", &size_text(size))]);
            lines.push((line, color::TEXT));
        }
        let mut answers = Vec::new();
        let gone = steam.iter().filter(|(_, g)| g.removable);
        if let Some((sandbox, _)) = gone.clone().next() {
            let request = request(SteamAction::Remove, one.appid, sandbox);
            let label = tr(lang, "Remove", &[]);
            answers.push(Answer::new(label, Act::Order(one.host, request)).deletes());
        }
        let line = tr(
            lang,
            "Files in the game's own folder go with it in every sandbox: mods, and the saves some games keep there.",
            &[],
        );
        lines.push((line, color::TEXT));
        let saves: Vec<_> = gone.filter(|(_, g)| g.prefix).collect();
        if !saves.is_empty() {
            let line = tr(
                lang,
                "Other saves in the sandbox stay, unless they go with it. Steam Cloud keeps what it has.",
                &[],
            );
            lines.push((line, color::SECONDARY));
        }
        for (sandbox, _) in saves {
            let mut request = request(SteamAction::Remove, one.appid, sandbox);
            request.prefix = true;
            let label = tr(
                lang,
                "Remove with the saves in {sandbox}",
                &[("sandbox", sandbox.as_str())],
            );
            answers.push(Answer::new(label, Act::Order(one.host, request)).deletes());
        }
        answers.push(self.leave());
        let title = tr(lang, "Remove {name}?", &[("name", &one.name)]);
        Choice::new(title, lines, answers)
    }

    pub(in crate::screens) fn one_hints(&self, one: &OneGame, h: Hints) -> Hints {
        let lang = self.lang();
        let h = if self.one_rows(one).is_empty() {
            h
        } else {
            h.on(Bind::Confirm, tr(lang, "Select", &[]))
        };
        h.on(Bind::Back, tr(lang, "Back", &[]))
    }
}
