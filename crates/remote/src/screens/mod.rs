//! The client's screens: one state machine ([`App`]) behind the one
//! `sdlui` screen ([`Shell`]). Host calls run on threads and answer through a
//! channel [`App::tick`] reads; a change of page or overlay replaces the
//! `Shell` on the router, which ends a running hold, press or drag so none
//! acts on a page that did not show what it was for.

mod access;
mod assistant;
mod connect;
mod entry;
mod host;
mod inbox;
mod keys;
mod layout;
mod menu;
mod session;
mod shell;
mod stream;
mod tiles;
mod unreachable;
mod update;

use std::collections::BTreeMap;
use std::net::SocketAddrV4;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use podstage_client::{Client, ClientError, Transport};
use podstage_core::run::Runner;
use podstage_proto::api::{Hello, State, StreamMode};
use podstage_proto::{Code, Sid};
use podstage_sdlui::widgets::Image;
use podstage_sdlui::{Action, Frame, Id};

pub use access::Access;
pub use assistant::{Assistant, Button as SetupButton, Step as SetupStep};
pub use connect::{FlowEvent, FlowHandle, status_text};
pub use host::{Host, Row as HostRow};
pub use menu::{Menu, Pick};
pub use session::{Do, Kind, Local, Row, Session, notices, quality_lines, screen_for};
pub use shell::Shell;
pub use stream::StreamPage;
pub use tiles::Tiles;

pub(crate) use layout::{
    SECONDARY_H, actions, bottom, column, dialog, heading_at, left, page, paragraph, scroll, step,
};
pub use unreachable::Unreachable;
pub use update::{OWN_VERSION, Phase as UpdatePhase, Prompt as UpdatePrompt};

use crate::args::{Missing, StartMode};
use crate::discover::Found;
use crate::flow::{Question, Reply};
use crate::paths::Dirs;
use crate::play::Player;
use crate::state::ClientState;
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
}

/// The page shown.
pub enum Page {
    Missing(Vec<Missing>),
    Assistant(Assistant),
    Host(Host),
    Access(Access),
    Tiles(Tiles),
    Session(Session),
    Stream(StreamPage),
}

pub enum Overlay {
    Menu(Menu),
    Unreachable(Unreachable),
    Ask(Ask),
    Update(UpdatePrompt),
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
}

pub(crate) enum Msg {
    Hello(Result<Hello, ClientError>),
    State(Result<State, ClientError>),
    Preview(Sid, Result<Vec<u8>, ClientError>),
    Hosts(Vec<Found>),
    Probe(String, Result<Hello, ClientError>),
    SignedIn(Result<host::SignedIn, host::SignInError>),
    Access(access::Event),
    Flow(u64, FlowEvent),
    Stopped(Sid, Result<(), ClientError>),
    Patched(Sid, Result<(), ClientError>),
    Created(Result<Sid, ClientError>),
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
    /// What the host's last `state` answered.
    pub host_state: Option<State>,
    pub hello: Option<Hello>,
    /// What this client knows of each sandbox beside the host's state.
    pub local: BTreeMap<Sid, Local>,
    /// The last preview of each running sandbox, for its tile.
    pub previews: BTreeMap<Sid, Image>,
    /// Previews that arrived as a picture, shown or dropped.
    pub preview_pictures: usize,
    /// The client is to end.
    pub quit: bool,
    client: Option<Client>,
    flow: Option<FlowHandle>,
    /// Flows started so far; names the current one.
    flows: u64,
    /// Threads of flows the user left, waited for at the end.
    left: Vec<JoinHandle<()>>,
    tx: Sender<(u64, Msg)>,
    rx: Receiver<(u64, Msg)>,
    /// Answers of an earlier host or sign-in are dropped.
    epoch: u64,
    /// Changes of page or overlay.
    generation: u64,
    polling: bool,
    polled_ms: Option<u64>,
    preview_polled_ms: Option<u64>,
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

fn client_of(base: &str, token: &str, pause: Duration) -> Option<Client> {
    Transport::tcp(base, token)
        .ok()
        .map(|t| Client::new(t).with_poll_interval(pause))
}

impl App {
    pub fn new(env: Env, state: ClientState, mode: StartMode, host: &str, code: &str) -> App {
        crate::play::sweep(&env.player.runtime);
        let (tx, rx) = mpsc::channel();
        let client = client_of(&state.host, &state.token, env.pause);
        let mut app = App {
            env,
            state,
            page: Page::Missing(Vec::new()),
            overlay: None,
            host_state: None,
            hello: None,
            local: BTreeMap::new(),
            previews: BTreeMap::new(),
            preview_pictures: 0,
            quit: false,
            client,
            flow: None,
            flows: 0,
            left: Vec::new(),
            tx,
            rx,
            epoch: 0,
            generation: 0,
            polling: false,
            polled_ms: None,
            preview_polled_ms: None,
            now_ms: 0,
            setup: None,
            postponed: None,
            confirmed: false,
            exec: None,
        };
        match mode {
            StartMode::Tiles if app.client.is_some() => app.show_tiles(),
            StartMode::Tiles | StartMode::SignIn => app.open_host(host, code),
            StartMode::Assistant => app.open_assistant(host, code),
            StartMode::Missing(missing) => app.go(Page::Missing(missing)),
        }
        app
    }

    /// The language of the texts.
    pub fn lang(&self) -> &str {
        let hello = self.hello.as_ref().and_then(|h| h.lang.as_deref());
        hello.unwrap_or(&self.env.lang)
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
    }

