//! The hosts of this device, from the second on (F-CLT-11): those it is
//! signed in at, those the network announces beside them, and the way to add
//! one. A remembered one opens the question to remove it.

use std::cell::Cell;
use std::net::SocketAddrV4;

use podstage_sdlui::theme::{CAPTION, ROW, S12, TOP};
use podstage_sdlui::widgets::{Button, Text, color};
use podstage_sdlui::{Action, Bind, Frame, Hints, Id, Link, Rect, line_height, tr};

use super::host::{CARD_H, HOSTS_SHOWN, at, card_text, found_id};
use super::pc::Key;
use super::{App, Overlay, Page, bottom, column, dialog, heading_at, left, scroll, step};
use crate::discover::Found;

const ADD_ID: Id = 0;
const BACK_ID: Id = 1;
/// Set in a remembered host's id over its key, which keeps the cards apart
/// from the ids above and from [`found_id`]'s.
const KNOWN_ID: u64 = 1 << 49;

/// A button of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Known(Key),
    /// The card of a host announced there that is not remembered.
    Found(SocketAddrV4),
    Add,
    Back,
}

impl Row {
    fn id(self) -> Id {
        match self {
            Row::Known(key) => (KNOWN_ID | key) as Id,
            Row::Found(at) => found_id(at),
            Row::Add => ADD_ID,
            Row::Back => BACK_ID,
        }
    }
}

#[derive(Default)]
pub struct Pcs {
    pub found: Vec<Found>,
    pub focus: usize,
    /// The first row drawn last, as on the sign-in page.
    top: Cell<usize>,
    /// The pointer was last on a row the page no longer lists: the confirm
    /// of that click does nothing.
    missed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptPick {
    SignIn,
    /// The question about its other certificate.
    Check,
    Remove,
    Cancel,
}

/// The question about a remembered host.
pub struct Prompt {
    pub(super) host: Key,
    pub focus: usize,
    pub picks: Vec<PromptPick>,
}

impl Prompt {
    pub(super) fn point(&mut self, id: Id) {
        self.focus = id.min(self.picks.len() - 1);
    }
}

impl App {
    pub(super) fn open_pcs(&mut self) {
        self.go(Page::Pcs(Pcs::default()));
        self.search();
    }

    /// The buttons of the page, top to bottom.
    pub fn pc_rows(&self, page: &Pcs) -> Vec<Row> {
        let known = self.pcs.iter().map(|pc| Row::Known(pc.key));
        let new = page.found.iter().map(at).filter(|at| {
            let base = format!("http://{at}");
            self.pcs.iter().all(|pc| pc.base != base)
        });
        let new = new.take(HOSTS_SHOWN).map(Row::Found);
        known.chain(new).chain([Row::Add, Row::Back]).collect()
    }

    /// The rows of the open page.
    fn rows_of_pcs(&self) -> Vec<Row> {
        match &self.page {
            Page::Pcs(page) => self.pc_rows(page),
            _ => Vec::new(),
        }
    }

    /// What the search found.
    pub(super) fn set_found(&mut self, found: Vec<Found>) {
        self.keep_row(|app| {
            if let Page::Pcs(page) = &mut app.page {
                page.found = found;
            }
        });
    }

    /// Runs `change`; the focus of the page stays on its row.
    pub(super) fn keep_row(&mut self, change: impl FnOnce(&mut App)) {
        let before = self.rows_of_pcs();
        change(self);
        let rows = self.rows_of_pcs();
        if let Page::Pcs(page) = &mut self.page {
            let on = before.get(page.focus);
            let at = on.and_then(|row| rows.iter().position(|r| r == row));
            page.focus = at.unwrap_or(page.focus).min(rows.len() - 1);
        }
    }

    pub(super) fn point_pcs(&mut self, id: Id) {
        let at = self.rows_of_pcs().iter().position(|r| r.id() == id);
        if let Page::Pcs(page) = &mut self.page {
            page.missed = at.is_none();
            page.focus = at.unwrap_or(page.focus);
        }
    }

    pub(super) fn on_pcs(&mut self, a: &Action) {
        let rows = self.rows_of_pcs();
        let Page::Pcs(page) = &mut self.page else {
            return;
        };
        if std::mem::take(&mut page.missed) && *a == Action::Confirm {
            return;
        }
        page.focus = page.focus.min(rows.len() - 1);
        step(&mut page.focus, rows.len(), a);
        match (a, rows[page.focus]) {
            (Action::Back, _) | (Action::Confirm, Row::Back) => self.show_tiles(),
            (Action::Confirm, Row::Known(key)) => self.ask_about(key),
            (Action::Confirm, Row::Found(at)) => self.open_host(&at.to_string(), ""),
            (Action::Confirm, Row::Add) => self.open_host("", ""),
            _ => {}
        }
    }

    /// Opens the question about host `key`. It starts on Cancel, one about
    /// a host that no longer knows this device on Sign in. What a host needs
    /// that does not answer as the one of its certificate comes first.
    fn ask_about(&mut self, key: Key) {
        let Some(pc) = self.pc(key) else { return };
        let mut picks = vec![PromptPick::Remove, PromptPick::Cancel];
        let mut focus = 1;
        if pc.client.is_none() {
            picks.insert(0, PromptPick::SignIn);
            focus = 0;
        } else if pc.changed.is_some() || pc.plain {
            let first = match pc.changed {
                Some(_) => PromptPick::Check,
                None => PromptPick::SignIn,
            };
            picks.insert(0, first);
            focus = 2;
        }
        self.open(Overlay::Pc(Prompt {
            host: key,
            focus,
            picks,
        }));
    }

