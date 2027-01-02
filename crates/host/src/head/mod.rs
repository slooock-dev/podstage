//! `podstage-host head`: the one GameStream endpoint of the host. Moonlight
//! pairs, lists apps and launches here; the stream library's web server
//! serves it, its session side relayed to the service over `head.sock`.
//! The head stores nothing: devices and apps are what the service last
//! sent, the identity is read and never written.

mod apps;
mod link;
mod pairing;
mod register;
mod relay;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_shutdown::ShutdownManager;
use moonshine::ShutdownReason;
use moonshine::app_scanner::ApplicationManager;
use moonshine::clients::ClientManager;
use moonshine::webserver::{SessionBackend, Webserver, WebserverConfig};
use podstage_proto::host::Capabilities;
use tokio::signal::unix::{SignalKind, signal};
use tokio::task::JoinHandle;

use crate::identity;
use link::Hub;
use register::Register;
use relay::Relay;

pub use relay::{CALL_WAIT, CANCEL_CLEAR_WAIT, NOT_RUNNING};

/// Every address of its network, which is the host's or, while Moonlight's
/// ports are closed, none. Moonlight takes the RTSP host from the local
/// address of its HTTPS connection.
const BIND_ADDRESS: &str = "0.0.0.0";

/// The HTTPS port lies this far below the HTTP port (GameStream's layout).
const HTTPS_OFFSET: u16 = 5;

#[derive(Debug, Clone)]
pub struct Options {
    pub identity: PathBuf,
    pub socket: PathBuf,
    /// The HTTP port; HTTPS is 5 below.
    pub port_base: u16,
    /// The host name Moonlight shows.
    pub name: String,
    /// The `Capabilities` file `podstage-host caps` wrote.
    pub caps: PathBuf,
}

const USAGE: &str =
    "usage: podstage-host head --identity DIR --socket PATH --port-base N --name NAME --caps FILE";

impl Options {
    /// Every flag once, none else.
    pub fn parse(args: &[String]) -> Result<Options, String> {
        let mut given: [Option<&String>; 5] = [None; 5];
        let names = ["--identity", "--socket", "--port-base", "--name", "--caps"];
        let mut rest = args.iter();
        while let Some(flag) = rest.next() {
            let slot = names
                .iter()
                .position(|n| n == flag)
                .ok_or_else(|| format!("unknown argument {flag}; {USAGE}"))?;
            let value = rest.next().ok_or_else(|| format!("{flag} needs a value"))?;
            if given[slot].replace(value).is_some() {
                return Err(format!("{flag} given twice"));
            }
        }
        let [
            Some(identity),
            Some(socket),
            Some(port_base),
            Some(name),
            Some(caps),
        ] = given
        else {
            return Err(USAGE.to_owned());
        };
        Ok(Options {
            identity: identity.into(),
            socket: socket.into(),
            port_base: port_base
                .parse()
                .map_err(|_| format!("--port-base {port_base}: no port"))?,
            name: name.clone(),
            caps: caps.into(),
        })
    }
}

/// A running head. Dropped without [`Head::stop`], its tasks end with the
/// runtime.
pub struct Head {
    relay: Arc<Relay>,
    shutdown: ShutdownManager<ShutdownReason>,
    link: JoinHandle<()>,
    options: Options,
}

impl Head {
    /// Reads the identity and the caps file, binds `head.sock` and starts
    /// the web server. Refuses to start without a readable identity or caps
    /// file and binds nothing then. A web server port that cannot be bound
    /// ends the head later, through [`Head::stopped`].
    pub async fn start(options: Options) -> Result<Head, String> {
        if options.port_base <= HTTPS_OFFSET {
            return Err(format!("--port-base {}: too low", options.port_base));
        }
        if options.name.trim().is_empty() || options.name.chars().any(char::is_control) {
            return Err("--name: a printable name".to_owned());
        }
        let identity = identity::load(&options.identity)?;
        let capabilities = read_caps(&options.caps)?;

        let clients = ClientManager::pushed(identity.cert_pem.clone(), identity.key_pem.clone());
        let hub = Arc::new(Hub::new(Register::new(clients.clone()), capabilities));
        let relay = Arc::new(Relay::new(hub.clone()));
        let listener = link::bind(&options.socket)?;

        let shutdown = ShutdownManager::new();
        let backend: Arc<dyn SessionBackend> = relay.clone();
        let started = Webserver::with_backend(
            options.name.clone(),
            BIND_ADDRESS.to_owned(),
            // The relay always answers a port, so the server's own is never used.
            0,
            WebserverConfig {
                port: options.port_base,
                port_https: options.port_base - HTTPS_OFFSET,
                enable_pairing: true,
                certificate: identity.cert.clone(),
                private_key: identity.key.clone(),
            },
            ApplicationManager::new(Vec::new(), Vec::new()),
            capabilities.codecs,
            capabilities.hdr,
            identity.unique_id.clone(),
            identity.cert_pem.clone(),
            clients,
            backend,
            shutdown.clone(),
        );
        if started.is_err() {
            link::unbind(&options.socket);
            return Err(format!(
                "the web server did not start on port {}",
                options.port_base
            ));
        }
        let link = tokio::spawn(link::serve(listener, hub));
        Ok(Head {
            relay,
            shutdown,
            link,
            options,
        })
    }

    /// The session side the web server calls, for tests that drive it
    /// without HTTP.
    pub fn backend(&self) -> Arc<dyn SessionBackend> {
        self.relay.clone()
    }

    /// Resolves once the head ends: a web server that could not listen, or
    /// [`Head::stop`].
    pub async fn stopped(&self) -> ShutdownReason {
        self.shutdown.wait_shutdown_triggered().await
    }

    /// Stops the web server and the socket and removes the socket file.
    pub async fn stop(self) {
        let _ = self.shutdown.trigger_shutdown(ShutdownReason::AppQuit);
        self.link.abort();
        let _ = self.link.await;
        link::unbind(&self.options.socket);
        self.shutdown.wait_shutdown_complete().await;
    }
}

/// The caps file: one `Capabilities` object. Without it Moonlight would be
/// offered codecs nobody checked.
fn read_caps(path: &Path) -> Result<Capabilities, String> {
    let text =
        fs::read_to_string(path).map_err(|e| format!("caps file {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("caps file {}: {e}", path.display()))
}

/// `head`: serves until SIGTERM or SIGINT; a web server port that cannot
/// be bound ends it with an error.
pub fn run(args: &[String]) -> Result<(), String> {
    let options = Options::parse(args)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("runtime: {e}"))?;
    runtime.block_on(async {
        let mut terminate = signal(SignalKind::terminate()).map_err(|e| format!("SIGTERM: {e}"))?;
        let mut interrupt = signal(SignalKind::interrupt()).map_err(|e| format!("SIGINT: {e}"))?;
        let (http, https) = (
            options.port_base,
            options.port_base.saturating_sub(HTTPS_OFFSET),
        );
        let head = Head::start(options).await?;
        tracing::info!("head: HTTP on {http}, HTTPS on {https}");
        let reason = tokio::select! {
            _ = terminate.recv() => None,
            _ = interrupt.recv() => None,
            reason = head.stopped() => Some(reason),
        };
        head.stop().await;
        match reason {
            Some(ShutdownReason::HttpShutdown) => Err(format!("cannot serve HTTP on port {http}")),
            Some(ShutdownReason::HttpsShutdown) => {
                Err(format!("cannot serve HTTPS on port {https}"))
            }
            _ => Ok(()),
        }
    })
}
