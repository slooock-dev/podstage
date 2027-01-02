//! A host as the screens know it: its client, what it answered and when it
//! is asked next. The list of them is [`App`]'s; its first is the host used
//! last, and with a single one every page is that host's.

use std::collections::BTreeMap;
use std::time::Duration;

use podstage_client::{Client, ClientError, Fingerprint, Transport};
use podstage_core::i18n::code_sentence;
use podstage_proto::api::{API_LEVEL, Hello, PlaySandbox, State};
use podstage_proto::{Code, Sid};
use podstage_sdlui::widgets::{Image, color};
use podstage_sdlui::{Link, tr};

use super::games::Shelf;
use super::session::{Local, starting};
use super::trust::{changed_line, plain_line};
use super::update::OWN_VERSION;
use super::{App, Msg, Overlay, Page, Unreachable, UpdatePhase};
use crate::contact;
use crate::flow::{self, Status};
use crate::state::Known;

/// Names a host's sign-in in this run. Never given twice: an answer to an
/// earlier sign-in, or of a removed host, finds no host and is dropped.
pub type Key = u64;

pub struct Pc {
    pub key: Key,
    /// Its base URL, as `client.json` has it.
    pub base: String,
    pub hello: Option<Hello>,
    /// What the last `state` answered.
    pub state: Option<State>,
    /// What this client knows of each sandbox beside `state`.
    pub local: BTreeMap<Sid, Local>,
    /// The last preview of each running sandbox, for its tile.
    pub previews: BTreeMap<Sid, Image>,
    /// None without a sign-in, or once the host refused the token.
    pub(super) client: Option<Client>,
    /// As last seen; empty before the first answer.
    pub(super) name: String,
    /// The last call got no answer.
    pub(super) silent: bool,
    /// The last try to wake it was in vain.
    pub(super) unwoken: bool,
    /// The last call met another certificate than the known one.
    pub(super) changed: Option<Fingerprint>,
    /// The certificate the person was asked about: the question opens by
    /// itself once.
    pub(super) asked: Option<Fingerprint>,
    /// The last call met a host without the API over TLS, whose certificate
    /// is known: only a new sign-in goes there without TLS.
    pub(super) plain: bool,
    /// TLS did not come up at the first contact: http for this run.
    tried: bool,
    /// What the last state said instead of a state.
    pub(super) note: String,
    pub(super) polling: bool,
    pub(super) polled_ms: Option<u64>,
    pub(super) preview_polled_ms: Option<u64>,
    /// Its games, for the list.
    pub(super) shelf: Shelf,
}

fn client_of(known: &Known, pause: Duration) -> Option<Client> {
    let client = Client::new(Transport::tcp(&known.host, &known.token).ok()?);
    let client = match known.cert {
        Some(cert) => client.with_pin(cert),
        None => client,
    };
    Some(client.with_poll_interval(pause))
}

impl Pc {
    pub(super) fn new(key: Key, known: Known, pause: Duration) -> Pc {
        Pc {
            key,
            client: client_of(&known, pause),
            base: known.host,
            name: known.name,
            hello: None,
            state: None,
            local: BTreeMap::new(),
            previews: BTreeMap::new(),
            silent: false,
            unwoken: false,
            changed: None,
            asked: None,
            plain: false,
            tried: false,
            note: String::new(),
            polling: false,
            polled_ms: None,
            preview_polled_ms: None,
            shelf: Shelf::default(),
        }
    }

    pub(super) fn address(&self) -> &str {
        self.base.trim_start_matches("http://")
    }

    /// The address as a page shows it beside the name: with its scheme for a
    /// host reached over http.
    pub(super) fn shown_base(&self) -> &str {
        match self.client.as_ref().and_then(Client::pinned) {
            Some(_) => self.address(),
            None => &self.base,
        }
    }

    /// The host answered. True when the last call before got no answer.
    pub(super) fn answered(&mut self) -> bool {
        (self.changed, self.asked, self.plain) = (None, None, false);
        self.unwoken = false;
        std::mem::take(&mut self.silent)
    }

