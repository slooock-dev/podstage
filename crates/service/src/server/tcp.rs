//! The TCP listener: where it is bound and how it follows the config.
//! Loopback while LAN access is off, the LAN bind while it is on; a
//! switch rebinds without touching the unix socket or the local sessions.

use std::io;
use std::net::{self, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use podstage_core::config;
use podstage_core::error::{Error, Result};
use podstage_core::run::Ctx;
use podstage_proto::Code;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

use super::peers::Admission;
use super::{Listener, STOP_GRACE, Shared, accept_on};

/// How often the TCP listener looks whether the config changed (a CLI
/// wrote it): a changed revision rebinds when LAN access or the port
/// changed. One small file read; nothing else runs.
const FOLLOW_S: u64 = 2;

/// What [`ServeOpts`](super::ServeOpts) puts in place of `[web]`.
#[derive(Debug, Clone, Copy)]
pub(super) struct Over {
    pub(super) tcp: Option<SocketAddr>,
    pub(super) lan: Option<bool>,
    pub(super) port: Option<u16>,
}

/// Where TCP is bound: the address, and whether it is the LAN bind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Bind {
    pub(super) addr: SocketAddr,
    pub(super) lan: bool,
}

impl Bind {
    /// The bind the config asks for, `over` in its place: with LAN access
    /// on, `over.tcp` or `0.0.0.0:<port>`; otherwise `127.0.0.1` at that
    /// port. A port 0
    /// stays the port bound before (`kept`), so a switch keeps the address
    /// a browser holds. A config that does not load is LAN access off at
    /// the default port, `over.lan` (`serve --bind lan`) included, with a
    /// log line: the loopback listener still serves the local session, and
    /// `state` names the error. Read as on, a broken config would open the
    /// LAN at the default port on every interface, for every instance.
    pub(super) fn wanted(ctx: &Ctx, over: Over, kept: Option<u16>) -> Bind {
        let (web, loads) = match config::load(ctx) {
            Ok(cfg) => (cfg.web, true),
            Err(e) => {
                log::warn!("no LAN listener, the config does not load: {}", e.detail);
                (config::WebConfig::default(), false)
            }
        };
        let lan = loads && over.lan.unwrap_or(web.lan == Some(true));
        let port = over.port.unwrap_or(web.port);
        let mut addr = match (lan, over.tcp) {
            (true, Some(tcp)) => tcp,
            (true, None) => SocketAddr::from(([0, 0, 0, 0], port)),
            (false, tcp) => SocketAddr::from(([127, 0, 0, 1], tcp.map_or(port, |a| a.port()))),
        };
        if addr.port() == 0
            && let Some(port) = kept
        {
            addr.set_port(port);
        }
        Bind { addr, lan }
    }
}

/// The TCP listener on `addr`. A port in use is `port_busy`.
pub(super) fn bind_tcp(addr: SocketAddr) -> Result<net::TcpListener> {
    let listener = net::TcpListener::bind(addr).map_err(|e| {
        if e.kind() == io::ErrorKind::AddrInUse {
            Error::new(
                Code::PortBusy,
                format!("TCP port {} is in use", addr.port()),
            )
            .with("port", addr.port())
            .with("proto", "tcp")
        } else {
            Error::new(Code::Internal, format!("cannot listen on {addr}: {e}"))
        }
    })?;
    listener
        .set_nonblocking(true)
        .map_err(|e| Error::new(Code::Internal, format!("cannot set up {addr}: {e}")))?;
    Ok(listener)
}

/// The TCP listener and where it is bound.
pub(super) struct Bound {
    pub(super) listener: net::TcpListener,
    pub(super) bind: Bind,
}

