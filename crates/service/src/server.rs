//! The listeners and the life of the service: the unix socket always, TCP
//! always, one request per connection. TCP is bound to
//! `127.0.0.1:<web.port>` while LAN access is off (the local web session)
//! and to the LAN address while it is on; it follows the config without a
//! restart ([`Shared::follow_config`], and a look at the config's revision
//! every `FOLLOW_S`), while the unix socket stays bound and the local
//! sessions, held in memory, stay live. The mDNS record is published only
//! while the LAN bind is up.
//!
//! The socket's folder is 0700 and the socket 0600: whoever reaches it
//! has every route without a token. A socket file left by a dead process
//! is replaced; one that answers means another `serve` runs, and this one
//! refuses. "Answers" is decided by connecting, under `api.sock.lock`,
//! never by a pid file, which a crash leaves wrong.
//!
//! Each listener has `CONNECTIONS_MAX` slots, taken before `accept`: a
//! connection past the cap waits in the kernel's backlog until one ends,
//! and the LAN never starves the socket. One peer address holds at most
//! `CONNECTIONS_PER_PEER` of the TCP slots (`peers`), so one LAN client
//! cannot take them all, and a handler runs at most `HANDLER_S`
//! (`opts::handler_limit`). A head must arrive within
//! `SOCKET_TIMEOUT_S`, a body frame too, and a response write that makes
//! no progress for that long ends the connection, so every slot comes
//! back.

mod call;
mod deadline;
mod opts;
mod peers;
mod pipeline;
mod side;
mod socket;
mod tcp;

use std::io;
use std::net::SocketAddr;
use std::os::unix::net::UnixListener as StdUnixListener;
use std::path::{Path, PathBuf};
#[cfg(feature = "stand-ins")]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use podstage_core::error::{Error, Result};
use podstage_core::games::places::KeptLibraries;
use podstage_core::locks;
use podstage_core::podman::image;
use podstage_core::run::Ctx;
use podstage_core::sandbox::hostlogin;
use podstage_core::setup::clientpkg::Packages;
use podstage_core::setup::desktop;
use podstage_proto::Code;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, UnixListener};
use tokio::sync::{Notify, Semaphore, watch};

use self::peers::Admission;
pub(crate) use self::peers::{Peers, Place};
use self::socket::{bind_socket, remove_socket};
use self::tcp::{Bind, Bound, Over, bind_tcp, log_bind, tcp_loop};
use crate::companion::Companion;
use crate::discovery::Discovery;
use crate::guards::{Hosts, Peer};
use crate::jobs::Jobs;
use crate::local::{self, OwnerLookup, Tickets};
use crate::routes::sandboxes::SizeStore;
use crate::routes::{self, Router, setup::LastChecks};
use crate::snapshot::Snapshot;
use crate::static_files::Files;
use crate::tray::notices::StopLog;
use crate::unit;

pub use call::Called;
pub use opts::{BODY_TOTAL_S, HANDLER_UNBOUNDED, Limits, ServeOpts, handler_limit};
pub use pipeline::CSP;
pub use side::{Bus, DiscoveryOpts};

