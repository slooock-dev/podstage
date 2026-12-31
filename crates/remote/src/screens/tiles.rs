//! The sandbox tiles (F-CLT-04): one per sandbox this device may open, the
//! host's name and Menu; on a device that manages also a "New sandbox" tile
//! with its name entry (F-DEV-13).

use podstage_proto::Sid;
use podstage_proto::api::{PlaySandbox, SandboxNew};
use podstage_sdlui::chrome::wrapped_height;
use podstage_sdlui::theme::{BODY, S16, SIDE};
use podstage_sdlui::widgets::{Text, color};
use podstage_sdlui::{
    Action, Bind, Dir, Frame, Grid, Header, Hints, Id, Link, Pill, Rect, Status, Tile, tr,
};

use super::entry::{Field, Typed};
use super::session::{Kind, screen_for};
use super::{App, Msg, Overlay, Page, Session, bottom};

const COLUMNS: usize = 4;
/// The id of the Menu button.
const MENU: Id = 10_000;
/// The id of "New sandbox".
const NEW: Id = MENU + 1;
/// A sandbox name: a unit instance and a folder.
const NAME_MAX: usize = 32;
const NAME_ROWS: [&str; 3] = ["abcdefghijklm", "nopqrstuvwxyz", "0123456789-_"];

pub struct Tiles {
    grid: Grid,
    /// The focus is on the Menu button.
    on_menu: bool,
    pub entry: Option<Field>,
    pub note: String,
    names: Vec<Sid>,
    /// Every sandbox ever listed. A tile's pointer id is its sandbox's place
    /// here, so a list that changes under a press never turns it into another
    /// sandbox's.
    seen: Vec<Sid>,
    /// The pointer was last on a sandbox that is listed no more: the confirm
    /// of that click does nothing.
    missed: bool,
    /// The last tile is "New sandbox".
    adds: bool,
}

impl Default for Tiles {
    fn default() -> Tiles {
        Tiles {
            grid: Grid::new(0, COLUMNS),
            on_menu: false,
            entry: None,
            note: String::new(),
            names: Vec::new(),
            seen: Vec::new(),
            missed: false,
            adds: false,
        }
    }
}

impl Tiles {
    /// The sandbox the focus is on; none for "New sandbox".
    pub fn selected(&self) -> Option<Sid> {
        self.names.get(self.grid.focus()).cloned()
    }

    /// The Menu button has the focus, as it does while there is no tile.
    fn on_menu(&self) -> bool {
        self.on_menu || self.grid.is_empty()
    }

    /// The tiles of `shown`, the focus on `selected` when it is one of them;
    /// `adds`: this device makes sandboxes. One that no longer does loses
    /// the name entry with the tile.
    pub(super) fn select(&mut self, selected: Option<&Sid>, shown: &[PlaySandbox], adds: bool) {
        let was_new = !self.names.is_empty() && self.grid.focus() == self.names.len();
        self.names = shown.iter().map(|s| s.name.clone()).collect();
        for name in &self.names {
            if !self.seen.contains(name) {
                self.seen.push(name.clone());
            }
        }
        self.adds = adds;
        if !adds {
            self.entry = None;
        }
        self.grid.set_len(self.names.len() + usize::from(adds));
        match selected.and_then(|s| self.names.iter().position(|n| n == s)) {
            Some(at) => self.grid.set_focus(at),
            None if was_new && adds => self.grid.set_focus(self.names.len()),
            None => {}
        }
    }

    pub(super) fn point(&mut self, id: Id) {
        match &mut self.entry {
            Some(field) => field.point(id),
            None if id == MENU => self.on_menu = true,
            None => {
                let at = if id == NEW {
                    self.adds.then_some(self.names.len())
                } else {
                    let name = self.seen.get(id);
                    name.and_then(|name| self.names.iter().position(|n| n == name))
                };
                self.missed = at.is_none();
                if let Some(at) = at {
                    self.on_menu = false;
                    self.grid.set_focus(at);
                }
            }
        }
    }

    /// The pointer's id of `name`'s tile.
    fn id(&self, name: &Sid) -> Id {
        // `select` lists every sandbox the page shows.
        let at = self.seen.iter().position(|n| n == name);
        at.unwrap_or_default()
    }
}

/// A name `config` accepts: `[a-z0-9][a-z0-9_-]*`.
fn name_problem(lang: &str, name: &str) -> Option<String> {
    let first = name.chars().next();
    (!first.is_some_and(|c| c.is_ascii_alphanumeric()))
        .then(|| tr(lang, "Start with a letter or digit.", &[]))
}

impl App {
    /// The sandboxes this device may open, as the host listed them.
    pub fn shown(&self) -> Vec<PlaySandbox> {
        self.host_state
            .iter()
            .flat_map(|s| &s.sandboxes)
            .filter(|s| s.allowed)
            .cloned()
            .collect()
    }

    /// Whether this device manages the host: it makes sandboxes and changes
    /// them. Not before the first state says so.
    pub fn manages(&self) -> bool {
        self.host_state.as_ref().is_some_and(|s| s.right.manages())
    }

    /// The line in place of the tiles of a device that only plays and may
    /// open no sandbox: it cannot help itself.
    pub fn no_sandbox(&self) -> Option<String> {
        let state = self.host_state.as_ref()?;
        let none = !state.right.manages() && !state.sandboxes.iter().any(|s| s.allowed);
        none.then(|| {
            tr(
                self.lang(),
                "No sandbox for this device yet. Create or open one for it on the host, or let it manage there.",
                &[],
            )
        })
    }