/// Serves TCP on `first`, then on each bind the config asks for: LAN
/// access or the port changed, seen at [`Shared::follow_config`] or at a
/// look at the config's revision every [`FOLLOW_S`]. A rebind closes the
/// old listener first (the two would share the port), then binds the new
/// one; the connections in flight keep their slots, which this listener
/// keeps across binds. A LAN bind that fails falls back to loopback at the
/// new port, and that to the bind served before ([`rebind`]), so a port
/// another program holds keeps the web UI where it was; while the config
/// wants loopback, the bind served before comes back on loopback only.
/// Each failure is one log line.
///
/// While a fallback serves, the bind differs from the one the config asks
/// for, so every change of the config's revision, of any key, closes the
/// listener and tries the wanted bind again: that is the only retry. Each
/// try leaves a gap in which another local program can take the port; the
/// fallback to the bind served before covers the loss, unless the gap cost
/// that port too, and then no TCP listener serves until the next change.
/// Returns once every connection ended after the stop, or after
/// [`STOP_GRACE`].
pub(super) async fn tcp_loop(shared: Arc<Shared>, first: Bound, over: Over) {
    let max = shared.limits.connections_max;
    let slots = Arc::new(Semaphore::new(max));
    let admission = Admission::new(&shared.limits);
    let mut stop = shared.stop.subscribe();
    let mut bind_now = Some(first.bind);
    let mut current = Some(first);
    let mut revision = revision_of(&shared).await;
    loop {
        let serving = async {
            match current.take().map(|b| TcpListener::from_std(b.listener)) {
                Some(Ok(l)) => {
                    accept_on(&shared, &Listener::Tcp(l), &slots, Some(&admission)).await
                }
                Some(Err(e)) => {
                    log::error!("the TCP listener: {e}");
                    std::future::pending().await
                }
                None => std::future::pending().await,
            }
        };
        let bound = shared.tcp_addr();
        let kept = bound.map(|a| a.port());
        let wanted = async {
            let mut tick = tokio::time::interval(Duration::from_secs(FOLLOW_S));
            tick.tick().await;
            loop {
                let nudged = tokio::select! {
                    _ = shared.follow.notified() => true,
                    _ = tick.tick() => false,
                };
                let now = revision_of(&shared).await;
                if !nudged && now == revision {
                    continue;
                }
                revision = now;
                let want = want_bind(&shared, over, kept).await;
                if Some(want) != bind_now {
                    return want;
                }
            }
        };
        let want = tokio::select! {
            _ = serving => break,
            _ = stop.wait_for(|s| *s) => break,
            want = wanted => want,
        };
        // `serving` is dropped: the old listener is closed here.
        current = rebind(&shared, want, kept, bind_now);
        bind_now = current.as_ref().map(|b| b.bind);
    }
    let all = u32::try_from(max).unwrap_or(u32::MAX);
    let _ = tokio::time::timeout(STOP_GRACE, slots.acquire_many(all)).await;
}

/// The config's revision, read on the blocking pool.
async fn revision_of(shared: &Arc<Shared>) -> u64 {
    let s = shared.clone();
    tokio::task::spawn_blocking(move || config::revision(&s.ctx))
        .await
        .unwrap_or(u64::MAX)
}

/// [`Bind::wanted`], read on the blocking pool.
async fn want_bind(shared: &Arc<Shared>, over: Over, kept: Option<u16>) -> Bind {
    let s = shared.clone();
    let loopback = Bind {
        addr: SocketAddr::from(([127, 0, 0, 1], kept.unwrap_or(0))),
        lan: false,
    };
    tokio::task::spawn_blocking(move || Bind::wanted(&s.ctx, over, kept))
        .await
        .unwrap_or(loopback)
}

/// Binds `want`; when that fails, the fallbacks of [`tries`]: a port
/// change to a port another program holds keeps the address a browser and
/// the tray hold, with a warn line, and never opens the LAN while the
/// config wants loopback. Tells the address to [`Shared::tcp_addr`] and
/// the mDNS record (a port only for the LAN bind). None, and no listener,
/// only when every try failed.
fn rebind(shared: &Shared, want: Bind, kept: Option<u16>, served: Option<Bind>) -> Option<Bound> {
    for (i, bind) in tries(want, kept, served).into_iter().enumerate() {
        if i > 0 {
            log::warn!("TCP falls back to {}", bind.addr);
        }
        match bind_tcp(bind.addr) {
            Ok(listener) => {
                let addr = listener.local_addr().ok();
                shared.set_tcp(addr, bind.lan);
                shared
                    .discovery
                    .set(addr.filter(|_| bind.lan).map(|a| a.port()));
                if let Some(addr) = addr {
                    log_bind(addr, bind.lan);
                }
                let bind = Bind {
                    addr: addr.unwrap_or(bind.addr),
                    lan: bind.lan,
                };
                return Some(Bound { listener, bind });
            }
            Err(e) => log::warn!("cannot bind TCP: {}", e.detail),
        }
    }
    shared.set_tcp(None, false);
    shared.discovery.set(None);
    None
}

/// The binds [`rebind`] tries, in order: `want`, loopback at its port for
/// a LAN want, then `served`. A fallback never widens the exposure: while
/// `want` is loopback, a served LAN bind comes back as `127.0.0.1` at its
/// port. Without that a config that does not load, or LAN access switched
/// off at a port another program holds, would open the LAN bind again and
/// publish the mDNS record, with one warn line only.
fn tries(want: Bind, kept: Option<u16>, served: Option<Bind>) -> Vec<Bind> {
    let mut tries = vec![want];
    if want.lan {
        let port = if want.addr.port() == 0 {
            kept.unwrap_or(0)
        } else {
            want.addr.port()
        };
        tries.push(Bind {
            addr: SocketAddr::from(([127, 0, 0, 1], port)),
            lan: false,
        });
    }
    let fallback = served.map(|served| {
        if want.lan || !served.lan {
            served
        } else {
            Bind {
                addr: SocketAddr::from(([127, 0, 0, 1], served.addr.port())),
                lan: false,
            }
        }
    });
    if let Some(fallback) = fallback.filter(|f| !tries.contains(f)) {
        tries.push(fallback);
    }
    tries
}