/// What every request handler shares.
pub struct Shared {
    pub ctx: Ctx,
    pub jobs: Jobs,
    pub snapshot: Snapshot,
    pub files: Files,
    pub hosts: Hosts,
    /// The mDNS record's handle: whoever opens or closes the LAN listener
    /// tells it ([`Discovery::set`]).
    pub discovery: Discovery,
    /// The sandbox measurements `sandboxes.sizes` answers.
    pub sizes: SizeStore,
    /// The local web session's tickets and sessions, in memory only.
    pub local: Tickets,
    /// The service's own user: the owner a local caller's socket must have.
    pub uid: u32,
    /// The client package's hashes ([`Packages::locate`]).
    pub packages: Packages,
    /// The package downloads each TCP peer address has open.
    pub(crate) downloads: Arc<Peers>,
    /// The stops served through the route table, for the tray's notices.
    pub stops: StopLog,
    /// What the companion's tasks share; idle without
    /// `ServeOpts.companion`.
    pub companion: Arc<Companion>,
    /// Counts the served requests that change something ([`Shared::touches`]).
    touched: watch::Sender<u64>,
    pub(crate) owner: OwnerLookup,
    pub(crate) router: Router,
    pub(crate) limits: Limits,
    stop: watch::Sender<bool>,
    tcp: Mutex<Option<SocketAddr>>,
    lan_bound: AtomicBool,
    follow: Notify,
    /// How often a session was looked at for a request
    /// ([`crate::requests_watch`]); stays 0 without a session. A test's
    /// count only: the product build has no such field.
    #[cfg(feature = "stand-ins")]
    pub request_looks: AtomicU64,
    /// The last finished doctor run and setup plan of this service run.
    pub checks: Arc<LastChecks>,
    /// The jobs lock held exclusive by a quit that was granted, until the
    /// process ends ([`Shared::keep_jobs_out`]).
    jobs_out: Mutex<Option<locks::JobsHold>>,
    /// The host libraries the game and save status reads share
    /// ([`Shared::libraries`]).
    libraries: KeptLibraries,
}

impl Shared {
    /// The host library scan the status reads share: made after the
    /// service starts, anew once a job started or ended, else at most once
    /// per the image check's age. A page that polls the game status costs
    /// no scan between them; a library changed on the host shows that late.
    pub fn libraries(&self) -> &KeptLibraries {
        self.libraries.note(self.jobs.generation());
        &self.libraries
    }

    /// Ends the service after the answers in flight: `run` returns.
    pub fn request_stop(&self) {
        self.stop.send_replace(true);
    }

    /// Turns true when the service stops.
    pub fn stop_signal(&self) -> watch::Receiver<bool> {
        self.stop.subscribe()
    }

    /// Changes after each served request of any method but GET.
    pub fn touches(&self) -> watch::Receiver<u64> {
        self.touched.subscribe()
    }

    /// Counts a change made outside the routes into [`Shared::touches`].
    pub(crate) fn touch(&self) {
        self.touched.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// The TCP address bound now: loopback while LAN access is off, the LAN
    /// bind while it is on, None while no bind succeeded.
    pub fn tcp_addr(&self) -> Option<SocketAddr> {
        *self.tcp.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// True while the listener bound now is the LAN bind.
    pub fn lan_bound(&self) -> bool {
        self.lan_bound.load(Ordering::Relaxed)
    }

    /// Makes the TCP listener follow the config now (LAN access, port)
    /// instead of at its next look. A route that writes `web.lan` or
    /// `web.port` calls this; the unix socket and the local sessions are
    /// not touched.
    pub fn follow_config(&self) {
        self.follow.notify_one();
    }

    /// Keeps `hold` until the process ends: a job started from now on
    /// waits for the jobs lock and never begins, so the stop that follows
    /// cuts none in its middle. Released only with `Shared` itself.
    pub fn keep_jobs_out(&self, hold: locks::JobsHold) {
        *self.jobs_out.lock().unwrap_or_else(PoisonError::into_inner) = Some(hold);
    }

    fn set_tcp(&self, addr: Option<SocketAddr>, lan: bool) {
        self.lan_bound.store(lan, Ordering::Relaxed);
        *self.tcp.lock().unwrap_or_else(PoisonError::into_inner) = addr;
    }
}

/// The parts of a request the transport knows.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Transport {
    Socket,
    Tcp(Peer),
}

/// How long the open socket lock is waited for.
const SOCKET_LOCK_WAIT: Duration = Duration::from_secs(5);

/// How long a stop waits for connections in flight.
const STOP_GRACE: Duration = Duration::from_secs(5);

/// Header lines hyper parses at most. Past it hyper answers a bare 431
/// itself; up to it the service's own guard answers with its error body.
const PARSED_HEADERS_MAX: usize = 256;

/// `podstage serve`: binds, then serves until SIGTERM, SIGINT or a
/// request to stop. A second `serve` on the same socket refuses `busy`.
pub fn run(ctx: Ctx, opts: ServeOpts) -> Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let rt = runtime()?;
    // Taken before binding: a signal from then on ends the service
    // cleanly and removes its socket.
    let signals = rt.block_on(async {
        Ok::<_, io::Error>((
            signal(SignalKind::terminate())?,
            signal(SignalKind::interrupt())?,
        ))
    });
    let (mut term, mut int) =
        signals.map_err(|e| Error::new(Code::Internal, format!("cannot take signals: {e}")))?;
    let running = start(ctx, opts)?;
    let mut stopped = running.shared.stop.subscribe();
    rt.block_on(async {
        tokio::select! {
            _ = term.recv() => log::info!("SIGTERM: stopping"),
            _ = int.recv() => log::info!("SIGINT: stopping"),
            _ = stopped.wait_for(|s| *s) => log::info!("stop requested"),
        }
    });
    running.stop()
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Error::new(Code::Internal, format!("cannot start the runtime: {e}")))
}

