//! The start page (F-CLT-04): a tile per sandbox this device may open and
//! Menu; where it manages also a "New sandbox" tile with its name entry
//! (F-DEV-13). With one host its name is in the header; from the second on
//! the tiles stand in groups under the names of their PCs ([`groups`]). The
//! header leads to the list of games where there is one.

use std::cell::Cell;
use std::ops::Range;

use podstage_proto::Sid;
use podstage_proto::api::PlaySandbox;
use podstage_sdlui::chrome::wrapped_height;
use podstage_sdlui::theme::{BODY, S16, SIDE};
use podstage_sdlui::widgets::{Text, color};
use podstage_sdlui::{
    Action, Bind, Dir, Frame, Grid, Header, Hints, Id, Link, Pill, Rect, Status, Tile, tr,
};

use super::entry::{Field, Typed};
use super::games::Games;
use super::pc::{Key, Pc};
use super::session::{Kind, screen_for};
use super::{App, Overlay, Page, Session, bottom};

mod groups;
mod new;

const COLUMNS: usize = 4;
/// The ids of the header's buttons, above every tile's.
const MENU: Id = 10_000;
const GAMES: Id = MENU + 1;

/// A button of the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Head {
    /// The list of games, while there is one ([`App::has_games`]).
    Games,
    Menu,
}

/// What a tile opens: a sandbox of a host, or without one "New sandbox"
/// there. Two hosts may have a sandbox of the same name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Place {
    host: Key,
    sandbox: Option<Sid>,
    /// What the host needs instead.
    help: Option<Help>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Help {
    /// The question about its other certificate.
    Check,
    Wake,
}

/// The tiles of a host as its last state lists them.
pub(super) struct Group {
    host: Key,
    places: Vec<Place>,
    /// Its first answer is still to come.
    awaited: bool,
}

pub struct Tiles {
    grid: Grid,
    /// The button of the header the focus is on.
    head: Option<Head>,
    /// The header has the button of the games.
    games: bool,
    /// The name entry of a new sandbox and the host it is for.
    pub entry: Option<(Key, Field)>,
    pub note: String,
    places: Vec<Place>,
    /// Each host and which of `places` are its tiles.
    groups: Vec<(Key, Range<usize>)>,
    /// Every place ever listed. A tile's pointer id is its place here, so a
    /// list that changes under a press never turns it into another one's.
    seen: Vec<Place>,
    /// The pointer was last on a tile that is listed no more: the confirm of
    /// that click does nothing.
    missed: bool,
    /// The tile the user put the focus on, kept among several hosts: the
    /// tiles of the others come and go in their own time.
    wanted: Option<Place>,
    /// The first row drawn last among several hosts, as [`Grid`]'s.
    top: Cell<usize>,
}

impl Tiles {
    /// The tiles of `groups`, the focus on the sandbox `opened` when it is
    /// one of them.
    pub(super) fn new(groups: Vec<Group>, games: bool, opened: Option<(Key, Sid)>) -> Tiles {
        let mut tiles = Tiles {
            grid: Grid::new(0, COLUMNS),
            head: None,
            games,
            entry: None,
            note: String::new(),
            places: Vec::new(),
            groups: Vec::new(),
            seen: Vec::new(),
            missed: false,
            wanted: opened.map(|(host, sandbox)| Place {
                host,
                sandbox: Some(sandbox),
                help: None,
            }),
            top: Cell::new(0),
        };
        tiles.list(groups, games);
        tiles
    }

    fn place(&self) -> Option<&Place> {
        self.places.get(self.grid.focus())
    }

    /// The sandbox the focus is on; none for "New sandbox".
    pub fn selected(&self) -> Option<Sid> {
        self.place()?.sandbox.clone()
    }

    /// The host of the tile the focus is on.
    pub(super) fn host(&self) -> Option<Key> {
        self.place().map(|p| p.host)
    }

    /// The button of the header that has the focus: Menu while there is no
    /// tile.
    fn head(&self) -> Option<Head> {
        self.head.or(self.grid.is_empty().then_some(Head::Menu))
    }

    /// Moves between the header's buttons and down to the tiles.
    fn go_in_head(&mut self, dir: Dir) {
        match dir {
            Dir::Down if self.head.is_some() => {
                self.head = None;
                self.keep();
            }
            Dir::Left if self.games => self.head = Some(Head::Games),
            Dir::Right if self.games => self.head = Some(Head::Menu),
            _ => {}
        }
    }