    pub(super) fn on_pc_prompt(&mut self, a: &Action) {
        let Some(Overlay::Pc(prompt)) = &mut self.overlay else {
            return;
        };
        step(&mut prompt.focus, prompt.picks.len(), a);
        let (key, pick) = (prompt.host, prompt.picks[prompt.focus]);
        match (a, pick) {
            (Action::Back, _) | (Action::Confirm, PromptPick::Cancel) => self.close_overlay(),
            (Action::Confirm, PromptPick::Remove) => self.sign_out(key),
            (Action::Confirm, PromptPick::Check) => self.ask_trust(key, None),
            (Action::Confirm, PromptPick::SignIn) => {
                if let Some(address) = self.pc(key).map(|pc| pc.address().to_owned()) {
                    self.open_host(&address, "");
                }
            }
            _ => {}
        }
    }

    pub(super) fn view_pc_prompt(&self, prompt: &Prompt, f: &mut Frame) {
        let lang = self.lang();
        let Some(pc) = self.pc(prompt.host) else {
            return;
        };
        let name = self.pc_name(pc);
        let mut lines = Vec::new();
        if pc.client.is_none() {
            let line = tr(lang, "This PC no longer knows this device.", &[]);
            lines.push((line, color::WARNING));
        }
        if let Some(line) = pc.why_silent(lang) {
            lines.push((line, color::WARNING));
        }
        let line = tr(
            lang,
            "This device forgets its sign-in there. Sandboxes and saves on that PC stay.",
            &[],
        );
        lines.push((line, color::TEXT));
        let labels: Vec<String> = prompt
            .picks
            .iter()
            .map(|p| match p {
                PromptPick::SignIn => tr(lang, "Sign in", &[]),
                PromptPick::Check => tr(lang, "Check this PC", &[]),
                PromptPick::Remove => tr(lang, "Remove", &[]),
                PromptPick::Cancel => tr(lang, "Cancel", &[]),
            })
            .collect();
        let title = tr(lang, "Remove {name}?", &[("name", &name)]);
        dialog(f, &title, &lines, &labels, prompt.focus, false);
    }

    pub(super) fn pcs_hints(&self, page: &Pcs, h: Hints) -> Hints {
        let lang = self.lang();
        let confirm = match self.pc_rows(page).get(page.focus) {
            Some(Row::Back) => tr(lang, "Back", &[]),
            _ => tr(lang, "Select", &[]),
        };
        h.on(Bind::Confirm, confirm)
            .on(Bind::Back, tr(lang, "Back", &[]))
    }

    pub(super) fn view_pcs(&self, page: &Pcs, f: &mut Frame) {
        let floor = bottom(f);
        f.centred(TOP, floor, |f, top| self.pcs_column(page, f, top, floor));
    }

    /// The title and the rows, scrolled so the focused one stays on the
    /// page. Returns where all rows end, shown or not, as the sign-in page.
    fn pcs_column(&self, page: &Pcs, f: &mut Frame, top: f32, floor: f32) -> f32 {
        let lang = self.lang();
        let (x, width) = (left(f), column(f));
        let mut y = heading_at(f, top, &tr(lang, "PCs", &[]));
        let rows = self.pc_rows(page);
        // The first host the network adds gets a line that says so.
        let new = rows.iter().position(|r| matches!(r, Row::Found(_)));
        let caption_h = line_height(CAPTION) + S12;
        let height = |i: usize| match rows[i] {
            Row::Found(_) if Some(i) == new => caption_h + CARD_H,
            Row::Known(_) | Row::Found(_) => CARD_H,
            Row::Add | Row::Back => ROW,
        };
        let end = y + (0..rows.len()).map(|i| height(i) + S12).sum::<f32>() - S12;
        let first = scroll(page.top.get(), page.focus, rows.len(), floor - y, height);
        page.top.set(first);
        for (i, row) in rows.iter().enumerate().skip(first) {
            if y + height(i) > floor {
                break;
            }
            let bottom = y + height(i);
            if Some(i) == new {
                let line = Text::caption(tr(lang, "Also on the network", &[]));
                f.text(Rect::new(x, y, width, line_height(CAPTION)), &line);
                y += caption_h;
            }
            let rect = Rect::new(x, y, width, bottom - y);
            let focused = i == page.focus;
            match *row {
                Row::Known(key) => {
                    f.card(rect, Some(row.id()), focused);
                    if let Some(pc) = self.pc(key) {
                        let name = if pc.name.is_empty() {
                            pc.address()
                        } else {
                            &pc.name
                        };
                        let link = self.pc_link(pc);
                        let line = match link {
                            Link::Down if pc.silent && pc.why_silent(lang).is_none() => {
                                let away = tr(lang, "Not reachable", &[]);
                                format!("{}, {away}", pc.address())
                            }
                            _ => pc.address().to_owned(),
                        };
                        card_text(f, rect, link.color(), name, &line);
                    }
                }
                Row::Found(at) => {
                    f.card(rect, Some(row.id()), focused);
                    let found = page.found.iter().find(|h| super::host::at(h) == at);
                    let name = found.map_or("", |h| h.name.as_str());
                    card_text(f, rect, color::SECONDARY, name, &at.to_string());
                }
                Row::Add | Row::Back => {
                    let label = if *row == Row::Add {
                        tr(lang, "Add a PC", &[])
                    } else {
                        tr(lang, "Back", &[])
                    };
                    f.button(rect, row.id(), &Button::new(label).focused(focused));
                }
            }
            y = bottom + S12;
        }
        end
    }
}