/// Binds the socket and TCP (loopback, or the LAN bind when LAN access is
/// on) and serves on a thread of its own until [`Running::stop`]. A TCP
/// port in use refuses the start (`port_busy`). Installs no signal handler.
pub fn start(ctx: Ctx, opts: ServeOpts) -> Result<Running> {
    #[cfg(feature = "stand-ins")]
    let router = routes::table_with(&opts.stand_ins)?;
    #[cfg(not(feature = "stand-ins"))]
    let router = routes::table()?;
    let socket_path = ctx.paths.api_socket();
    let (unix, inode) = bind_socket(&socket_path)?;
    let over = Over {
        tcp: opts.tcp,
        lan: opts.lan,
        port: opts.port,
    };
    let bind = Bind::wanted(&ctx, over, None);
    let tcp = match bind_tcp(bind.addr) {
        Ok(tcp) => tcp,
        Err(e) => {
            remove_socket(&socket_path, inode);
            return Err(e);
        }
    };
    let tcp_addr = tcp.local_addr().ok();
    // Before the first request: an exited host login's lease ends with a
    // restart. Kept leases still gate, so a failure only warns.
    if let Err(e) = hostlogin::sweep_leases(&ctx) {
        log::warn!("host login leases not swept: {}", e.detail);
    }
    // Else a panel finds no mark of this build until the next `open`.
    if let Err(e) = desktop::refresh_marks(&ctx) {
        log::warn!("the tray's marks are not written: {}", e.detail);
    }
    let (stop, _) = watch::channel(false);
    let image_age = opts
        .companion
        .as_ref()
        .map_or(image::FACTS_AGE, |c| c.timing.image_check);
    let owner = opts
        .owner
        .unwrap_or_else(|| local::proc_owner(PathBuf::from("/proc")));
    let shared = Arc::new(Shared {
        jobs: Jobs::new(ctx.clone()),
        snapshot: Snapshot::new(opts.state, Arc::new(image::Cache::new(image_age))),
        files: Files::embedded(),
        hosts: Hosts::new(),
        discovery: Discovery::new(),
        local: Tickets::new(),
        sizes: SizeStore::default(),
        uid: rustix::process::getuid().as_raw(),
        packages: Packages::default(),
        downloads: Peers::new(opts.limits.downloads_per_peer),
        stops: StopLog::default(),
        companion: Arc::default(),
        touched: watch::channel(0).0,
        owner,
        router,
        limits: opts.limits,
        stop,
        tcp: Mutex::new(tcp_addr),
        lan_bound: AtomicBool::new(bind.lan),
        follow: Notify::new(),
        #[cfg(feature = "stand-ins")]
        request_looks: AtomicU64::new(0),
        checks: Arc::default(),
        jobs_out: Mutex::new(None),
        libraries: KeptLibraries::new(image_age),
        ctx,
    });
    if let Some(launcher) = &opts.launcher {
        let proc_root = opts.proc_root.as_deref().unwrap_or(Path::new("/proc"));
        unit::record_served(&shared.ctx, launcher, proc_root);
    }
    shared
        .discovery
        .set(tcp_addr.filter(|_| bind.lan).map(|a| a.port()));
    let beside = side::Beside {
        discovery: opts.discovery,
        tray: opts.tray,
        companion: opts.companion,
    };
    let rt = runtime()?;
    let serving = shared.clone();
    let thread = std::thread::Builder::new()
        .name("podstage-serve".to_owned())
        .spawn(move || {
            let first = Bound {
                listener: tcp,
                bind: Bind {
                    addr: tcp_addr.unwrap_or(bind.addr),
                    lan: bind.lan,
                },
            };
            rt.block_on(serve(serving, unix, first, over, beside));
            rt.shutdown_timeout(STOP_GRACE);
        });
    let thread = match thread {
        Ok(t) => t,
        Err(e) => {
            remove_socket(&socket_path, inode);
            return Err(Error::new(
                Code::Internal,
                format!("cannot start the service thread: {e}"),
            ));
        }
    };
    log::info!("serving on {}", socket_path.display());
    if let Some(addr) = tcp_addr {
        log_bind(addr, bind.lan);
    }
    Ok(Running {
        shared,
        thread: Some(thread),
        socket: socket_path,
        inode,
    })
}