    /// Lists `groups` anew, the focus where it was. A host that no longer
    /// lets this device make sandboxes takes its name entry with the tile.
    pub(super) fn list(&mut self, groups: Vec<Group>, games: bool) {
        self.games = games;
        if !games && self.head == Some(Head::Games) {
            self.head = Some(Head::Menu);
        }
        let several = groups.len() > 1;
        let wanted = self.wanted.take();
        let wanted = wanted.or_else(|| self.place().filter(|_| !several).cloned());
        let bare = |host: Key| {
            let mut own = self.places.iter().filter(|p| p.host == host).peekable();
            own.peek().is_some() && own.all(|p| p.sandbox.is_none())
        };
        let to_first = wanted
            .as_ref()
            .is_some_and(|w| w.help.is_some() || (w.sandbox.is_none() && bare(w.host)));
        let awaited = groups.first().is_some_and(|g| g.awaited);
        self.places.clear();
        self.groups.clear();
        for group in groups {
            let start = self.places.len();
            self.places.extend(group.places);
            self.groups.push((group.host, start..self.places.len()));
        }
        for place in &self.places {
            if !self.seen.contains(place) {
                self.seen.push(place.clone());
            }
        }
        let adds = |host: Key| {
            let new = Place {
                host,
                sandbox: None,
                help: None,
            };
            self.places.contains(&new)
        };
        if self.entry.as_ref().is_some_and(|(host, _)| !adds(*host)) {
            self.entry = None;
        }
        self.grid.set_len(self.places.len());
        let at = wanted.as_ref().and_then(|w| {
            // The first sandbox of a host takes the focus from "New sandbox"
            // and from what the host needed before.
            let found = |p: &Place| if to_first { p.host == w.host } else { p == w };
            self.places.iter().position(found)
        });
        if let Some(at) = at {
            self.grid.set_focus(at);
        }
        if several {
            // Until the host used last answers or fails to, the focus waits
            // for its first tile; then it stays where it is.
            self.wanted = match at {
                Some(_) => self.place().cloned(),
                None if wanted.is_none() && !awaited => self.place().cloned(),
                None => wanted,
            };
        }
    }

    /// Moves over the tiles, from group to group; false at the edge.
    fn go(&mut self, dir: Dir) -> bool {
        let at = self.grid.focus();
        let filled: Vec<&Range<usize>> = self
            .groups
            .iter()
            .map(|(_, tiles)| tiles)
            .filter(|tiles| !tiles.is_empty())
            .collect();
        let Some(group) = filled.iter().position(|tiles| tiles.contains(&at)) else {
            return false;
        };
        let tiles = filled[group];
        let mut own = Grid::new(tiles.len(), COLUMNS);
        own.set_focus(at - tiles.start);
        let column = own.focus() % COLUMNS;
        let to = if own.go(dir) {
            tiles.start + own.focus()
        } else {
            match dir {
                Dir::Down if group + 1 < filled.len() => {
                    let next = filled[group + 1];
                    (next.start + column).min(next.end - 1)
                }
                Dir::Up if group > 0 => {
                    let above = filled[group - 1];
                    let row = (above.len() - 1) / COLUMNS * COLUMNS;
                    (above.start + row + column).min(above.end - 1)
                }
                _ => return false,
            }
        };
        self.grid.set_focus(to);
        self.keep();
        true
    }

    /// The user put the focus where it is.
    fn keep(&mut self) {
        if self.groups.len() > 1 {
            self.wanted = self.place().cloned();
        }
    }

    pub(super) fn point(&mut self, id: Id) {
        match &mut self.entry {
            Some((_, field)) => field.point(id),
            None if id == MENU => self.head = Some(Head::Menu),
            None if id == GAMES => self.head = Some(Head::Games),
            None => {
                let place = self.seen.get(id);
                let at = place.and_then(|place| self.places.iter().position(|p| p == place));
                self.missed = at.is_none();
                if let Some(at) = at {
                    self.head = None;
                    self.grid.set_focus(at);
                    self.keep();
                }
            }
        }
    }

    /// The pointer's ids of `tiles`.
    fn ids(&self, tiles: Range<usize>) -> Vec<Id> {
        let id = |place| {
            // `list` puts every place the page shows there.
            let at = self.seen.iter().position(|p| p == place);
            at.unwrap_or_default()
        };
        self.places[tiles].iter().map(id).collect()
    }
}

impl App {
    /// The sandboxes this device may open on the page's host.
    pub fn shown(&self) -> Vec<PlaySandbox> {
        self.host().shown()
    }

    /// Whether this device manages the page's host.
    pub fn manages(&self) -> bool {
        self.host().manages()
    }

