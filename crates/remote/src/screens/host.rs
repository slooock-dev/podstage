//! The sign-in page (F-CLT-03's host step): hosts found on the LAN, a typed
//! address, an invite code and the device name, or an access request; and
//! the page naming what a start through Steam misses.

use std::cell::Cell;
use std::sync::mpsc::Sender;

use podstage_client::{Client, ClientError, Transport, normalize_host};
use podstage_proto::Code;
use podstage_proto::api::{Hello, PairRequest};
use podstage_sdlui::chrome::wrapped_height;
use podstage_sdlui::theme::{CAPTION, DISPLAY, ROW, S12, S16, S24, TOP};
use podstage_sdlui::widgets::{Align, Button, Part, Text, TextField, color};
use podstage_sdlui::{Action, Bind, CODE_ROWS, Frame, Hints, Id, Rect, line_height, tr};

use super::entry::{Field, Typed};
use super::{
    App, Msg, Page, actions, bottom, column, heading_at, left, page, paragraph, scroll, step,
};
use crate::args::Missing;
use crate::discover::{self, Found};

mod row;

pub use row::Row;

const ADDRESS_ROWS: [&str; 3] = ["1234567890.:-", "abcdefghijklm", "nopqrstuvwxyz"];
const NAME_ROWS: [&str; 3] = ["abcdefghijklm", "nopqrstuvwxyz", "0123456789-_"];
const CODE_LEN: usize = 6;
const ADDRESS_MAX: usize = 64;
const DEVICE_MAX: usize = 40;
/// Found hosts offered as cards.
const HOSTS_SHOWN: usize = 3;
/// Height of a found host's card: its name over its address.
const CARD_H: f32 = 80.0;

/// What a sign-in saved.
pub struct SignedIn {
    pub base: String,
    pub token: String,
    pub device: String,
    pub hello: Hello,
}

pub enum SignInError {
    Address(String),
    NotPodstage(String),
    Host(ClientError),
}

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

impl Host {
    pub fn rows(&self) -> Vec<Row> {
        let mut rows: Vec<Row> = (0..self.hosts.len().min(HOSTS_SHOWN))
            .map(Row::Found)
            .collect();
        rows.extend([Row::Address, Row::Code, Row::Device, Row::SignIn]);
        if self.takes_requests {
            rows.push(Row::Request);
        }
        rows.push(Row::Leave);
        rows
    }

    pub(super) fn set_hosts(&mut self, hosts: Vec<Found>) {
        let selected = self.rows().get(self.focus).copied();
        self.hosts = hosts;
        self.refocus(selected);
    }

    fn refocus(&mut self, row: Option<Row>) {
        let rows = self.rows();
        self.focus = row
            .and_then(|r| rows.iter().position(|x| *x == r))
            // A row that is gone never leaves its focus to Cancel or Quit.
            .unwrap_or_else(|| self.focus.min(rows.len() - 2));
    }

    /// The answer about the hello of `address`.
    pub(super) fn probed(&mut self, address: &str, hello: Option<&Hello>) {
        if address != self.address {
            return;
        }
        let selected = self.rows().get(self.focus).copied();
        self.takes_requests = hello.is_some_and(|h| h.product == "podstage" && h.access_requests);
        self.refocus(selected);
    }

    pub(super) fn point(&mut self, id: Id) {
        match &mut self.entry {
            Some((_, field)) => field.point(id),
            None => {
                let at = self.rows().iter().position(|r| r.id() == id);
                self.missed = at.is_none();
                self.focus = at.unwrap_or(self.focus);
            }
        }
    }
}

/// The client of `address` for the routes without a token.
pub(super) fn open_client(address: &str) -> Result<(String, Client), SignInError> {
    let base = normalize_host(address).map_err(|_| SignInError::Address(address.to_owned()))?;
    Ok((base.clone(), Client::new(Transport::tcp_open(&base))))
}

/// The hello of `client`, refused unless a podstage host answered it.
pub(super) fn hello_of(client: &Client, base: &str) -> Result<Hello, SignInError> {
    let hello = client.open_hello().map_err(SignInError::Host)?;
    if hello.product != "podstage" {
        return Err(SignInError::NotPodstage(base.to_owned()));
    }
    Ok(hello)
}

fn sign_in(address: &str, code: &str, device: &str) -> Result<SignedIn, SignInError> {
    let (base, client) = open_client(address)?;
    let hello = hello_of(&client, &base)?;
    let token = client
        .auth_pair(&PairRequest {
            code: code.to_owned(),
            device: device.to_owned(),
        })
        .map_err(SignInError::Host)?
        .token;
    Ok(SignedIn {
        base,
        token,
        device: device.to_owned(),
        hello,
    })
}

