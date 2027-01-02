//! The browser stream (0.11 design 6.14): the stream library's
//! WebTransport server on the session's browser port, `browser.prepare`,
//! and the start a page asks for once its token admitted it.
//!
//! A ticket holds the session for its device as a launch's answer does
//! ([`Tracker::wait_browser`]). Its token admits one connection, from the
//! sources a `prepare` naming the same peer admits for RTSP and only while
//! its ticket is the newest that waits: an older token, or one whose hold
//! ran out or was cancelled, starts nothing. The page's start names the
//! ticket its token was issued for and starts that ticket only, so a
//! connection that outlived its ticket never starts a later one of
//! another device. The token is key material: it goes into the answer
//! line and nowhere else, no log line names it.

use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Weak};

use moonshine_ui::Network;
use moonshine_ui::stream::{
    Access, StreamBackend, StreamLink, StreamRequest, WebTransportCertificate,
};
use podstage_proto::host::{
    BROWSER_FPS, BROWSER_HEIGHT, BROWSER_WIDTH, BrowserAnswer, BrowserPrepareRequest, HostCode,
    Over, PAGE_JOIN_REFUSED, browser_mode_fits,
};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::answers::{answer, refuse};
use super::state::{Admission, Prepared, Tracker};
use super::{Streamer, UnderWay, config};
use crate::engine::{BrowserStart, Engine};

/// What the page shows when the streamer ends under it.
const ENDS: &str = "The session ends.";

/// The WebTransport server's tasks and the scope of its connections.
pub(super) struct Pages {
    tasks: Vec<JoinHandle<()>>,
    /// Each connection's task ends when this is dropped.
    _alive: Option<watch::Sender<()>>,
}

impl Pages {
    /// Ends the server and every connection: without the scope a page's
    /// connection runs on after the streamer ended, until the page closes
    /// it.
    pub(super) fn stop(self) {
        self.tasks.iter().for_each(JoinHandle::abort);
    }
}

/// Starts the WebTransport server on the browser port of `session.json`;
/// no task without a port. A server that does not start leaves the
/// session without a browser stream, with this log line: Moonlight
/// streams on, and `browser.prepare` answers `bad_request`.
pub(super) async fn start<E: Engine>(streamer: &Arc<Streamer<E>>) -> Pages {
    let none = Pages {
        tasks: Vec::new(),
        _alive: None,
    };
    let Some(port) = streamer.file.ports.browser else {
        return none;
    };
    let (alive, scope) = watch::channel(());
    match serve(streamer, port, scope).await {
        Ok((transport, tasks)) => {
            let _ = streamer.browser.set(transport);
            Pages {
                tasks,
                _alive: Some(alive),
            }
        }
        Err(e) => {
            tracing::warn!("the browser stream does not start: {e}");
            none
        }
    }
}

async fn serve<E: Engine>(
    streamer: &Arc<Streamer<E>>,
    port: u16,
    alive: watch::Receiver<()>,
) -> Result<(Arc<moonshine_ui::stream::WebTransport>, Vec<JoinHandle<()>>), String> {
    let address = config::address(&streamer.file);
    let ip: IpAddr = address
        .parse()
        .map_err(|e| format!("address {address}: {e}"))?;
    let access = Access {
        // Who may connect is the token's check, not the network.
        allowed_networks: vec![Network::parse("0.0.0.0/0")?, Network::parse("::/0")?],
        host_names: Vec::new(),
        origins: streamer.file.browser_origins.clone(),
    };
    let certificate = WebTransportCertificate::SelfSigned {
        names: vec!["localhost".to_owned()],
    };
    let backend = Arc::new(Backend(Arc::downgrade(streamer)));
    moonshine_ui::stream::serve(
        backend,
        &[SocketAddr::new(ip, port)],
        port,
        certificate,
        Arc::new(access),
        alive,
    )
    .await
}

/// The server's backend: the streamer, as long as it runs.
struct Backend<E>(Weak<Streamer<E>>);

impl<E: Engine> StreamBackend for Backend<E> {
    fn start_stream(
        &self,
        page: StreamRequest,
        ticket: u64,
    ) -> impl Future<Output = Result<StreamLink, String>> + Send {
        let streamer = self.0.upgrade();
        async move {
            match streamer {
                Some(streamer) => streamer.start_browser(page, ticket).await,
                None => Err(ENDS.to_owned()),
            }
        }
    }
}

