//! The sign-in page (F-CLT-03's host step): hosts found on the LAN, a typed
//! address, an invite code and the device name, or an access request; and
//! the page naming what a start through Steam misses.

use std::cell::Cell;
use std::net::SocketAddrV4;

use podstage_client::normalize_host;
use podstage_sdlui::chrome::wrapped_height;
use podstage_sdlui::theme::{CAPTION, DISPLAY, ROW, S12, S16, S24, TOP};
use podstage_sdlui::widgets::{Align, Button, Part, Text, TextField, color};
use podstage_sdlui::{Action, Bind, CODE_ROWS, Frame, Hints, Rect, line_height, tr};

use super::entry::{Field, Typed};
use super::{
    App, Msg, Page, actions, bottom, column, heading_at, left, page, paragraph, scroll, step,
};
use crate::args::Missing;
use crate::contact::{self, Way};
use crate::discover::{self, Found};

mod row;
mod sign_in;

pub use row::Row;
pub(super) use row::{at, found_id};
pub(super) use sign_in::{Contact, contact, sign_in_sentence};
pub use sign_in::{SignInError, SignedIn};

const ADDRESS_ROWS: [&str; 3] = ["1234567890.:-", "abcdefghijklm", "nopqrstuvwxyz"];
const NAME_ROWS: [&str; 3] = ["abcdefghijklm", "nopqrstuvwxyz", "0123456789-_"];
const CODE_LEN: usize = 6;
const ADDRESS_MAX: usize = 64;
const DEVICE_MAX: usize = 40;
/// Found hosts offered as cards.
pub(super) const HOSTS_SHOWN: usize = 3;
/// Height of a found host's card: its name over its address.
pub(super) const CARD_H: f32 = 80.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Editing {
    Address,
    Code,
    Device,
}

#[derive(Default)]
pub struct Host {
    pub address: String,
    pub code: String,
    pub device: String,
    pub hosts: Vec<Found>,
    /// The entered address's hello announces access requests.
    pub takes_requests: bool,
    pub busy: bool,
    pub note: String,
    pub focus: usize,
    /// The first row drawn last. It moves only when the focus leaves the
    /// rows shown, so the pointer never scrolls the row it rests on away.
    top: Cell<usize>,
    /// The pointer was last on a row the page no longer lists: the confirm
    /// of that click does nothing.
    missed: bool,
    pub entry: Option<(Editing, Field)>,
    /// A sign-in exists to go back to.
    pub can_leave: bool,
}

/// What a host's card shows: its dot and name over `line`.
pub(super) fn card_text(f: &mut Frame, card: Rect, dot: color::Color, name: &str, line: &str) {
    let row = Rect::new(card.x + S24, card.y + S12, card.w - 2.0 * S24, 30.0);
    let parts = vec![
        Part::Dot(dot.into(), 10.0),
        Part::Gap(S12),
        Part::Flex(Text::new(name).semibold()),
    ];
    f.inline(row, Align::Left, parts);
    let caption = Rect::new(row.x + 22.0, row.y + 34.0, row.w - 22.0, 24.0);
    f.text(caption, &Text::caption(line));
}

impl App {
    /// The sign-in page, prefilled with `address` and `code`.
    pub(crate) fn open_host(&mut self, address: &str, code: &str) {
        // With several hosts this is the page of one more.
        let saved = if self.several() {
            ""
        } else {
            self.pcs[0].address()
        };
        let mut page = Host {
            address: if address.is_empty() { saved } else { address }.to_owned(),
            code: code.to_ascii_uppercase(),
            device: if self.state.device.is_empty() {
                self.env.device_name.clone()
            } else {
                self.state.device.clone()
            },
            can_leave: self.pcs.iter().any(|pc| pc.client.is_some()),
            ..Host::default()
        };
        page.focus = page
            .rows()
            .iter()
            .position(|r| {
                *r == if page.code.is_empty() {
                    Row::Code
                } else {
                    Row::SignIn
                }
            })
            .unwrap_or(0);
        let address = page.address.clone();
        self.go(Page::Host(page));
        self.search();
        self.probe(address);
    }