    /// Why a silent host whose certificate is known is silent, where it is
    /// more than that.
    pub(super) fn why_silent(&self, lang: &str) -> Option<String> {
        if self.changed.is_some() {
            Some(changed_line(lang))
        } else {
            self.plain.then(|| plain_line(lang))
        }
    }

    /// The host speaks this client's API, as far as it said.
    pub(super) fn fits(&self) -> bool {
        self.hello.as_ref().is_none_or(|h| h.api == API_LEVEL)
    }

    /// The sandboxes this device may open, as the host listed them.
    pub fn shown(&self) -> Vec<PlaySandbox> {
        self.state
            .iter()
            .flat_map(|s| &s.sandboxes)
            .filter(|s| s.allowed)
            .cloned()
            .collect()
    }

    /// Whether this device manages the host: it makes sandboxes and changes
    /// them. Not before the first state says so.
    pub fn manages(&self) -> bool {
        self.state.as_ref().is_some_and(|s| s.right.manages())
    }

    /// The line in place of the tiles of a device that only plays and may
    /// open no sandbox: it cannot help itself.
    pub fn no_sandbox(&self, lang: &str) -> Option<String> {
        let state = self.state.as_ref()?;
        let none = !state.right.manages() && !state.sandboxes.iter().any(|s| s.allowed);
        none.then(|| {
            tr(
                lang,
                "No sandbox for this device yet. Create or open one for it on the host, or let it manage there.",
                &[],
            )
        })
    }

    pub(super) fn runs(&self, sandbox: &Sid) -> bool {
        self.state.as_ref().is_some_and(|s| flow::runs(s, sandbox))
    }

    pub(super) fn set_status(&mut self, sandbox: &Sid, status: Status) {
        self.local.entry(sandbox.clone()).or_default().status = Some(status);
    }

    /// What this client's last stream or try left on a sandbox does not
    /// outlive its session: no "Continue playing" or old line on one
    /// another surface starts. The lines about the running stream end with
    /// it. `busy`: the sandbox a flow of this client runs for.
    pub(super) fn drop_ended_flows(&mut self, state: &State, busy: Option<&Sid>) {
        for (sid, local) in &mut self.local {
            if busy == Some(sid) {
                // The flow's own start and stream change the session: its
                // line is left alone. A session neither running nor starting
                // in the last state the flow saw ended under it, so the first
                // state after the flow that shows it running is another
                // start. Silent if dropped: the line of the end stays on a
                // session started elsewhere.
                local.gone = !flow::runs(state, sid) && !starting(state, sid);
                continue;
            }
            if !flow::runs(state, sid) {
                let returned = std::mem::take(&mut local.returned);
                if returned || local.status.as_ref().is_some_and(Status::unfit) {
                    local.status = None;
                }
                // The line of an end or a failure stays until the session
                // runs again.
                local.gone = local.status.is_some();
            } else if std::mem::take(&mut local.gone) {
                local.status = None;
                local.failed = false;
            }
        }
    }
}

/// A refused change in words. A device lowered since the last state meets
/// its own sentence; the next state takes the button away.
pub(super) fn refused(lang: &str, e: &ClientError) -> String {
    match e {
        ClientError::Api(e) if e.code == Code::ManageOnly => {
            code_sentence(lang, e.code).unwrap_or_else(|| e.detail.clone())
        }
        ClientError::OtherCert(_) => changed_line(lang),
        ClientError::NoTls(_) => plain_line(lang),
        _ => e.to_string(),
    }
}

impl App {
    /// The hosts this device is signed in at, the one used last first.
    pub fn pcs(&self) -> &[Pc] {
        &self.pcs
    }

    pub(super) fn pc(&self, key: Key) -> Option<&Pc> {
        self.pcs.iter().find(|pc| pc.key == key)
    }

    pub(super) fn pc_mut(&mut self, key: Key) -> Option<&mut Pc> {
        self.pcs.iter_mut().find(|pc| pc.key == key)
    }

    /// This device knows more than one host: the start page groups its
    /// tiles and leads to all games, the menu has "PCs".
    pub(super) fn several(&self) -> bool {
        self.pcs.len() > 1
    }

