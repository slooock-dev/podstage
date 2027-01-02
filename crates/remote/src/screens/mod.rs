//! The client's screens: one state machine ([`App`]) behind the one
//! `sdlui` screen ([`Shell`]). Host calls run on threads and answer through a
//! channel [`App::tick`] reads; a change of page or overlay replaces the
//! `Shell` on the router, which ends a running hold, press or drag so none
//! acts on a page that did not show what it was for.

mod access;
mod ask;
mod assistant;
mod choice;
mod connect;
mod entry;
mod games;
mod host;
mod hostupdate;
mod inbox;
mod keys;
mod layout;
mod menu;
mod offers;
mod pc;
mod pcs;
mod session;
mod shell;
mod steam;
mod stream;
mod tiles;
mod trust;
mod unreachable;
mod update;
mod wake;

use std::net::SocketAddrV4;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use podstage_client::ClientError;
use podstage_core::run::Runner;
use podstage_proto::api::{
    GameLibrary, Hello, Sandbox, State, SteamApp, SteamGames, SteamWork, StreamMode,
};
use podstage_proto::{Mac, Sid};
use podstage_sdlui::{Action, Frame, Id};

pub use access::Access;
pub use ask::Restart;
pub use assistant::{Assistant, Button as SetupButton, Step as SetupStep};
pub use choice::Choice;
pub use connect::{FlowEvent, FlowHandle, status_text};
pub use games::{
    Game, Games, Install, Offer, OneGame, OneRow, Order, Place, Places, Room, Row as GameRow,
    Wanted,
};
pub use host::{Host, Row as HostRow};
pub use hostupdate::{HostUpdate, Phase as HostUpdatePhase};
pub use menu::{Menu, Pick};
pub use pc::{Key, Pc};
pub use pcs::{Pcs, Prompt as PcPrompt, PromptPick, Row as PcRow};
pub use session::{Do, Kind, Local, Row, Session, notices, quality_lines, screen_for};
pub use shell::Shell;
pub use steam::SteamPage;
pub use stream::StreamPage;
pub use tiles::Tiles;
pub use trust::Trust;

pub(crate) use layout::{
    SECONDARY_H, actions, bottom, column, dialog, heading_at, left, page, paragraph, scroll, step,
};
pub use unreachable::Unreachable;
pub use update::{OWN_VERSION, Phase as UpdatePhase, Prompt as UpdatePrompt};
pub use wake::Wake;

use crate::args::{Missing, StartMode};
use crate::discover::Found;
use crate::flow::{Question, Reply};
use crate::paths::Dirs;
use crate::play::Player;
use crate::state::{ClientState, Known};
use crate::stream::Codec;

/// What the client runs with; `main` fills it from the environment.
pub struct Env {
    pub dirs: Dirs,
    pub runner: Arc<dyn Runner>,
    /// `podstage-play`, if found.
    pub player: Player,
    /// This device's screen mode, the stream's.
    pub mode: StreamMode,
    /// The exact rate of `mode.fps` ([`stream::display_rate`](crate::stream::display_rate)).
    pub fps_millihz: Option<u32>,
    /// The window's screen has HDR on.
    pub hdr: bool,
    /// The language of the locale; a host that names one wins.
    pub lang: String,
    /// The name offered for this device.
    pub device_name: String,
    /// Sets the client's and the job wait's pauses; tests shorten them.
    pub pause: Duration,
    /// Where the Steam installs are looked for.
    pub home: PathBuf,
    /// The AppImage this client runs from, if any.
    pub appimage: Option<PathBuf>,
    /// The folder of the menu entry; none on SteamOS.
    pub applications: Option<PathBuf>,
    /// Started through Steam: no step closes Steam.
    pub by_steam: bool,
    /// In Gaming Mode the client sees the Deck's controller only as Steam's
    /// pad, without trackpads, back buttons and motion.
    pub steams_pad: bool,
    /// Where the own host search asks when `avahi-browse` cannot; none in
    /// tests that must stay off the network.
    pub mdns: Option<SocketAddrV4>,
    /// Sends a magic packet, [`wake::send`](crate::wake::send).
    pub wake: Box<dyn Fn(Mac)>,
}

/// The page shown.
pub enum Page {
    Missing(Vec<Missing>),
    Assistant(Assistant),
    Host(Host),
    Access(Access),
    Tiles(Tiles),
    Games(Games),
    OneGame(OneGame),
    Pcs(Pcs),
    Session(Session),
    Stream(StreamPage),
    Steam(SteamPage),
}

