//! The records' state against avahi: what stands, and what each wanted
//! record and each signal does to it, by the table of the module. The two
//! records live in groups of their own: a collision or a failure of one
//! leaves the other as it is.

use std::ffi::OsString;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use zbus::Connection;

use super::avahi::{Live, Record, alternative, free, publish};
use super::{SERVER_RUNNING, STATE_COLLISION, STATE_FAILURE, Want, base_name};

pub(super) struct Publisher {
    pub(super) conn: Connection,
    /// The node name that names the `_podstage._tcp` record; None reads
    /// the system's.
    node: Option<OsString>,
    up: Arc<AtomicBool>,
    head_up: Arc<AtomicBool>,
    live: Option<Live>,
    head: Option<Live>,
    /// The unique name of the peer that made the live groups: avahi as the
    /// bus knows it. None while no group was made, and once avahi left.
    pub(super) owner: Option<String>,
}

impl Publisher {
    pub(super) fn new(
        conn: Connection,
        node: Option<OsString>,
        up: Arc<AtomicBool>,
        head_up: Arc<AtomicBool>,
    ) -> Publisher {
        Publisher {
            conn,
            node,
            up,
            head_up,
            live: None,
            head: None,
            owner: None,
        }
    }

    fn set_up(&self) {
        self.up.store(self.live.is_some(), Ordering::Release);
        self.head_up.store(self.head.is_some(), Ordering::Release);
    }

    /// Gives both live records back to avahi.
    async fn withdraw(&mut self) {
        for old in [self.live.take(), self.head.take()].into_iter().flatten() {
            free(&self.conn, &old.group).await;
        }
    }

    /// Brings both records to what is wanted.
    pub(super) async fn reconcile(&mut self, want: &Want) {
        let base = base_name(self.node.as_deref());
        let wanted = want.lan.map(|port| (base, port, Vec::new()));
        reconcile_one(
            &self.conn,
            &mut self.live,
            &mut self.owner,
            Record::Podstage,
            wanted,
        )
        .await;
        let addresses = &want.head_addresses;
        let wanted = want.head.clone().map(|(b, p)| (b, p, addresses.clone()));
        reconcile_one(
            &self.conn,
            &mut self.head,
            &mut self.owner,
            Record::Head,
            wanted,
        )
        .await;
        self.set_up();
    }

    /// The bus connection ended: its groups left with it (avahi frees the
    /// groups of a peer that disconnects), so nothing is called.
    pub(super) fn lost(&mut self) {
        self.live = None;
        self.head = None;
        self.owner = None;
        self.set_up();
    }

    /// `NameOwnerChanged` of avahi's bus name, by the table of the module.
    pub(super) async fn avahi_owner(&mut self, old: &str, new: &str, want: &Want) {
        let remembered = |o: &Option<String>, name: &str| o.as_deref() == Some(name);
        let standing = self.live.is_some() || self.head.is_some();
        if new.is_empty() {
            if remembered(&self.owner, old) {
                self.live = None;
                self.head = None;
                self.owner = None;
                self.set_up();
            }
        } else if standing && remembered(&self.owner, new) {
            // The peer that made the groups: its groups stand.
        } else {
            self.withdraw().await;
            self.reconcile(want).await;
        }
    }

    /// `StateChanged` of avahi's server: its groups are gone while it is
    /// not RUNNING.
    pub(super) async fn server_state(&mut self, state: i32, want: &Want) {
        if state == SERVER_RUNNING {
            self.reconcile(want).await;
        } else {
            self.withdraw().await;
            self.set_up();
        }
    }

    /// `StateChanged` of an entry group.
    pub(super) async fn group_state(&mut self, path: &str, state: i32) {
        let ours = |l: &Option<Live>| l.as_ref().is_some_and(|l| l.group.as_str() == path);
        let slot = if ours(&self.live) {
            &mut self.live
        } else if ours(&self.head) {
            &mut self.head
        } else {
            return;
        };
        let Some(live) = slot.as_ref() else {
            return;
        };
        match state {
            STATE_COLLISION => {
                let (base, port, taken) = (live.base.clone(), live.port, live.name.clone());
                let (record, addresses) = (live.record, live.addresses.clone());
                if let Some(old) = slot.take() {
                    free(&self.conn, &old.group).await;
                }
                match alternative(&self.conn, &taken).await {
                    Ok(next) => {
                        log::info!("mDNS name {taken} is taken on the LAN, trying {next}");
                        let owner = &mut self.owner;
                        let at = &addresses;
                        *slot = publish(&self.conn, record, &base, &next, port, at, owner).await;
                    }
                    Err(e) => log::info!("no mDNS record, avahi gives no alternative name: {e}"),
                }
            }
            STATE_FAILURE => {
                log::info!("the mDNS record failed in avahi, it is withdrawn");
                if let Some(old) = slot.take() {
                    free(&self.conn, &old.group).await;
                }
            }
            _ => {}
        }
        self.set_up();
    }
}

/// A record as wanted: its base name, port and the IPv4 addresses by
/// interface index its host resolves to (none: avahi's host name).
type Wanted = (String, u16, Vec<(i32, Ipv4Addr)>);

/// One record to `wanted` (or none): kept when it stands as wanted, else
/// withdrawn and published anew.
async fn reconcile_one(
    conn: &Connection,
    slot: &mut Option<Live>,
    owner: &mut Option<String>,
    record: Record,
    wanted: Option<Wanted>,
) {
    let keep = matches!((&*slot, &wanted),
        (Some(l), Some((b, p, a))) if l.port == *p && l.base == *b && l.addresses == *a);
    if keep {
        return;
    }
    if let Some(old) = slot.take() {
        free(conn, &old.group).await;
    }
    if let Some((base, port, addresses)) = wanted {
        *slot = publish(conn, record, &base, &base, port, &addresses, owner).await;
    }
}