    /// Looks for hosts on the network once; the page gets what it found.
    pub(super) fn search(&self) {
        let runner = self.env.runner.clone();
        let mdns = self.env.mdns;
        self.call(move || {
            let mut found = discover::find(runner.as_ref(), mdns);
            found.truncate(discover::HOSTS_MAX);
            Msg::Hosts(found)
        });
    }

    /// Leaves the sign-in page for where it was opened from.
    fn leave_sign_in(&mut self) {
        if self.several() {
            self.open_pcs();
        } else {
            self.show_tiles();
        }
    }

    /// Asks the host at `address` whether it takes access requests. One that
    /// no longer answers over TLS is asked nothing before the person signs
    /// in: the page offers the request then.
    fn probe(&mut self, address: String) {
        if address.is_empty() {
            return;
        }
        let way = self.way_to(&address);
        if let (Way::Again(_), Page::Host(page)) = (way, &mut self.page) {
            page.takes_requests = true;
            return;
        }
        self.call(move || {
            let hello =
                normalize_host(&address).and_then(|base| contact::open(&base, way).open_hello());
            Msg::Probe(address, hello)
        });
    }

    pub(super) fn on_host(&mut self, a: &Action) {
        let lang = self.lang().to_owned();
        let Page::Host(page) = &mut self.page else {
            return;
        };
        if let Some((editing, field)) = &mut page.entry {
            let editing = *editing;
            match field.on(a) {
                Typed::Pending => {}
                Typed::Cancelled => {
                    page.entry = None;
                    self.generation += 1;
                }
                Typed::Done(value) => self.entered(editing, value),
            }
            return;
        }
        let missed = std::mem::take(&mut page.missed);
        if page.busy || (missed && *a == Action::Confirm) {
            return;
        }
        let rows = page.rows();
        step(&mut page.focus, rows.len(), a);
        match a {
            Action::Confirm => {
                if let Some(row) = rows.get(page.focus) {
                    self.press_row(*row);
                }
            }
            Action::Back => {
                if page.can_leave {
                    self.leave_sign_in();
                }
            }
            Action::Menu => {
                page.note = tr(&lang, "Sign in to a host first.", &[]);
            }
            _ => {}
        }
    }

    pub(super) fn press_row(&mut self, row: Row) {
        let lang = self.lang().to_owned();
        let Page::Host(page) = &mut self.page else {
            return;
        };
        let field =
            |title: String, rows: &[&str], max, value: &str| Field::new(title, rows, max, value);
        match row {
            Row::Found(at) => {
                if let Some(found) = page.found(at) {
                    page.address = format!("{}:{}", found.address, found.port);
                    page.takes_requests = false;
                    let address = page.address.clone();
                    self.probe(address);
                }
            }
            Row::Address => {
                let f = field(
                    tr(&lang, "Host address", &[]),
                    &ADDRESS_ROWS,
                    ADDRESS_MAX,
                    &page.address,
                );
                let f = f.address().placeholder(tr(&lang, "Type an address", &[]));
                page.entry = Some((Editing::Address, f));
                self.generation += 1;
            }
            Row::Code => {
                let f = field(tr(&lang, "Code", &[]), &CODE_ROWS, CODE_LEN, &page.code);
                let f = f.placeholder(tr(&lang, "Enter the code", &[]));
                page.entry = Some((Editing::Code, f));
                self.generation += 1;
            }
            Row::Device => {
                let f = field(
                    tr(&lang, "Device name", &[]),
                    &NAME_ROWS,
                    DEVICE_MAX,
                    &page.device,
                );
                let f = f.placeholder(tr(&lang, "Type a name", &[]));
                page.entry = Some((Editing::Device, f));
                self.generation += 1;
            }
            Row::SignIn => {
                let (address, code, device) =
                    (page.address.clone(), page.code.clone(), page.device.clone());
                page.busy = true;
                page.note.clear();
                let way = self.way_to(&address);
                self.call(move || Msg::SignedIn(sign_in::sign_in(&address, way, &code, &device)));
            }
            Row::Request => {
                let (address, device) = (page.address.clone(), page.device.clone());
                self.request_access(address, device);
            }
            Row::Leave => {
                if page.can_leave {
                    self.leave_sign_in();
                } else {
                    self.quit = true;
                }
            }
        }
    }