/// The sentence for a sign-in or access request the host refused.
pub(super) fn sign_in_sentence(lang: &str, error: &SignInError) -> String {
    match error {
        SignInError::Address(address) => tr(
            lang,
            "Not a host address: {address}",
            &[("address", address)],
        ),
        SignInError::NotPodstage(address) => tr(
            lang,
            "{address} is not a podstage host.",
            &[("address", address)],
        ),
        SignInError::Host(ClientError::Down(_)) => tr(lang, "The host does not answer.", &[]),
        SignInError::Host(ClientError::Api(e)) => match e.code {
            Code::BadCode => tr(lang, "Wrong code.", &[]),
            Code::NoInvite => tr(
                lang,
                "Code expired or used. Create a new invite on the host.",
                &[],
            ),
            Code::BadDevice => tr(lang, "Device name: 1 to 40 characters.", &[]),
            Code::RequestsOff => tr(
                lang,
                "The host takes no access requests. Sign in with a code.",
                &[],
            ),
            Code::TooMany => tr(lang, "Wait a few minutes, then ask again.", &[]),
            Code::RequestPending => tr(
                lang,
                "Another device is waiting for an answer. Try again in a few minutes.",
                &[],
            ),
            _ => tr(lang, "The host refused: {detail}", &[("detail", &e.detail)]),
        },
        SignInError::Host(e) => e.to_string(),
    }
}

impl App {
    /// The sign-in page, prefilled with `address` and `code`.
    pub(crate) fn open_host(&mut self, address: &str, code: &str) {
        let saved = self.state.host.trim_start_matches("http://");
        let mut page = Host {
            address: if address.is_empty() { saved } else { address }.to_owned(),
            code: code.to_ascii_uppercase(),
            device: if self.state.device.is_empty() {
                self.env.device_name.clone()
            } else {
                self.state.device.clone()
            },
            can_leave: self.client.is_some(),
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
        let runner = self.env.runner.clone();
        let mdns = self.env.mdns;
        self.call(move || Msg::Hosts(discover::find(runner.as_ref(), mdns)));
        self.probe(address);
    }

    fn probe(&self, address: String) {
        if address.is_empty() {
            return;
        }
        self.call(move || {
            let hello = open_client(&address)
                .map_err(|_| ClientError::Down(String::new()))
                .and_then(|(_, client)| client.open_hello());
            Msg::Probe(address, hello)
        });
    }

    pub(super) fn sign_in_answered(&mut self, result: Result<SignedIn, SignInError>) {
        match result {
            Ok(done) => self.signed_in(&done.base, &done.token, &done.device, done.hello),
            Err(e) if matches!(self.page, Page::Access(_)) => self.access_refused(&e),
            Err(e) => {
                let note = sign_in_sentence(self.lang(), &e);
                if let Page::Host(page) = &mut self.page {
                    page.busy = false;
                    page.note = note;
                }
            }
        }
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
                    self.show_tiles();
                }
            }
            Action::Menu => {
                page.note = tr(&lang, "Sign in to a host first.", &[]);
            }
            _ => {}
        }
    }

    fn press_row(&mut self, row: Row) {
        let lang = self.lang().to_owned();
        let Page::Host(page) = &mut self.page else {
            return;
        };
        let field =
            |title: String, rows: &[&str], max, value: &str| Field::new(title, rows, max, value);
        match row {
            Row::Found(i) => {
                if let Some(found) = page.hosts.get(i) {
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
                self.call(move || Msg::SignedIn(sign_in(&address, &code, &device)));
            }
            Row::Request => {
                let (address, device) = (page.address.clone(), page.device.clone());
                self.request_access(address, device);
            }
            Row::Leave => {
                if page.can_leave {
                    self.show_tiles();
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
            Row::Found(n) => page
                .hosts
                .get(n)
                .map_or_else(String::new, |h| h.name.clone()),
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
                (Row::Found(n), _) => self.host_card(page, n, rect, focused, f),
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
    fn host_card(&self, page: &Host, n: usize, rect: Rect, focused: bool, f: &mut Frame) {
        let Some(host) = page.hosts.get(n) else {
            return;
        };
        f.card(rect, Some(Row::Found(n).id()), focused);
        let name = Rect::new(rect.x + S24, rect.y + S12, rect.w - 2.0 * S24, 30.0);
        let parts = vec![
            Part::Dot(color::SUCCESS.into(), 10.0),
            Part::Gap(S12),
            Part::Flex(Text::new(host.name.clone()).semibold()),
        ];
        f.inline(name, Align::Left, parts);
        let address = format!("{}:{}", host.address, host.port);
        let caption = Rect::new(
            rect.x + S24 + 22.0,
            rect.y + S12 + 34.0,
            rect.w - 2.0 * S24 - 22.0,
            24.0,
        );
        f.text(caption, &Text::caption(address));
    }

    pub(super) fn sign_in_sender(
        tx: &Sender<(u64, Msg)>,
        epoch: u64,
        result: Result<SignedIn, SignInError>,
    ) {
        let _ = tx.send((epoch, Msg::SignedIn(result)));
    }
}