pub enum Overlay {
    Menu(Menu),
    Pc(PcPrompt),
    Places(Places),
    Choice(Choice),
    Unreachable(Unreachable),
    Wake(Wake),
    Trust(Trust),
    Ask(Ask),
    Update(UpdatePrompt),
    HostUpdate(HostUpdate),
}

/// A question of the running connect flow.
pub enum Ask {
    Blocker {
        question: Question,
        reply: Sender<Reply>,
        focus: usize,
    },
    Resolution {
        choices: Vec<String>,
        reply: Sender<Option<String>>,
        focus: usize,
    },
    Restart(Restart),
}

/// What a thread answers. Hello to HostUpdate come from one host and carry its
/// [`Key`]; the others belong to the pages and carry the epoch.
pub(crate) enum Msg {
    Hello(Result<Hello, ClientError>),
    State(Result<State, ClientError>),
    Library(Result<GameLibrary, ClientError>),
    SteamGames(Result<Vec<SteamGames>, ClientError>),
    /// The orders after one was added or taken away.
    SteamWork(Result<SteamWork, ClientError>),
    /// The sandboxes and what one without a selection shows.
    Boxes(Result<(Vec<Sandbox>, Vec<SteamApp>), ClientError>),
    BoxPatched(Result<Sandbox, ClientError>),
    Preview(Sid, Result<Vec<u8>, ClientError>),
    Flow(u64, FlowEvent),
    Stopped(Sid, Result<(), ClientError>),
    Patched(Sid, Result<(), ClientError>),
    Created(Result<Sid, ClientError>),
    HostUpdate(hostupdate::Event),
    Hosts(Vec<Found>),
    Probe(String, Result<Hello, ClientError>),
    SignedIn(Result<host::SignedIn, host::SignInError>),
    Access(access::Event),
    Setup(assistant::SetupEvent),
    Update(update::UpdateEvent),
    /// The codecs `podstage-play` decodes.
    Decoders(Vec<Codec>),
}

pub struct App {
    pub env: Env,
    pub state: ClientState,
    pub page: Page,
    pub overlay: Option<Overlay>,
    /// Previews that arrived as a picture, shown or dropped.
    pub preview_pictures: usize,
    /// The client is to end.
    pub quit: bool,
    /// The hosts this device is signed in at, in the order of the file: the
    /// one used last first. Never empty: without a sign-in it is one without
    /// a client.
    pcs: Vec<Pc>,
    /// The last key or epoch given.
    keys: Key,
    offers: offers::Offers,
    flow: Option<FlowHandle>,
    /// Flows started so far; names the current one.
    flows: u64,
    /// Threads of flows the user left, waited for at the end.
    left: Vec<JoinHandle<()>>,
    tx: Sender<(Key, Msg)>,
    rx: Receiver<(Key, Msg)>,
    /// Answers to the pages of an earlier sign-in are dropped.
    epoch: Key,
    /// A sign-in at another address takes the place of the only host, which
    /// does not answer or no longer knows this device: a PC with a new
    /// address stays one host.
    replaces: bool,
    /// Changes of page or overlay.
    generation: u64,
    now_ms: u64,
    /// The assistant while its host step shows the sign-in page.
    setup: Option<Assistant>,
    /// An offered version "Later" put off until the client restarts.
    postponed: Option<String>,
    /// The first hello call of this start ended, answered or not.
    confirmed: bool,
    /// `launch.sh` of an installed update, for `main` to run.
    pub exec: Option<PathBuf>,
}

impl App {
    pub fn new(env: Env, state: ClientState, mode: StartMode, host: &str, code: &str) -> App {
        crate::play::sweep(&env.player.runtime);
        let (tx, rx) = mpsc::channel();
        let last = Known {
            host: state.host.clone(),
            token: state.token.clone(),
            name: state.name.clone(),
            cert: state.cert,
            ..Known::default()
        };
        let known = std::iter::once(last).chain(state.hosts.iter().cloned());
        let pcs: Vec<Pc> = (1..)
            .zip(known)
            .map(|(key, known)| Pc::new(key, known, env.pause))
            .collect();
        let mut app = App {
            env,
            state,
            page: Page::Missing(Vec::new()),
            overlay: None,
            preview_pictures: 0,
            quit: false,
            keys: pcs.len() as Key,
            pcs,
            offers: offers::Offers::default(),
            flow: None,
            flows: 0,
            left: Vec::new(),
            tx,
            rx,
            epoch: 0,
            replaces: false,
            generation: 0,
            now_ms: 0,
            setup: None,
            postponed: None,
            confirmed: false,
            exec: None,
        };
        match mode {
            StartMode::Tiles if app.pcs[0].client.is_some() => app.show_tiles(),
            StartMode::Tiles | StartMode::SignIn => app.open_host(host, code),
            StartMode::Assistant => app.open_assistant(host, code),
            StartMode::Missing(missing) => app.go(Page::Missing(missing)),
        }
        app
    }