    pub(crate) fn go(&mut self, page: Page) {
        self.page = page;
        self.close_overlay();
        self.generation += 1;
        self.preview_polled_ms = None;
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

    /// The signed-in client of the current host.
    pub(crate) fn client(&self) -> Option<Client> {
        self.client.clone()
    }

    /// Runs `work` on a thread; its message is read by [`App::tick`] unless
    /// the host changed meanwhile.
    pub(crate) fn spawn(&self, work: impl FnOnce(Sender<(u64, Msg)>, u64) + Send + 'static) {
        let (tx, epoch) = (self.tx.clone(), self.epoch);
        let started = thread::Builder::new()
            .name("host-call".to_owned())
            .spawn(move || work(tx, epoch));
        if let Err(e) = started {
            log::error!("no thread for a host call: {e}");
        }
    }

    /// One call on a thread whose answer is a message.
    pub(crate) fn call(&self, work: impl FnOnce() -> Msg + Send + 'static) {
        self.spawn(move |tx, epoch| {
            let _ = tx.send((epoch, work()));
        });
    }

    pub(crate) fn show_tiles(&mut self) {
        let selected = match &self.page {
            Page::Session(s) => Some(s.sandbox.clone()),
            _ => None,
        };
        let mut tiles = Tiles::default();
        tiles.select(selected.as_ref(), &self.shown(), self.manages());
        self.go(Page::Tiles(tiles));
        self.polled_ms = None;
        if self.hello.is_none() {
            self.ask_hello();
        } else {
            self.check_version();
        }
    }

    /// The hello of the signed-in host: its name and language.
    pub(crate) fn ask_hello(&self) {
        if let Some(client) = self.client() {
            self.call(move || Msg::Hello(client.open_hello()));
        }
    }

    /// A new sign-in: the earlier host's answers, state and flow are gone.
    pub(crate) fn signed_in(&mut self, base: &str, token: &str, device: &str, hello: Hello) {
        self.state.host = base.to_owned();
        self.state.token = token.to_owned();
        self.state.device = device.to_owned();
        self.save();
        self.forget();
        self.client = client_of(base, token, self.env.pause);
        self.hello = Some(hello);
        self.confirm_update();
        if !self.resume_assistant() {
            self.show_tiles();
        }
    }

    /// Drops what belongs to the current host and sign-in.
    fn forget(&mut self) {
        self.epoch += 1;
        self.cancel_flow();
        self.client = None;
        self.host_state = None;
        self.hello = None;
        self.local.clear();
        self.previews.clear();
        self.polling = false;
    }

    pub(crate) fn save(&self) {
        if let Err(e) = self.state.save(&self.env.dirs.state_file()) {
            log::error!("client.json not saved: {e}");
        }
    }

    /// Signs this device out here; the host keeps it until revoked there.
    pub(crate) fn sign_out(&mut self) {
        self.state.token.clear();
        self.save();
        self.forget();
        self.open_host("", "");
    }

    /// Leaves for the sign-in page of another host.
    pub(crate) fn other_host(&mut self) {
        self.forget();
        self.client = client_of(&self.state.host, &self.state.token, self.env.pause);
        self.open_host("", "");
    }

    /// The host refused the token: the sign-in opens once; answers still on
    /// the way belong to the dropped client.
    fn rejected(&mut self) {
        let host = self.state.host.clone();
        self.forget();
        self.open_host(host.trim_start_matches("http://"), "");
        if let Page::Host(page) = &mut self.page {
            page.note = podstage_sdlui::tr(
                &self.env.lang,
                "The host no longer knows this device. Sign in again.",
                &[],
            );
        }
    }

    /// Words a failed call outside the flow. True when handled.
    pub(crate) fn failed(&mut self, error: &ClientError) -> bool {
        match error {
            ClientError::Api(e) if e.code == Code::Unauthorized => {
                self.rejected();
                true
            }
            ClientError::Down(_) => {
                if !matches!(self.overlay, Some(Overlay::Unreachable(_))) {
                    let now = self.now_ms;
                    self.open(Overlay::Unreachable(Unreachable::new(now)));
                } else if let Some(Overlay::Unreachable(u)) = &mut self.overlay {
                    u.failed(self.now_ms);
                }
                true
            }
            _ => false,
        }
    }

    /// A line on the page for an error it does not word.
    pub(crate) fn note(&mut self, text: String) {
        match &mut self.page {
            Page::Tiles(t) => t.note = text,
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
            Some(Overlay::Unreachable(_)) => return self.on_unreachable(&action),
            Some(Overlay::Ask(_)) => return self.on_ask(&action),
            Some(Overlay::Update(_)) => return self.on_update(&action),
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
            Page::Session(_) => self.on_session(&action),
            Page::Stream(_) => self.on_stream(&action),
        }
    }

    pub fn point(&mut self, id: Id) {
        match &mut self.overlay {
            Some(Overlay::Menu(m)) => m.point(id),
            Some(Overlay::Unreachable(u)) => u.point(id),
            Some(Overlay::Ask(Ask::Blocker { focus, .. } | Ask::Resolution { focus, .. })) => {
                *focus = id;
            }
            Some(Overlay::Update(p)) => p.point(id),
            None => match &mut self.page {
                Page::Missing(_) => {}
                Page::Assistant(a) => a.point(id),
                Page::Host(h) => h.point(id),
                Page::Access(_) => {}
                Page::Tiles(t) => t.point(id),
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
                Overlay::Unreachable(u) => self.view_unreachable(u, f),
                Overlay::Ask(a) => self.view_ask(a, f),
                Overlay::Update(p) => self.view_update(p, f),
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
            Page::Session(s) => self.view_session(s, f),
            Page::Stream(s) => self.view_stream(s, f),
        }
    }
}