/// A started service.
pub struct Running {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    socket: PathBuf,
    inode: (u64, u64),
}

impl Running {
    /// The TCP address bound now ([`Shared::tcp_addr`]).
    pub fn tcp_addr(&self) -> Option<SocketAddr> {
        self.shared.tcp_addr()
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    pub fn jobs(&self) -> &Jobs {
        &self.shared.jobs
    }

    /// What every handler shares.
    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// Stops accepting, lets the answers in flight finish (bounded), and
    /// removes the socket file if it is still this service's.
    pub fn stop(mut self) -> Result<()> {
        self.halt()
    }

    fn halt(&mut self) -> Result<()> {
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        self.shared.request_stop();
        let joined = thread.join();
        remove_socket(&self.socket, self.inode);
        for line in self.shared.jobs.abandoned() {
            log::warn!("{line}");
        }
        joined.map_err(|_| Error::new(Code::Internal, "the service thread panicked"))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Err(e) = self.halt() {
            log::error!("stopping the service: {}", e.detail);
        }
    }
}

async fn serve(
    shared: Arc<Shared>,
    unix: StdUnixListener,
    tcp: Bound,
    over: Over,
    beside: side::Beside,
) {
    let mut loops = Vec::new();
    match UnixListener::from_std(unix) {
        Ok(l) => loops.push(tokio::spawn(accept_loop(shared.clone(), Listener::Unix(l)))),
        Err(e) => log::error!("the socket listener: {e}"),
    }
    loops.push(tokio::spawn(tcp_loop(shared.clone(), tcp, over)));
    let beside = side::spawn(&shared, beside);
    for l in loops {
        let _ = l.await;
    }
    for t in beside {
        let _ = tokio::time::timeout(STOP_GRACE, t).await;
    }
}

enum Listener {
    Unix(UnixListener),
    Tcp(TcpListener),
}

/// Accepts while the service runs; each connection holds one of the
/// listener's slots until it ends. Returns once every connection ended
/// after the stop, or after [`STOP_GRACE`].
async fn accept_loop(shared: Arc<Shared>, listener: Listener) {
    let max = shared.limits.connections_max;
    let slots = Arc::new(Semaphore::new(max));
    accept_on(&shared, &listener, &slots, None).await;
    let all = u32::try_from(max).unwrap_or(u32::MAX);
    let _ = tokio::time::timeout(STOP_GRACE, slots.acquire_many(all)).await;
}

/// Accepts on `listener` until the stop, each connection holding one of
/// `slots` until it ends, a TCP one also what `admission` gives it.
async fn accept_on(
    shared: &Arc<Shared>,
    listener: &Listener,
    slots: &Arc<Semaphore>,
    admission: Option<&Admission>,
) {
    let mut stop = shared.stop.subscribe();
    loop {
        let permit = tokio::select! {
            p = slots.clone().acquire_owned() => match p {
                Ok(p) => p,
                Err(_) => break,
            },
            _ = stop.wait_for(|s| *s) => break,
        };
        let accepted = tokio::select! {
            a = accept(listener) => a,
            _ = stop.wait_for(|s| *s) => break,
        };
        match accepted {
            Ok(Accepted::Unix(stream)) => {
                tokio::spawn(connection(
                    shared.clone(),
                    stream,
                    Transport::Socket,
                    permit,
                ));
            }
            Ok(Accepted::Tcp(stream, peer)) => {
                let addr = local::canonical(peer).ip();
                let place = match admission.map(|a| a.admit(addr)) {
                    Some(None) => {
                        log::debug!("{addr} past connections_per_peer or the LAN share: closed");
                        continue;
                    }
                    Some(place) => place,
                    None => None,
                };
                let _ = stream.set_nodelay(true);
                let local = stream.local_addr().ok();
                let shared = shared.clone();
                tokio::spawn(async move {
                    let peer = tcp_peer(&shared, peer, local).await;
                    connection(shared, stream, Transport::Tcp(peer), permit).await;
                    drop(place);
                });
            }
            Err(e) => {
                // Out of file descriptors and the like: wait, not spin.
                log::warn!("accept: {e}");
                drop(permit);
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

/// The facts of a TCP connection, once, at its accept: the owner of the
/// peer's socket is looked up (on the blocking pool) only when both ends
/// are loopback; for any other peer it stays unread, which is not the user.
async fn tcp_peer(shared: &Arc<Shared>, peer: SocketAddr, local: Option<SocketAddr>) -> Peer {
    let mut facts = Peer {
        addr: local::canonical(peer),
        local: local.map(local::canonical),
        owner: None,
    };
    if let (true, Some(at)) = (facts.loopback(), facts.local) {
        let lookup = shared.owner.clone();
        let addr = facts.addr;
        facts.owner = tokio::task::spawn_blocking(move || lookup(addr, at))
            .await
            .ok()
            .flatten();
    }
    facts
}

enum Accepted {
    Unix(tokio::net::UnixStream),
    Tcp(tokio::net::TcpStream, SocketAddr),
}

async fn accept(listener: &Listener) -> io::Result<Accepted> {
    match listener {
        Listener::Unix(l) => l.accept().await.map(|(s, _)| Accepted::Unix(s)),
        Listener::Tcp(l) => l.accept().await.map(|(s, peer)| Accepted::Tcp(s, peer)),
    }
}

async fn connection<S>(
    shared: Arc<Shared>,
    stream: S,
    transport: Transport,
    permit: tokio::sync::OwnedSemaphorePermit,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let timeout = shared.limits.socket_timeout;
    let mut stop = shared.stop.subscribe();
    let io = TokioIo::new(deadline::WriteDeadline::new(stream, timeout));
    let serving = shared.clone();
    let service = service_fn(move |req| {
        let shared = serving.clone();
        async move { Ok::<_, std::convert::Infallible>(pipeline::answer(shared, transport, req).await) }
    });
    let conn = http1::Builder::new()
        .keep_alive(false)
        .max_headers(PARSED_HEADERS_MAX)
        .timer(TokioTimer::new())
        .header_read_timeout(timeout)
        .serve_connection(io, service);
    let mut conn = std::pin::pin!(conn);
    let ended = tokio::select! {
        r = conn.as_mut() => Some(r),
        _ = stop.wait_for(|s| *s) => None,
    };
    let ended = match ended {
        Some(r) => r,
        None => {
            conn.as_mut().graceful_shutdown();
            tokio::time::timeout(STOP_GRACE, conn)
                .await
                .unwrap_or(Ok(()))
        }
    };
    if let Err(e) = ended {
        log::debug!("connection ended: {e}");
    }
    drop(permit);
}