    /// The language of the texts: that of the PC in front ([`App::host`]).
    pub fn lang(&self) -> &str {
        self.lang_of(self.host())
    }

    /// What `pc` is set to, else the device's: for `auto` and before its
    /// first answer.
    pub(super) fn lang_of<'a>(&'a self, pc: &'a Pc) -> &'a str {
        let chosen = pc.hello.as_ref().and_then(|h| h.lang.as_deref());
        chosen.unwrap_or(&self.env.lang)
    }

    /// The window is to be hidden: `podstage-play` shows the stream.
    pub fn streaming(&self) -> bool {
        self.flow.as_ref().is_some_and(FlowHandle::streaming)
    }

    /// Ends a running stream and waits for the flows to finish.
    pub fn shutdown(&mut self) {
        self.quit = true;
        self.cancel_flow();
        connect::wait(&mut self.left);
        self.offers_end();
    }

    pub(crate) fn go(&mut self, page: Page) {
        self.added_seen();
        self.page = page;
        self.close_overlay();
        self.generation += 1;
        for pc in &mut self.pcs {
            pc.preview_polled_ms = None;
        }
    }

    pub(crate) fn open(&mut self, overlay: Overlay) {
        self.overlay = Some(overlay);
        self.generation += 1;
    }

    pub(crate) fn close_overlay(&mut self) {
        if self.overlay.take().is_some() {
            self.generation += 1;
        }
    }

    /// Runs `work` on a thread; its messages carry `tag`: a host's key, or
    /// the epoch of a page. [`App::tick`] reads them while that host or
    /// epoch is still there.
    pub(crate) fn spawn(
        &self,
        tag: Key,
        work: impl FnOnce(Sender<(Key, Msg)>, Key) + Send + 'static,
    ) {
        let tx = self.tx.clone();
        let started = thread::Builder::new()
            .name("host-call".to_owned())
            .spawn(move || work(tx, tag));
        if let Err(e) = started {
            log::error!("no thread for a host call: {e}");
        }
    }

    /// One call to host `key` on a thread whose answer is a message.
    pub(crate) fn ask(&self, key: Key, work: impl FnOnce() -> Msg + Send + 'static) {
        self.spawn(key, move |tx, tag| {
            let _ = tx.send((tag, work()));
        });
    }

    /// One call for the page on a thread whose answer is a message.
    pub(crate) fn call(&self, work: impl FnOnce() -> Msg + Send + 'static) {
        self.ask(self.epoch, work);
    }

    pub(crate) fn show_tiles(&mut self) {
        let opened = match &self.page {
            Page::Session(s) => Some((s.host, s.sandbox.clone())),
            _ => None,
        };
        let tiles = Tiles::new(self.groups(), self.has_games(), opened);
        self.go(Page::Tiles(tiles));
        for pc in &mut self.pcs {
            pc.polled_ms = None;
        }
        // A silent one among several is asked again by its state.
        let unknown = |pc: &&Pc| pc.hello.is_none() && !(self.several() && pc.silent);
        for pc in self.pcs.iter().filter(unknown) {
            self.ask_hello(pc.key);
        }
        self.check_version();
    }

    pub(crate) fn save(&self) {
        if let Err(e) = self.state.save(&self.env.dirs.state_file()) {
            log::error!("client.json not saved: {e}");
        }
    }

    /// A line on the page for an error it does not word.
    pub(crate) fn note(&mut self, text: String) {
        match &mut self.page {
            Page::Tiles(t) => t.note = text,
            Page::Games(g) => g.note = text,
            Page::OneGame(g) => g.note = text,
            Page::Host(h) => h.note = text,
            _ => log::warn!("{text}"),
        }
    }