    fn host_key(&self) -> Key {
        let shown = match &self.page {
            Page::Session(s) => Some(s.host),
            Page::Stream(s) => Some(s.host),
            Page::OneGame(g) => Some(g.host),
            Page::Tiles(t) => t.host(),
            _ => None,
        };
        shown
            .filter(|key| self.pc(*key).is_some())
            .unwrap_or(self.pcs[0].key)
    }

    /// The host the page is about: the session's, the selected tile's, else
    /// the one used last.
    pub fn host(&self) -> &Pc {
        let key = self.host_key();
        self.pc(key).unwrap_or(&self.pcs[0])
    }

    pub fn host_mut(&mut self) -> &mut Pc {
        let key = self.host_key();
        let at = self.pcs.iter().position(|pc| pc.key == key);
        &mut self.pcs[at.unwrap_or(0)]
    }

    /// The PC's name as the pages show it: with its address while it is
    /// unknown or another PC has the same.
    pub fn pc_name(&self, pc: &Pc) -> String {
        if pc.name.is_empty() {
            pc.address().to_owned()
        } else if self
            .pcs
            .iter()
            .any(|o| o.key != pc.key && o.name == pc.name)
        {
            format!("{} ({})", pc.name, pc.address())
        } else {
            pc.name.clone()
        }
    }

    /// The tiles of `pc` show. With several hosts not while it does not
    /// answer: its line stands there instead.
    pub(super) fn lists(&self, pc: &Pc) -> bool {
        !self.several() || (pc.client.is_some() && pc.fits() && !pc.silent)
    }

    /// The line under a PC's name on the start page of several.
    pub fn pc_line(&self, pc: &Pc) -> Option<(String, color::Color)> {
        let lang = self.lang();
        if pc.client.is_none() {
            let text = tr(
                lang,
                "This PC no longer knows this device. Sign in again under Menu, PCs.",
                &[],
            );
            return Some((text, color::WARNING));
        }
        if let Some(hello) = pc.hello.as_ref().filter(|_| !pc.fits()) {
            let text = tr(
                lang,
                "This PC runs podstage {version}, which this client ({own}) cannot use.",
                &[("version", &hello.version), ("own", OWN_VERSION)],
            );
            return Some((text, color::WARNING));
        }
        if pc.changed.is_some() {
            return Some((changed_line(lang), color::WARNING));
        }
        if pc.plain {
            let text = tr(
                lang,
                "This PC no longer answers over the encrypted connection. If an older podstage was put there, sign in again under Menu, PCs. Otherwise another device may be answering.",
                &[],
            );
            return Some((text, color::WARNING));
        }
        if pc.silent {
            return Some(self.silent_line(pc));
        }
        if !pc.note.is_empty() {
            return Some((pc.note.clone(), color::DANGER));
        }
        if pc.state.is_none() {
            return Some((tr(lang, "Connecting ...", &[]), color::SECONDARY));
        }
        pc.no_sandbox(lang).map(|line| (line, color::SECONDARY))
    }

    /// How a PC's dot shows it.
    pub(super) fn pc_link(&self, pc: &Pc) -> Link {
        if pc.client.is_none() || pc.silent || !pc.fits() {
            Link::Down
        } else if pc.state.is_none() {
            Link::Retrying
        } else {
            Link::Up
        }
    }

    /// A key no host and no page had.
    pub(super) fn next_key(&mut self) -> Key {
        self.keys += 1;
        self.keys
    }