    pub(super) fn on_tiles(&mut self, a: &Action) {
        let lang = self.lang().to_owned();
        let shown = self.shown();
        let Page::Tiles(page) = &mut self.page else {
            return;
        };
        if let Some(field) = &mut page.entry {
            match field.on(a) {
                Typed::Pending => {}
                Typed::Cancelled => {
                    page.entry = None;
                    self.generation += 1;
                }
                Typed::Done(name) => self.create(name),
            }
            return;
        }
        if std::mem::take(&mut page.missed) && *a == Action::Confirm {
            return;
        }
        match a {
            Action::Menu => self.open_menu(),
            Action::Confirm if page.on_menu() => self.open_menu(),
            Action::Confirm => match shown.get(page.grid.focus()) {
                Some(sandbox) => {
                    let session = Session::new(sandbox.name.clone());
                    self.go(Page::Session(session));
                }
                None => {
                    let title = tr(&lang, "New sandbox", &[]);
                    let field = Field::new(title, &NAME_ROWS, NAME_MAX, "");
                    page.entry = Some(field.placeholder(tr(&lang, "Type a name", &[])));
                    self.generation += 1;
                }
            },
            Action::Move(Dir::Down) if page.on_menu => page.on_menu = false,
            Action::Move(dir) if !page.on_menu() => {
                let moved = page.grid.go(*dir);
                page.on_menu = !moved && *dir == Dir::Up;
            }
            _ => {}
        }
    }

    fn create(&mut self, name: String) {
        let lang = self.lang().to_owned();
        let client = self.client();
        let Page::Tiles(page) = &mut self.page else {
            return;
        };
        if let Some(problem) = name_problem(&lang, &name) {
            if let Some(field) = &mut page.entry {
                field.error = problem;
            }
            return;
        }
        let Some(client) = client else { return };
        let request: Result<SandboxNew, _> =
            serde_json::from_value(serde_json::json!({ "name": name }));
        if let Ok(request) = request {
            self.call(move || Msg::Created(client.sandboxes_add(&request).map(|s| s.name)));
        }
    }

    /// The pill of a sandbox's tile and whether its name is grey.
    pub(super) fn tile_pill(&self, sandbox: &PlaySandbox) -> (Option<Pill>, bool) {
        let lang = self.lang();
        let Some(state) = &self.host_state else {
            return (None, false);
        };
        let busy = self.busy_with(&sandbox.name);
        let local = self.local.get(&sandbox.name).cloned().unwrap_or_default();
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

    /// How the header's dot shows the host: down while the unreachable
    /// overlay is open, retrying until its first state arrived.
    pub(super) fn link(&self) -> Link {
        if matches!(self.overlay, Some(Overlay::Unreachable(_))) {
            Link::Down
        } else if self.host_state.is_none() {
            Link::Retrying
        } else {
            Link::Up
        }
    }

    pub(super) fn tiles_hints(&self, page: &Tiles, h: Hints) -> Hints {
        let lang = self.lang();
        if let Some(field) = &page.entry {
            return field.hints(lang, h);
        }
        let confirm = if page.on_menu() {
            tr(lang, "Menu", &[])
        } else if page.selected().is_none() {
            tr(lang, "Create", &[])
        } else {
            tr(lang, "Open", &[])
        };
        h.on(Bind::Confirm, confirm)
            .on(Bind::Menu, tr(lang, "Menu", &[]))
    }

    pub(super) fn view_tiles(&self, page: &Tiles, f: &mut Frame) {
        let lang = self.lang();
        if let Some(field) = &page.entry {
            field.view(lang, f);
            return;
        }
        let host = self.hello.as_ref().map_or_else(
            || self.state.host.trim_start_matches("http://").to_owned(),
            |h| h.host.clone(),
        );
        let menu = tr(lang, "Menu", &[]);
        let mut y = f.header(&Header {
            title: "podstage",
            host: Some((&host, self.link())),
            menu: Some((MENU, &menu, page.on_menu())),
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
        if let Some(line) = self.no_sandbox() {
            let column = width.min(super::layout::COLUMN);
            let area = Rect::new(SIDE, y, column, wrapped_height(&line, BODY, column));
            f.text(area, &Text::new(line).color(color::SECONDARY).wrapped());
        }
        let shown = self.shown();
        let mut ids: Vec<Id> = shown.iter().map(|s| page.id(&s.name)).collect();
        let mut tiles: Vec<Tile> = shown
            .iter()
            .map(|s| {
                let (pill, dim) = self.tile_pill(s);
                let mut tile = Tile::new(s.name.to_string()).dimmed(dim);
                if let Some(pill) = pill {
                    let running = pill.status == Status::Running;
                    tile = tile.pill(pill);
                    if let Some(preview) = self.previews.get(&s.name).filter(|_| running) {
                        tile = tile.image(preview.clone());
                    }
                }
                tile
            })
            .collect();
        if page.adds {
            ids.push(NEW);
            tiles.push(Tile::new(tr(lang, "New sandbox", &[])).add());
        }
        let area = Rect::new(SIDE, y, width, bottom(f) - y);
        // No tile shows the focus while the Menu button has it. The page's own
        // grid keeps the scroll position, which a copy has to hand back: else
        // the tiles scroll away under a resting pointer.
        if page.on_menu() {
            let unfocused = page.grid.unfocused();
            f.grid(area, &ids, &unfocused, &tiles);
            page.grid.keep_scroll(&unfocused);
        } else {
            f.grid(area, &ids, &page.grid, &tiles);
        }
    }
}