    /// The line of a host without a sandbox for this device
    /// ([`Pc::no_sandbox`]).
    pub fn no_sandbox(&self) -> Option<String> {
        self.host().no_sandbox(self.lang())
    }

    /// The tiles of every host, the one used last first.
    pub(super) fn groups(&self) -> Vec<Group> {
        let group = |pc: &Pc| {
            let place = |sandbox| Place {
                host: pc.key,
                sandbox,
                help: None,
            };
            let help = if pc.changed.is_some() {
                Some(Help::Check)
            } else {
                self.can_wake(pc).then_some(Help::Wake)
            };
            let mut places = Vec::new();
            if self.several() && help.is_some() {
                places.push(Place {
                    help,
                    ..place(None)
                });
            } else if self.lists(pc) {
                places.extend(pc.shown().into_iter().map(|s| place(Some(s.name))));
                if pc.manages() {
                    places.push(place(None));
                }
            }
            Group {
                host: pc.key,
                places,
                awaited: self.lists(pc) && pc.state.is_none(),
            }
        };
        self.pcs.iter().map(group).collect()
    }

    /// The start page or the games, whichever shows, lists what the hosts
    /// last answered.
    pub(super) fn list_all(&mut self) {
        let (groups, games) = (self.groups(), self.has_games());
        if let Page::Tiles(tiles) = &mut self.page {
            tiles.list(groups, games);
        }
        self.list_games();
    }

    pub(super) fn on_tiles(&mut self, a: &Action) {
        let Page::Tiles(page) = &mut self.page else {
            return;
        };
        if let Some((host, field)) = &mut page.entry {
            let host = *host;
            match field.on(a) {
                Typed::Pending => {}
                Typed::Cancelled => {
                    page.entry = None;
                    self.generation += 1;
                }
                Typed::Done(name) => self.create(host, name),
            }
            return;
        }
        if std::mem::take(&mut page.missed) && *a == Action::Confirm {
            return;
        }
        match a {
            Action::Menu => self.open_menu(),
            Action::Extra => self.open_games(Games::default()),
            Action::Confirm if page.head() == Some(Head::Menu) => self.open_menu(),
            Action::Confirm if page.head() == Some(Head::Games) => {
                self.open_games(Games::default());
            }
            Action::Confirm => match page.place().cloned() {
                Some(Place {
                    host,
                    sandbox: Some(sandbox),
                    ..
                }) => self.go(Page::Session(Session::new(host, sandbox))),
                Some(Place {
                    host,
                    help: Some(help),
                    ..
                }) => match help {
                    Help::Check => self.ask_trust(host, None),
                    Help::Wake => self.wake(host),
                },
                Some(Place { host, .. }) => self.enter_name(host),
                None => {}
            },
            Action::Move(dir) if page.head().is_some() => page.go_in_head(*dir),
            Action::Move(dir) => {
                if !page.go(*dir) && *dir == Dir::Up {
                    // Menu has a button of its own on a pad.
                    let games = page.games;
                    page.head = Some(if games { Head::Games } else { Head::Menu });
                }
            }
            _ => {}
        }
    }

    /// The pill of a sandbox's tile and whether its name is grey.
    pub(super) fn tile_pill(&self, pc: &Pc, sandbox: &PlaySandbox) -> (Option<Pill>, bool) {
        let lang = self.lang();
        let Some(state) = &pc.state else {
            return (None, false);
        };
        let busy = self.busy_with(pc.key, &sandbox.name);
        let local = pc.local.get(&sandbox.name).cloned().unwrap_or_default();
        let (label, status) = match screen_for(state, sandbox, &local, busy).0 {
            Kind::Running | Kind::Returned => (tr(lang, "running", &[]), Status::Running),
            Kind::Busy | Kind::Starting => (tr(lang, "starting", &[]), Status::Starting),
            Kind::Error => (tr(lang, "start failed", &[]), Status::Failed),
            Kind::Blocked => (tr(lang, "blocked", &[]), Status::Blocked),
            Kind::Ready => (tr(lang, "ready", &[]), Status::Ready),
        };
        let dim = matches!(status, Status::Failed | Status::Blocked);
        (Some(Pill::new(label, status)), dim)
    }

    /// How the header's dot shows the host: down while the overlay about its
    /// silence or its certificate is open, retrying until its first state arrived.
    pub(super) fn link(&self) -> Link {
        if matches!(
            self.overlay,
            Some(Overlay::Unreachable(_) | Overlay::Trust(_) | Overlay::Wake(_))
        ) {
            Link::Down
        } else if self.host().state.is_none() {
            Link::Retrying
        } else {
            Link::Up
        }
    }