    fn entered(&mut self, editing: Editing, value: String) {
        let lang = self.lang().to_owned();
        let Page::Host(page) = &mut self.page else {
            return;
        };
        let problem = match editing {
            Editing::Code if value.len() != CODE_LEN => {
                Some(tr(&lang, "The code has 6 characters.", &[]))
            }
            Editing::Device if value.is_empty() => Some(tr(&lang, "Enter a device name.", &[])),
            _ => None,
        };
        if let Some(problem) = problem {
            if let Some((_, field)) = &mut page.entry {
                field.error = problem;
            }
            return;
        }
        page.entry = None;
        page.note.clear();
        match editing {
            Editing::Address => {
                page.address = value.clone();
                page.takes_requests = false;
                self.probe(value);
            }
            Editing::Code => page.code = value,
            Editing::Device => page.device = value,
        }
        self.generation += 1;
    }

    pub(super) fn on_missing(&mut self, a: &Action) {
        match a {
            Action::Confirm => self.open_host("", ""),
            Action::Back => self.quit = true,
            _ => {}
        }
    }

    pub(super) fn view_missing(&self, missing: &[Missing], f: &mut Frame) {
        let lang = self.lang();
        page(f, |f, top| {
            let mut y = heading_at(f, top, &tr(lang, "Not set up yet", &[]));
            for m in missing {
                let line = match m {
                    Missing::SignIn => tr(lang, "No host is signed in.", &[]),
                    Missing::Player => tr(
                        lang,
                        "{name} is missing. Put it beside the client or in PATH.",
                        &[("name", crate::play::BINARY)],
                    ),
                };
                y = paragraph(f, y, &line, color::SECONDARY);
            }
            let sign_in = Button::new(tr(lang, "Sign in", &[]))
                .primary()
                .focused(true);
            actions(f, y + S16, &[sign_in])
        });
    }

    pub(super) fn host_hints(&self, page: &Host, h: Hints) -> Hints {
        let lang = self.lang();
        if let Some((_, field)) = &page.entry {
            return field.hints(lang, h);
        }
        if page.busy {
            return h;
        }
        let h = h
            .on(Bind::Confirm, tr(lang, "Select", &[]))
            .hidden(Bind::Menu);
        if page.can_leave {
            h.on(Bind::Back, tr(lang, "Back", &[]))
        } else {
            h
        }
    }

    fn host_label(&self, page: &Host, row: Row) -> String {
        let lang = self.lang();
        match row {
            Row::Found(at) => page.found(at).map_or_else(String::new, |h| h.name.clone()),
            Row::Address => tr(lang, "Host address", &[]),
            Row::Code => tr(lang, "Code", &[]),
            Row::Device => tr(lang, "Device name", &[]),
            Row::SignIn => tr(lang, "Sign in", &[]),
            Row::Request => tr(lang, "Request access", &[]),
            Row::Leave if page.can_leave => tr(lang, "Cancel", &[]),
            Row::Leave => tr(lang, "Quit", &[]),
        }
    }