impl<E: Engine> Streamer<E> {
    /// `browser.prepare`: admitted as a `prepare`, then a ticket that
    /// holds the session for the device. The answer line.
    pub(crate) async fn browser_prepare(
        self: &Arc<Self>,
        req: BrowserPrepareRequest,
    ) -> serde_json::Result<String> {
        let id = req.id;
        let Some(transport) = self.browser.get().cloned() else {
            return refuse(
                id,
                HostCode::BadRequest,
                "this session has no browser stream",
            );
        };
        if !browser_mode_fits(&req.mode) {
            let (w, h, f) = (BROWSER_WIDTH, BROWSER_HEIGHT, BROWSER_FPS);
            let text = format!(
                "mode runs {}..{} x {}..{} at {}..{} fps",
                w.start(),
                w.end(),
                h.start(),
                h.end(),
                f.start(),
                f.end()
            );
            return refuse(id, HostCode::BadRequest, text);
        }
        if req.app.as_ref().is_some_and(|a| a.command.is_empty()) {
            return refuse(id, HostCode::BadRequest, "app.command is empty");
        }
        if self.under_way.load(std::sync::atomic::Ordering::Acquire) {
            return refuse(id, HostCode::InUse, "a launch of this session is under way");
        }
        let _busy = self.busy.lock().await;
        let phase = self.engine.status().await.map(|s| s.phase);
        let admission = self
            .tracker()
            .admit(req.device.as_deref(), phase, self.now());
        if let Admission::InUse(text) = admission {
            return refuse(id, HostCode::InUse, text);
        }
        // The library lets a page join only a session a page started: a
        // ticket into another would start nothing, and hold the session
        // for the hold.
        if admission == Admission::Resume && !self.tracker().paged() {
            return refuse(id, HostCode::InUse, PAGE_JOIN_REFUSED);
        }
        let prepared = Prepared {
            device: req.device.clone(),
            app_id: req.app_id,
            mode: req.mode.clone(),
            lets_in: false,
            hdr: false,
        };
        let mut generation = 0;
        self.change(|t, now| {
            let (g, changed) = t.wait_browser(prepared, req.app.clone(), now);
            generation = g;
            changed
        });
        let sources = self.sources(req.peer);
        let streamer = Arc::downgrade(self);
        let admits = move |peer: IpAddr| {
            sources.admits(peer)
                && streamer
                    .upgrade()
                    .is_some_and(|s| s.tracker().live_browser(s.now()) == generation)
        };
        let host = req.host.to_canonical();
        match transport.issue_token_for(admits, generation, Some(host.to_string())) {
            Ok(issued) => {
                let at = SocketAddr::new(host, issued.port);
                let url = format!("https://{at}/stream?token={}", issued.token);
                let hash = issued
                    .certificate_hash
                    .as_deref()
                    .map_or_else(String::new, hex::encode);
                tracing::info!(app_id = req.app_id, "a browser stream is prepared");
                // Without a stream session the page's start launches: a
                // session can appear before it only through the same
                // device's `prepare`, which drops this ticket.
                let launches = phase.is_none();
                answer(&BrowserAnswer::new(id, url, hash, issued.token, launches))
            }
            Err(text) => {
                self.change(|t, now| t.forget_browser(None, now));
                refuse(id, HostCode::Internal, text)
            }
        }
    }

    /// The start a page asks for once its token for `ticket` admitted it:
    /// that ticket's launch without a stream session, else the page joins
    /// the running one (the library lets a page join only the session a
    /// page streamed last). A ticket that no longer waits starts nothing,
    /// and a newer one that waits stays untouched. The text for the page
    /// when it does not start.
    async fn start_browser(&self, page: StreamRequest, ticket: u64) -> Result<StreamLink, String> {
        if self.under_way.load(std::sync::atomic::Ordering::Acquire) {
            return Err("A launch of this session is under way. Try again in a moment.".to_owned());
        }
        let _busy = self.busy.lock().await;
        let _under_way = UnderWay::set(&self.under_way);
        let Some(waiting) = self.tracker().start_browser(ticket, self.now()) else {
            return Err("This stream's ticket ran out. Start the stream again.".to_owned());
        };
        let device = waiting.prepared.device.clone();
        let launch = self.engine.status().await.is_none();
        let running = self.tracker().prepared().cloned();
        // A running session keeps its app and mode; the device is the new one.
        let prepared = match running.filter(|_| !launch) {
            Some(running) => Prepared {
                device: device.clone(),
                lets_in: false,
                ..running
            },
            None => Prepared {
                hdr: page.hdr,
                ..waiting.prepared
            },
        };
        self.gate.close();
        self.empty(Over::Taken).await;
        if launch {
            self.change(|t, now| t.take(prepared.clone(), now));
        }
        let start = BrowserStart {
            page,
            app: waiting.app.unwrap_or_else(|| self.file.app.clone()),
            app_id: prepared.app_id,
            mode: prepared.mode.clone(),
        };
        match self.engine.browser(start).await {
            Ok(link) => {
                if !launch {
                    self.change(|t, now| t.take(prepared, now));
                }
                if self.cancelled(device.as_deref()) {
                    tracing::info!("a cancel ended the browser stream's start");
                    return Err("The stream was cancelled.".to_owned());
                }
                let now = self.now();
                let mut tracker = self.tracker();
                tracker.hold(now);
                tracker.page_took();
                drop(tracker);
                tracing::info!(launched = launch, "a browser stream started");
                Ok(link)
            }
            Err(text) => {
                tracing::warn!("the browser stream did not start: {text}");
                if launch {
                    self.change(Tracker::clear);
                }
                Err(text)
            }
        }
    }
}