    pub(super) fn tiles_hints(&self, page: &Tiles, h: Hints) -> Hints {
        let lang = self.lang();
        if let Some((_, field)) = &page.entry {
            return field.hints(lang, h);
        }
        let confirm = if page.head() == Some(Head::Menu) {
            tr(lang, "Menu", &[])
        } else if page.head() == Some(Head::Games) {
            tr(lang, "Games", &[])
        } else if page.place().is_some_and(|p| p.help.is_some()) {
            tr(lang, "Select", &[])
        } else if page.selected().is_none() {
            tr(lang, "Create", &[])
        } else {
            tr(lang, "Open", &[])
        };
        let h = h.on(Bind::Confirm, confirm);
        let h = if page.games {
            h.on(Bind::Extra, tr(lang, "Games", &[]))
        } else {
            h
        };
        h.on(Bind::Menu, tr(lang, "Menu", &[]))
    }

    /// The tile of `place`: "New sandbox", what the host needs, or the
    /// sandbox with its pill and, while it runs, its preview.
    fn tile(&self, pc: &Pc, place: &Place) -> Tile {
        match place.help {
            Some(Help::Check) => return Tile::new(tr(self.lang(), "Check this PC", &[])),
            Some(Help::Wake) => return Tile::new(tr(self.lang(), "Wake up", &[])),
            None => {}
        }
        let Some(name) = &place.sandbox else {
            return Tile::new(tr(self.lang(), "New sandbox", &[])).add();
        };
        let mut tile = Tile::new(name.to_string());
        let mut all = pc.state.iter().flat_map(|s| &s.sandboxes);
        if let Some(sandbox) = all.find(|s| &s.name == name) {
            let (pill, dim) = self.tile_pill(pc, sandbox);
            tile = tile.dimmed(dim);
            if let Some(pill) = pill {
                let running = pill.status == Status::Running;
                tile = tile.pill(pill);
                if let Some(preview) = pc.previews.get(name).filter(|_| running) {
                    tile = tile.image(preview.clone());
                }
            }
        }
        tile
    }

    pub(super) fn view_tiles(&self, page: &Tiles, f: &mut Frame) {
        let lang = self.lang();
        if let Some((_, field)) = &page.entry {
            field.view(lang, f);
            return;
        }
        let several = self.several();
        let pc = &self.pcs[0];
        let host = pc
            .hello
            .as_ref()
            .map_or_else(|| pc.address().to_owned(), |h| h.host.clone());
        let (menu, games) = (tr(lang, "Menu", &[]), tr(lang, "Games", &[]));
        let head = page.head();
        let mut y = f.header(&Header {
            title: "podstage",
            host: (!several).then_some((&*host, self.link())),
            menu: Some((MENU, &menu, head == Some(Head::Menu))),
            to: page
                .games
                .then_some((GAMES, &*games, head == Some(Head::Games))),
            ..Header::default()
        });
        let width = f.width() - 2.0 * SIDE;
        let note = f.notice(
            SIDE,
            y,
            width.min(super::layout::COLUMN),
            &page.note,
            color::DANGER,
        );
        if note > 0.0 {
            y += note + S16;
        }
        let line = self.added_line();
        let added = f.notice(
            SIDE,
            y,
            width.min(super::layout::COLUMN),
            &line,
            color::SUCCESS,
        );
        if added > 0.0 {
            y += added + S16;
        }
        let area = Rect::new(SIDE, y, width, bottom(f) - y);
        if several {
            return self.view_groups(page, area, f);
        }
        if let Some(line) = self.no_sandbox() {
            let column = width.min(super::layout::COLUMN);
            let area = Rect::new(SIDE, y, column, wrapped_height(&line, BODY, column));
            f.text(area, &Text::new(line).color(color::SECONDARY).wrapped());
        }
        let ids = page.ids(0..page.places.len());
        let tiles: Vec<Tile> = page.places.iter().map(|p| self.tile(pc, p)).collect();
        // No tile shows the focus while the header has it. The page's own
        // grid keeps the scroll position, which a copy has to hand back: else
        // the tiles scroll away under a resting pointer.
        if head.is_some() {
            let unfocused = page.grid.unfocused();
            f.grid(area, &ids, &unfocused, &tiles);
            page.grid.keep_scroll(&unfocused);
        } else {
            f.grid(area, &ids, &page.grid, &tiles);
        }
    }
}