    /// The field a row shows; none for a host card or a button.
    fn host_field(&self, page: &Host, row: Row) -> Option<TextField> {
        let lang = self.lang();
        let (value, placeholder) = match row {
            Row::Address => (&page.address, tr(lang, "Type an address", &[])),
            Row::Code => (&page.code, tr(lang, "Enter the code", &[])),
            Row::Device => (&page.device, tr(lang, "Type a name", &[])),
            _ => return None,
        };
        let field = TextField::new(self.host_label(page, row), value.clone());
        Some(field.placeholder(placeholder))
    }

    pub(super) fn view_host(&self, page: &Host, f: &mut Frame) {
        let lang = self.lang();
        if let Some((_, field)) = &page.entry {
            field.view(lang, f);
            return;
        }
        let quit = Rect::new(left(f), bottom(f) - ROW, column(f), ROW);
        let floor = quit.y - S12;
        f.centred(TOP, floor, |f, top| self.host_column(page, f, top, floor));
        // Outside the column: Quit keeps its place whatever the column
        // shows, so no scroll or late answer brings it under the pointer.
        let rows = page.rows();
        let last = rows.len() - 1;
        let button = Button::new(self.host_label(page, rows[last])).focused(page.focus == last);
        f.button(quit, rows[last].id(), &button);
    }

    /// The title, a note, the found hosts, the fields and the buttons above
    /// `floor`; the rows scroll so the focused one stays on the page.
    /// Returns where all rows end, shown or not: centring by the rows drawn
    /// would move them with every scroll.
    fn host_column(&self, page: &Host, f: &mut Frame, top: f32, floor: f32) -> f32 {
        let lang = self.lang();
        let (x, width) = (left(f), column(f));
        let mut y = heading_at(f, top, &tr(lang, "Sign in", &[]));
        if page.busy {
            // The sign-in runs: a spinner beside the title.
            let h = line_height(DISPLAY);
            f.spinner(x + width - 16.0, top + h / 2.0, 16.0);
        }
        if page.hosts.is_empty() {
            let text = tr(lang, "No host found on the network. Type its address.", &[]);
            let h = wrapped_height(&text, CAPTION, width);
            f.text(Rect::new(x, y, width, h), &Text::caption(text).wrapped());
            y += h + S16;
        }
        if !page.note.is_empty() {
            y += f.notice(x, y, width, &page.note, color::DANGER) + S16;
        }
        let mut rows = page.rows();
        // Quit is drawn apart, see `view_host`.
        rows.pop();
        let fields: Vec<Option<TextField>> =
            rows.iter().map(|r| self.host_field(page, *r)).collect();
        let height = |i: usize| match (&rows[i], &fields[i]) {
            (Row::Found(_), _) => CARD_H,
            (_, Some(field)) => field.height(),
            _ => ROW,
        };
        let end = y + (0..rows.len()).map(|i| height(i) + S12).sum::<f32>() - S12;
        let first = scroll(page.top.get(), page.focus, rows.len(), floor - y, height);
        page.top.set(first);
        for i in first..rows.len() {
            let h = height(i);
            if y + h > floor {
                break;
            }
            let rect = Rect::new(x, y, width, h);
            let focused = i == page.focus;
            match (rows[i], &fields[i]) {
                (Row::Found(at), _) => self.host_card(page, at, rect, focused, f),
                (row, Some(field)) => {
                    f.text_field(rect, Some(row.id()), &field.clone().focused(focused));
                }
                (row, None) => {
                    let button = Button::new(self.host_label(page, row)).focused(focused);
                    let button = if row == Row::SignIn {
                        button.primary()
                    } else {
                        button
                    };
                    f.button(rect, row.id(), &button);
                }
            }
            y += h + S12;
        }
        end
    }

    /// A found host: a card with its connection dot, name and address.
    fn host_card(&self, page: &Host, at: SocketAddrV4, rect: Rect, focused: bool, f: &mut Frame) {
        let Some(host) = page.found(at) else {
            return;
        };
        f.card(rect, Some(Row::Found(at).id()), focused);
        card_text(f, rect, color::SUCCESS, &host.name, &at.to_string());
    }
}