    /// One action, through the same gate as the router's: a bound action
    /// the hint bar does not list is dropped, so a test that drives the
    /// app here meets the bar a user meets.
    pub fn act(&mut self, action: Action) {
        if !self.hints().allows(&action) {
            return;
        }
        match self.overlay {
            Some(Overlay::Menu(_)) => return self.on_menu(&action),
            Some(Overlay::Pc(_)) => return self.on_pc_prompt(&action),
            Some(Overlay::Places(_)) => return self.on_places(&action),
            Some(Overlay::Choice(_)) => return self.on_choice(&action),
            Some(Overlay::Unreachable(_)) => return self.on_unreachable(&action),
            Some(Overlay::Wake(_)) => return self.on_wake(&action),
            Some(Overlay::Trust(_)) => return self.on_trust(&action),
            Some(Overlay::Ask(_)) => return self.on_ask(&action),
            Some(Overlay::Update(_)) => return self.on_update(&action),
            Some(Overlay::HostUpdate(_)) => return self.on_host_update(&action),
            None => {}
        }
        if self.streaming() {
            return;
        }
        match self.page {
            Page::Missing(_) => self.on_missing(&action),
            Page::Assistant(_) => self.on_assistant(&action),
            Page::Host(_) => self.on_host(&action),
            Page::Access(_) => self.on_access(&action),
            Page::Tiles(_) => self.on_tiles(&action),
            Page::Games(_) => self.on_games(&action),
            Page::OneGame(_) => self.on_one(&action),
            Page::Pcs(_) => self.on_pcs(&action),
            Page::Session(_) => self.on_session(&action),
            Page::Stream(_) => self.on_stream(&action),
            Page::Steam(_) => self.on_steam(&action),
        }
    }

    pub fn point(&mut self, id: Id) {
        match &mut self.overlay {
            Some(Overlay::Menu(m)) => m.point(id),
            Some(Overlay::Pc(p)) => p.point(id),
            Some(Overlay::Places(p)) => p.point(id),
            Some(Overlay::Choice(q)) => q.point(id),
            Some(Overlay::Unreachable(u)) => u.point(id),
            // It has one button.
            Some(Overlay::Wake(_)) => {}
            Some(Overlay::Trust(t)) => t.point(id),
            Some(Overlay::Ask(Ask::Blocker { focus, .. } | Ask::Resolution { focus, .. })) => {
                *focus = id;
            }
            Some(Overlay::Ask(Ask::Restart(r))) => r.point(id),
            Some(Overlay::Update(p)) => p.point(id),
            Some(Overlay::HostUpdate(p)) => p.point(id),
            None if matches!(self.page, Page::Pcs(_)) => self.point_pcs(id),
            None if matches!(self.page, Page::Steam(_)) => self.point_steam(id),
            None if matches!(self.page, Page::OneGame(_)) => self.point_one(id),
            None => match &mut self.page {
                Page::Missing(_) | Page::Pcs(_) | Page::Steam(_) | Page::OneGame(_) => {}
                Page::Assistant(a) => a.point(id),
                Page::Host(h) => h.point(id),
                Page::Access(_) => {}
                Page::Tiles(t) => t.point(id),
                Page::Games(g) => g.point(id),
                Page::Session(s) => s.focus = id,
                Page::Stream(s) => s.point(id),
            },
        }
    }

    pub fn takes_text(&self) -> bool {
        if self.overlay.is_some() {
            return false;
        }
        match &self.page {
            Page::Host(h) => h.entry.is_some(),
            Page::Tiles(t) => t.entry.is_some(),
            _ => false,
        }
    }

    /// The page; an overlay on a panel over it; the hint bar of what is on
    /// top, from [`App::hints`] as the router's gate.
    pub fn view(&self, f: &mut Frame) {
        self.view_page(f);
        if let Some(overlay) = &self.overlay {
            f.scrim();
            match overlay {
                Overlay::Menu(m) => self.view_menu(m, f),
                Overlay::Pc(p) => self.view_pc_prompt(p, f),
                Overlay::Places(p) => self.view_places(p, f),
                Overlay::Choice(q) => self.view_choice(q, f),
                Overlay::Unreachable(u) => self.view_unreachable(u, f),
                Overlay::Wake(w) => self.view_wake(w, f),
                Overlay::Trust(t) => self.view_trust(t, f),
                Overlay::Ask(a) => self.view_ask(a, f),
                Overlay::Update(p) => self.view_update(p, f),
                Overlay::HostUpdate(p) => self.view_host_update(p, f),
            }
        }
        f.hint_bar(&self.hints());
    }

    fn view_page(&self, f: &mut Frame) {
        match &self.page {
            Page::Missing(missing) => self.view_missing(missing, f),
            Page::Assistant(a) => self.view_assistant(a, f),
            Page::Host(h) => self.view_host(h, f),
            Page::Access(a) => self.view_access(a, f),
            Page::Tiles(t) => self.view_tiles(t, f),
            Page::Games(g) => self.view_games(g, f),
            Page::OneGame(g) => self.view_one(g, f),
            Page::Pcs(p) => self.view_pcs(p, f),
            Page::Session(s) => self.view_session(s, f),
            Page::Stream(s) => self.view_stream(s, f),
            Page::Steam(s) => self.view_steam(s, f),
        }
    }
}