    /// Drops what host `key` answered, its client, and what is still on its
    /// way; its flow ends. Its sign-in stays in the file, and what is known
    /// of the way to it stays known.
    pub(super) fn forget(&mut self, key: Key) {
        if self.flow.as_ref().is_some_and(|f| f.host == key) {
            self.cancel_flow();
        }
        let (new, pause) = (self.next_key(), self.env.pause);
        if let Some(pc) = self.pc_mut(key) {
            let known = Known {
                host: std::mem::take(&mut pc.base),
                name: std::mem::take(&mut pc.name),
                ..Known::default()
            };
            let (plain, tried) = (pc.plain, pc.tried);
            *pc = Pc::new(new, known, pause);
            (pc.plain, pc.tried) = (plain, tried);
        }
        let about = match &self.overlay {
            Some(Overlay::Menu(menu)) => menu.host == key,
            Some(Overlay::Pc(prompt)) => prompt.host == key,
            Some(Overlay::Trust(question)) => question.host == key,
            Some(Overlay::Wake(wait)) => wait.host == key,
            Some(Overlay::Update(prompt)) => prompt.host == key && prompt.phase == UpdatePhase::Ask,
            _ => false,
        };
        if about {
            self.close_overlay();
        }
    }

    /// [`App::forget`], and host `key` anew from its sign-in in the file;
    /// its new key.
    pub(super) fn renew(&mut self, key: Key) -> Key {
        self.forget(key);
        let (new, pause) = (self.keys, self.env.pause);
        let known = self.pc(new).and_then(|pc| self.state.known(&pc.base));
        if let (Some(known), Some(pc)) = (known, self.pc_mut(new)) {
            pc.client = client_of(&known, pause);
        }
        new
    }

    /// Host `key` is the one used last from now on.
    pub(super) fn used(&mut self, key: Key) {
        let at = self.pcs.iter().position(|pc| pc.key == key);
        let Some(at) = at.filter(|at| *at > 0) else {
            return;
        };
        let Some(known) = self.state.known(&self.pcs[at].base) else {
            return;
        };
        self.state.use_first(known, Some(&self.pcs[0].name));
        self.save();
        let pc = self.pcs.remove(at);
        self.pcs.insert(0, pc);
    }

    /// The hello of host `key`: its name, version and language, and its
    /// certificate if this was the first contact.
    pub(super) fn greeted(&mut self, key: Key, hello: Hello) {
        let Some(pc) = self.pc_mut(key) else { return };
        pc.answered();
        let cert = pc.client.as_ref().and_then(Client::pinned);
        pc.tried |= hello.api_tls && cert.is_none();
        pc.name.clone_from(&hello.host);
        pc.hello = Some(hello);
        let (base, name) = (pc.base.clone(), pc.name.clone());
        let mut news = false;
        if let Some(cert) = cert
            && self.state.known(&base).is_some_and(|k| k.cert.is_none())
        {
            self.state.pin(&base, cert);
            news = true;
        }
        if self.state.rename(&base, &name) || news {
            self.save();
        }
    }

    /// Words a failed call outside the flow. True when handled.
    pub(super) fn failed(&mut self, key: Key, error: &ClientError) -> bool {
        match error {
            ClientError::Api(e) if e.code == Code::Unauthorized => {
                self.rejected(key);
                true
            }
            ClientError::Down(_) | ClientError::OtherCert(_) | ClientError::NoTls(_) => {
                self.unanswered(key, error);
                true
            }
            ClientError::Api(_) | ClientError::Protocol(_) => false,
        }
    }

    /// Host `key` does not answer, or not as the host of its certificate.
    /// The page of a single host, or the one about this host, waits under
    /// the overlay or asks about the other certificate; the start page of
    /// several goes on with the others.
    fn unanswered(&mut self, key: Key, error: &ClientError) {
        let several = self.several();
        let mut ask = false;
        if let Some(pc) = self.pc_mut(key) {
            pc.silent = true;
            pc.plain = matches!(error, ClientError::NoTls(_));
            pc.changed = match error {
                ClientError::OtherCert(cert) => Some(*cert),
                _ => None,
            };
            ask = pc.changed.is_some() && pc.changed != pc.asked;
        }
        if self.still_waits(key) {
            return;
        }
        if several && !self.is_on(key) {
            return self.list_all();
        }
        // An open question waits for its answer, an update for its end.
        if let Some(Overlay::Trust(_) | Overlay::HostUpdate(_)) = self.overlay {
            return;
        }
        if ask {
            return self.ask_trust(key, None);
        }
        let (now, wakes) = (
            self.now_ms,
            self.pc(key).is_some_and(|pc| self.can_wake(pc)),
        );
        if let Some(Overlay::Unreachable(u)) = &mut self.overlay {
            u.failed(now, wakes);
        } else {
            self.open(Overlay::Unreachable(Unreachable::new(now, wakes)));
        }
    }

