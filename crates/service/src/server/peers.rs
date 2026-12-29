//! The TCP connections each peer address holds open, at most
//! `connections_per_peer`, and the share of the listener's slots the peers
//! that are not loopback hold together, at most `connections_max` less
//! `loopback_slots`. A place is taken at the accept and given back when
//! its connection ends; past either bound the connection is closed at
//! once, without an answer (a log line at debug level only: a peer that
//! floods would flood the log too). So one address cannot take every slot
//! of the listener, and LAN peers together leave the loopback share free:
//! the host's own web session finds a slot while slow LAN downloads hold
//! the rest. Addresses count canonical: an IPv4-mapped IPv6 address is its
//! IPv4 address (`local::canonical`).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::Limits;

/// What one TCP listener admits besides its slots.
pub(super) struct Admission {
    peers: Arc<Peers>,
    lan: Arc<Semaphore>,
}

/// What an admitted connection holds until it ends.
pub(super) struct Admitted {
    _place: Place,
    _lan: Option<OwnedSemaphorePermit>,
}

impl Admission {
    pub(super) fn new(limits: &Limits) -> Admission {
        let lan = limits.connections_max.saturating_sub(limits.loopback_slots);
        Admission {
            peers: Peers::new(limits.connections_per_peer),
            lan: Arc::new(Semaphore::new(lan)),
        }
    }

    /// A connection of `addr` (canonical); None past its address's cap or,
    /// for a peer that is not loopback, past the LAN share.
    pub(super) fn admit(&self, addr: IpAddr) -> Option<Admitted> {
        let lan = if addr.is_loopback() {
            None
        } else {
            Some(self.lan.clone().try_acquire_owned().ok()?)
        };
        Some(Admitted {
            _place: self.peers.take(addr)?,
            _lan: lan,
        })
    }
}

/// The open connections, or other holds such as downloads, per peer
/// address.
pub(crate) struct Peers {
    max: usize,
    open: Mutex<HashMap<IpAddr, usize>>,
}

/// One connection's place; given back on drop.
pub(crate) struct Place {
    peers: Arc<Peers>,
    addr: IpAddr,
}

impl Peers {
    pub(crate) fn new(max: usize) -> Arc<Peers> {
        Arc::new(Peers {
            max,
            open: Mutex::new(HashMap::new()),
        })
    }

    fn open(&self) -> MutexGuard<'_, HashMap<IpAddr, usize>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A place for `addr`; None while it holds `max`.
    pub(crate) fn take(self: &Arc<Self>, addr: IpAddr) -> Option<Place> {
        let mut open = self.open();
        let n = open.get(&addr).copied().unwrap_or(0);
        if n >= self.max {
            return None;
        }
        open.insert(addr, n + 1);
        Some(Place {
            peers: self.clone(),
            addr,
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut open = self.peers.open();
        match open.get(&self.addr).copied() {
            Some(n) if n > 1 => {
                open.insert(self.addr, n - 1);
            }
            _ => {
                open.remove(&self.addr);
            }
        }
    }
}