pub(super) fn log_bind(addr: SocketAddr, lan: bool) {
    if lan {
        log::info!("serving the LAN on {addr}");
    } else {
        log::info!("serving the local web session on {addr}");
    }
}

#[cfg(test)]
mod tests {
    use podstage_testkit::{World, covers};

    use super::*;

    const NONE: Over = Over {
        tcp: None,
        lan: None,
        port: None,
    };

    #[test]
    fn test_the_bind_follows_the_config_without_an_override() {
        covers!("F-API-01", "F-SVC-05");
        let world = World::new();
        let bind = |over: Over| Bind::wanted(&world.ctx(), over, None);
        world.config("schema = 1\n\n[web]\nlan = true\nport = 48500\n");
        assert_eq!(
            bind(NONE),
            Bind {
                addr: SocketAddr::from(([0, 0, 0, 0], 48500)),
                lan: true
            }
        );
        world.config("schema = 1\n\n[web]\nlan = false\nport = 48500\n");
        assert_eq!(
            bind(NONE),
            Bind {
                addr: SocketAddr::from(([127, 0, 0, 1], 48500)),
                lan: false
            }
        );
        // An override with another address wins over LAN on and its port.
        world.config("schema = 1\n\n[web]\nlan = true\nport = 48500\n");
        let tcp = SocketAddr::from(([192, 0, 2, 7], 48600));
        let over = Over {
            tcp: Some(tcp),
            ..NONE
        };
        assert_eq!(
            bind(over),
            Bind {
                addr: tcp,
                lan: true
            }
        );
    }

    /// The kernel's pick stays over a switch: a browser holds that address.
    #[test]
    fn test_a_port_the_kernel_picked_is_kept() {
        covers!("F-SVC-02", "F-SVC-05");
        let world = World::new();
        let over = Over {
            tcp: Some(SocketAddr::from(([0, 0, 0, 0], 0))),
            ..NONE
        };
        for (lan, ip) in [(true, [0, 0, 0, 0]), (false, [127, 0, 0, 1])] {
            world.config(&format!("schema = 1\n\n[web]\nlan = {lan}\n"));
            let addr = |kept| Bind::wanted(&world.ctx(), over, kept).addr;
            assert_eq!(addr(Some(48700)), SocketAddr::from((ip, 48700)));
            assert_eq!(addr(None), SocketAddr::from((ip, 0)));
        }
    }

    /// The fallback never widens the exposure: while the config wants
    /// loopback, a served LAN bind comes back as loopback at its port. This
    /// is the state a port taken between the patch's probe and the rebind
    /// leaves (wanted loopback bind taken, LAN bind served), and the state
    /// of the two ways the listener tests take.
    #[test]
    fn test_a_loopback_want_never_falls_back_to_the_lan() {
        covers!("F-SVC-02", "F-SVC-05");
        let at = |ip: [u8; 4], port: u16, lan: bool| Bind {
            addr: SocketAddr::from((ip, port)),
            lan,
        };
        let want = at([127, 0, 0, 1], 48601, false);
        assert_eq!(
            tries(want, Some(48600), Some(at([0, 0, 0, 0], 48600, true))),
            [want, at([127, 0, 0, 1], 48600, false)]
        );
        // The served bind on one LAN address, the loopback port taken: no
        // second try, no LAN.
        let want = at([127, 0, 0, 1], 48600, false);
        assert_eq!(
            tries(want, Some(48600), Some(at([192, 0, 2, 7], 48600, true))),
            [want]
        );
        // A LAN want may fall back to the LAN bind served before.
        let want = at([0, 0, 0, 0], 48601, true);
        assert_eq!(
            tries(want, Some(48600), Some(at([0, 0, 0, 0], 48600, true))),
            [
                want,
                at([127, 0, 0, 1], 48601, false),
                at([0, 0, 0, 0], 48600, true)
            ]
        );
        // A loopback bind served before stays a fallback of either want.
        let served = at([127, 0, 0, 1], 48600, false);
        let want = at([127, 0, 0, 1], 48601, false);
        assert_eq!(tries(want, Some(48600), Some(served)), [want, served]);
    }
}