    /// The page is one of host `key` alone: its session's, its stream
    /// settings.
    pub(super) fn is_on(&self, key: Key) -> bool {
        matches!(self.page, Page::Session(_) | Page::Stream(_)) && self.host_key() == key
    }

    /// Host `key` refused the token; answers still on the way belong to the
    /// dropped client. With a single host the sign-in opens once, else its
    /// group says it.
    fn rejected(&mut self, key: Key) {
        let on = self.is_on(key);
        self.forget(key);
        if self.several() {
            return if on {
                self.show_tiles();
            } else {
                self.list_all();
            };
        }
        self.sign_in_again();
    }

    /// The sign-in of the only host, which no longer knows this device.
    fn sign_in_again(&mut self) {
        let address = self.pcs[0].address().to_owned();
        self.leave_host(true);
        self.open_host(&address, "");
        if let Page::Host(page) = &mut self.page {
            page.note = tr(
                &self.env.lang,
                "The host no longer knows this device. Sign in again.",
                &[],
            );
        }
    }

    /// The pages of the only host end: answers to them are dropped.
    /// `replaces`: a sign-in at another address takes its place.
    fn leave_host(&mut self, replaces: bool) {
        self.epoch = self.next_key();
        self.replaces = replaces;
    }

    /// Signs this device out of host `key` here; the host keeps it until
    /// revoked there. With others left it goes from the list, the only one
    /// leaves the sign-in page.
    pub(super) fn sign_out(&mut self, key: Key) {
        let Some(base) = self.pc(key).map(|pc| pc.base.clone()) else {
            return;
        };
        self.state.remove(&base);
        self.save();
        self.forget(key);
        if !self.several() {
            self.leave_host(true);
            return self.open_host("", "");
        }
        self.pcs.retain(|pc| pc.base != base);
        if !self.several() && self.pcs[0].client.is_none() {
            self.sign_in_again();
        } else if self.several() && matches!(self.page, Page::Pcs(_)) {
            self.close_overlay();
        } else {
            self.show_tiles();
        }
    }

    /// Leaves the only host for the sign-in page of another, which joins
    /// it, or `replaces` it.
    pub(super) fn other_host(&mut self, replaces: bool) {
        self.renew(self.pcs[0].key);
        self.leave_host(replaces);
        self.open_host("", "");
    }

    /// A new sign-in: its host is the one used last. Of an earlier one at
    /// this PC, and of the single host it replaces, nothing stays. Two known
    /// certificates that differ are two PCs: neither replaces the other.
    pub(super) fn signed_in(&mut self, known: Known, hello: Hello) {
        let base = known.host.clone();
        let two_pcs = match (self.state.cert, known.cert) {
            (Some(last), Some(new)) => last != new,
            _ => false,
        };
        let replaced = self.replaces && !two_pcs;
        let before = (!replaced).then(|| self.pcs[0].name.clone());
        self.state.use_first(known.clone(), before.as_deref());
        self.save();
        self.cancel_flow();
        self.leave_host(false);
        let mut kept = std::mem::take(&mut self.pcs);
        kept.retain(|pc| pc.base != base && self.state.signed_in_at(&pc.base));
        let key = self.next_key();
        self.pcs = vec![Pc::new(key, known, self.env.pause)];
        self.pcs.append(&mut kept);
        self.greeted(key, hello);
        self.confirm_update();
        if !self.resume_assistant() {
            self.show_tiles();
        }
    }

    /// The hello of host `key`: its name and language, and the first
    /// contact with one whose certificate is not known.
    pub(super) fn ask_hello(&self, key: Key) {
        let Some(pc) = self.pc(key) else { return };
        let Some(client) = pc.client.clone() else {
            return;
        };
        let tried = pc.tried;
        self.ask(key, move || {
            Msg::Hello(if tried {
                client.open_hello()
            } else {
                contact::greet(&client, None)
            })
        });
    }
}
