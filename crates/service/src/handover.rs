//! The part of a handover (`podstage_core::auth::handover`) that lives in
//! memory: at the new host the search, the request it asked another podstage
//! with and the list it got; at the old host what an allowed request may still
//! bring, once. A restart ends both.
//!
//! The new host talks to the other one from the calls of its own routes
//! only: no task polls, nothing searches by itself. It speaks TLS alone, to
//! the certificate the other host showed at the first contact. Nothing
//! vouches for that one: the check number tells one request from another,
//! and who stands between both at that moment can pass it on.
//!
//! Every answer of the other host is untrusted: lengths and numbers are
//! bounded (`ops::handover::checked`), a refusal is mapped to a code of this
//! host, and its words go nowhere.

use std::net::{IpAddr, SocketAddrV4};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use podstage_client::Fingerprint;
use podstage_client::{Client, ClientError, Transport, discover, normalize_host};
use podstage_core::auth::handover::Giving;
use podstage_core::config;
use podstage_core::ops::handover::{self as ops, Pick};
use podstage_core::run::{Caller, Ctx};
use podstage_proto::api::{
    AccessAsk, AccessCancel, AccessPoll, AccessState, AccessTicket, DeviceRight, HandedDevice,
    Handover, HandoverCode, HandoverCodes, HandoverHost, HandoverState,
};
use podstage_proto::{Code, DeviceId};

use crate::guards;
use crate::routes::{Refusal, invalid};
use crate::server::Shared;

/// The life of a handover in memory, on either side.
const LIFE: Duration = Duration::from_secs(600);

/// How long one call to the other podstage may take.
const CALL: Duration = Duration::from_secs(5);

/// How long a host the search found has to say its name.
const NAME: Duration = Duration::from_secs(2);

/// The time between two sweeps of the stored invites and offers.
const SWEEP_EVERY: Duration = Duration::from_secs(60);

/// The most a request id and a poll secret of another podstage may have.
const TICKET_MAX: usize = 128;

#[derive(Default)]
pub struct Handovers {
    /// Where the own browse of a search asks; None: `avahi-browse` alone.
    mdns: Option<SocketAddrV4>,
    /// Held while a search runs.
    searching: Mutex<()>,
    found: Mutex<Found>,
    /// Held while a call to the other podstage runs, so one runs at a time.
    talking: Mutex<()>,
    taking: Mutex<Option<Taking>>,
    giving: Mutex<Option<(Giving, Instant)>>,
    swept: Mutex<Option<Instant>>,
}

/// What the last search found.
#[derive(Default)]
struct Found {
    searches: u64,
    hosts: Vec<HandoverHost>,
}

/// The handover this host asked for.
#[derive(Clone)]
struct Taking {
    /// Pinned to the certificate of the first contact.
    client: Client,
    cert: [u8; 32],
    host: String,
    address: String,
    ticket: AccessTicket,
    /// The device that asked for it; None for the local caller.
    by: Option<DeviceId>,
    until: Instant,
    stage: Stage,
}

#[derive(Clone)]
enum Stage {
    Waiting,
    Listed(Vec<HandedDevice>),
    Denied,
    Expired,
}

impl Taking {
    /// It takes the one place: it waits, or its list is there.
    fn runs(&self, now: Instant) -> bool {
        now < self.until && matches!(self.stage, Stage::Waiting | Stage::Listed(_))
    }

    /// Whose rights the devices get their own from: the local caller hands
    /// the right to manage on only where it asked as well. A device that
    /// asked, or that takes over, makes devices that play.
    fn granter(&self, caller: &Caller) -> Caller {
        match (caller, &self.by) {
            (Caller::Local, Some(device)) => Caller::Device(device.clone()),
            _ => caller.clone(),
        }
    }

    fn shown(&self, caller: &Caller) -> Handover {
        let granter = self.granter(caller);
        let (state, check, devices) = match &self.stage {
            Stage::Waiting => (HandoverState::Waiting, Some(self.ticket.check), None),
            Stage::Listed(list) => {
                let mut list = list.clone();
                if granter != Caller::Local {
                    for d in &mut list {
                        d.right = DeviceRight::Play;
                    }
                }
                (HandoverState::Listed, None, Some(list))
            }
            Stage::Denied => (HandoverState::Denied, None, None),
            Stage::Expired => (HandoverState::Expired, None, None),
        };
        Handover {
            state,
            host: Some(self.host.clone()),
            address: Some(self.address.clone()),
            check,
            devices,
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The lock of the calls to the other podstage, None while one runs.
fn free(m: &Mutex<()>) -> Option<MutexGuard<'_, ()>> {
    match m.try_lock() {
        Ok(held) => Some(held),
        Err(TryLockError::Poisoned(held)) => Some(held.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

fn nothing() -> Handover {
    Handover {
        state: HandoverState::None,
        host: None,
        address: None,
        check: None,
        devices: None,
    }
}

impl Handovers {
    pub fn new(mdns: Option<SocketAddrV4>) -> Handovers {
        Handovers {
            mdns,
            ..Handovers::default()
        }
    }

    // The old host.

    /// Remembers what an allowed request may still bring; it takes the place
    /// of an earlier one.
    pub fn give(&self, ctx: &Ctx, giving: Giving) {
        *lock(&self.giving) = Some((giving, ctx.clock.monotonic() + LIFE));
    }

    /// Keeps the codes `sent` from `address`, for the request it was allowed:
    /// once, or whoever asked could go on filling the devices' offers. A
    /// refused set does not count.
    pub fn accept(
        &self,
        ctx: &Ctx,
        address: &str,
        sent: &HandoverCodes,
    ) -> podstage_core::error::Result<()> {
        let mut held = lock(&self.giving);
        match &*held {
            Some((giving, until))
                if ctx.clock.monotonic() < *until && giving.proven(&sent.id, &sent.poll) =>
            {
                ops::accept(ctx, giving, address, sent)?;
            }
            _ => return Err(ops::unknown()),
        }
        *held = None;
        Ok(())
    }

    /// The other podstage gave its request up.
    pub fn forget(&self, request: &str, poll: &str) {
        let mut held = lock(&self.giving);
        if held.as_ref().is_some_and(|(g, _)| g.proven(request, poll)) {
            *held = None;
        }
    }

    /// Drops the invites and offers past their end, at most once a minute:
    /// the codes in the offers are readable, so none outlives its end.
    pub fn sweep(&self, ctx: &Ctx) {
        let now = ctx.clock.monotonic();
        let mut last = lock(&self.swept);
        if last.is_some_and(|at| now.saturating_duration_since(at) < SWEEP_EVERY) {
            return;
        }
        *last = Some(now);
        if let Err(e) = ops::sweep(ctx) {
            log::warn!("handovers past their end are not dropped: {}", e.detail);
        }
    }

    // The new host.

    /// The other podstages on the network, the first eight that answer: an
    /// announcement nobody answers takes no place. Anybody can announce one
    /// that does, so a host found is a stranger until its owner allowed the
    /// request. Callers that come while a search runs share its answer.
    pub fn search(&self, shared: &Shared) -> Vec<HandoverHost> {
        let before = lock(&self.found).searches;
        let _one = lock(&self.searching);
        {
            let found = lock(&self.found);
            if found.searches != before {
                return found.hosts.clone();
            }
        }
        let own = Own::of(shared);
        let seen = discover::find(shared.ctx.run.as_ref(), self.mdns);
        let hosts: Vec<HandoverHost> = std::thread::scope(|s| {
            let asked: Vec<_> = seen
                .into_iter()
                .filter(|f| !own.at(f.address.into(), f.port))
                .map(|f| {
                    let own = &own;
                    s.spawn(move || named(own, &format!("{}:{}", f.address, f.port)))
                })
                .collect();
            asked
                .into_iter()
                .filter_map(|t| t.join().ok().flatten())
                .take(discover::HOSTS_MAX)
                .collect()
        });
        let mut found = lock(&self.found);
        found.searches += 1;
        found.hosts.clone_from(&hosts);
        hosts
    }

    /// Asks the podstage at `address` for its devices.
    pub fn start(
        &self,
        shared: &Shared,
        caller: &Caller,
        address: &str,
    ) -> Result<Handover, Refusal> {
        let ctx = &shared.ctx;
        let base = normalize_host(address).map_err(|_| invalid("address", "no host address"))?;
        let address = base.trim_start_matches("http://").to_owned();
        let by = match caller {
            Caller::Local => None,
            Caller::Device(id) => {
                let found = lock(&self.found);
                if !found.hosts.iter().any(|h| h.address == address) {
                    return Err(invalid("address", "the search did not find it"));
                }
                Some(id.clone())
            }
        };
        let busy = || Refusal::new(Code::Busy, "another handover runs");
        let _one = free(&self.talking).ok_or_else(busy)?;
        if self
            .current(ctx)
            .is_some_and(|t| t.runs(ctx.clock.monotonic()))
        {
            return Err(busy());
        }
        // Without one no device could be told where to sign in.
        let own = Own::of(shared);
        if own.cert.is_none() {
            return Err(Refusal::new(Code::Internal, "this podstage has no https"));
        }
        let until = ctx.clock.monotonic() + LIFE;
        let (client, cert, host) = first_contact(&address, &own)?;
        let name = config::load(ctx)
            .map(|c| c.host)
            .unwrap_or_default()
            .name_in_use(ctx);
        let ask = AccessAsk {
            device: ops::asking_name(&name),
            handover: true,
        };
        let ticket = client.auth_request(&ask).map_err(refused)?;
        if ticket.id.len() > TICKET_MAX
            || ticket.poll.len() > TICKET_MAX
            || !(10..=99).contains(&ticket.check)
        {
            return Err(no_answer());
        }
        let taking = Taking {
            client,
            cert: ops::certificate(&cert.to_string())?,
            host,
            address,
            ticket,
            by,
            until,
            stage: Stage::Waiting,
        };
        let shown = taking.shown(caller);
        *lock(&self.taking) = Some(taking);
        Ok(shown)
    }

    /// The handover as it stands; asks the other podstage while it waits.
    pub fn read(&self, ctx: &Ctx, caller: &Caller) -> Handover {
        if let Some(_one) = free(&self.talking) {
            self.poll(ctx);
        }
        self.current(ctx)
            .map_or_else(nothing, |taking| taking.shown(caller))
    }

    /// Ends the handover and takes the request back at the other podstage,
    /// which may not hear it: its request ends by itself.
    pub fn cancel(&self) {
        let Some(taking) = lock(&self.taking).take() else {
            return;
        };
        if matches!(taking.stage, Stage::Waiting | Stage::Listed(_)) {
            let _ = taking.client.auth_request_cancel(&AccessCancel {
                id: taking.ticket.id,
                poll: taking.ticket.poll,
            });
        }
    }

    /// An invite for each of `picks`, sent to the other podstage. A send that
    /// fails takes them back and leaves the list for another try, unless the
    /// other side waits for no codes any more (it kept them and its answer got
    /// lost, or forgot the list) or one of them was used by then.
    pub fn take(&self, shared: &Shared, caller: &Caller, picks: Vec<Pick>) -> Result<(), Refusal> {
        let ctx = &shared.ctx;
        let _one = lock(&self.talking);
        let gone = || Refusal::new(Code::NotFound, "no handover has a list");
        let taking = self.current(ctx).ok_or_else(gone)?;
        let Stage::Listed(listed) = &taking.stage else {
            return Err(gone());
        };
        let own = shared.stream_page.fingerprint();
        let (Some(cert), Some(at)) = (own, shared.tcp_addr()) else {
            return Err(Refusal::new(Code::Internal, "this podstage has no https"));
        };
        let ids: Vec<String> = picks.iter().map(|p| p.id.clone()).collect();
        let granter = taking.granter(caller);
        let codes = ops::take(ctx, &granter, &taking.cert, listed, picks)?;
        let sent = taking.client.call::<_, podstage_proto::api::Empty>(
            route("auth.handover_codes")?,
            &HandoverCodes {
                id: taking.ticket.id.clone(),
                poll: taking.ticket.poll.clone(),
                port: at.port(),
                cert: cert.to_string(),
                codes: ids
                    .into_iter()
                    .zip(&codes)
                    .map(|(id, code)| HandoverCode {
                        id,
                        code: code.as_str().to_owned(),
                    })
                    .collect(),
            },
        );
        if let Err(e) = sent {
            let used = ops::undo(ctx, &codes)?;
            let refusal = if used > 0 {
                let detail = format!("{used} invites of a takeover nobody confirmed are used");
                Refusal::new(Code::InvitesUsed, detail)
            } else if matches!(&e, ClientError::Api(e) if e.code == Code::NotFound) {
                gone()
            } else {
                return Err(no_answer());
            };
            self.replace(&taking, |t| t.stage = Stage::Expired);
            return Err(refusal);
        }
        let mut held = lock(&self.taking);
        if held.as_ref().is_some_and(|t| t.ticket == taking.ticket) {
            *held = None;
        }
        Ok(())
    }

    /// The handover, unless its time is over.
    fn current(&self, ctx: &Ctx) -> Option<Taking> {
        let mut held = lock(&self.taking);
        if held
            .as_ref()
            .is_some_and(|t| ctx.clock.monotonic() >= t.until)
        {
            *held = None;
        }
        held.clone()
    }

    /// Changes the handover if it is still `taking`: a cancel may have come
    /// in between.
    fn replace(&self, taking: &Taking, change: impl FnOnce(&mut Taking)) {
        let mut held = lock(&self.taking);
        if let Some(t) = held.as_mut().filter(|t| t.ticket == taking.ticket) {
            change(t);
        }
    }

    /// Asks for the answer of a waiting request. No answer leaves it waiting.
    fn poll(&self, ctx: &Ctx) {
        let Some(taking) = self.current(ctx) else {
            return;
        };
        if !matches!(taking.stage, Stage::Waiting) {
            return;
        }
        let Ok(got) = taking.client.auth_request_poll(&AccessPoll {
            id: taking.ticket.id.clone(),
            poll: taking.ticket.poll.clone(),
            cookie: false,
        }) else {
            return;
        };
        let stage = match (got.state, got.devices) {
            (AccessState::Pending, _) => return,
            (AccessState::Allowed, Some(list)) => match ops::checked(list) {
                Ok(list) => Stage::Listed(list),
                Err(e) => {
                    log::warn!("the list of another podstage is refused: {}", e.detail);
                    Stage::Expired
                }
            },
            (AccessState::Denied, _) => Stage::Denied,
            _ => Stage::Expired,
        };
        self.replace(&taking, |t| t.stage = stage);
    }
}

/// What tells this podstage from another one.
struct Own {
    cert: Option<Fingerprint>,
    port: Option<u16>,
    addresses: Vec<IpAddr>,
}

impl Own {
    fn of(shared: &Shared) -> Own {
        let bound = shared.tcp_addr();
        let lan = guards::lan_addresses(&shared.ctx);
        Own {
            cert: shared.stream_page.fingerprint(),
            port: bound.map(|a| a.port()),
            addresses: lan
                .into_iter()
                .map(IpAddr::V4)
                .chain(bound.map(|a| a.ip()))
                .collect(),
        }
    }

    fn at(&self, address: IpAddr, port: u16) -> bool {
        self.port == Some(port) && (address.is_loopback() || self.addresses.contains(&address))
    }
}

fn client(address: &str, timeout: Duration) -> Client {
    Client::new(Transport::tcp_open(address)).with_timeout(timeout)
}

/// The podstage at `address` with the name it gives, None for this one and
/// for anything else. One that speaks no TLS is listed as well: the press
/// says that it is too old.
fn named(own: &Own, address: &str) -> Option<HandoverHost> {
    let client = client(address, NAME);
    let cert = client.certificate().ok();
    if cert.is_some() && cert == own.cert {
        return None;
    }
    let hello = client.open_hello().ok()?;
    (hello.product == "podstage").then(|| HandoverHost {
        name: shown_name(&hello.host, address),
        address: address.to_owned(),
    })
}

/// The name another podstage gives itself, its address in place of one that
/// is no name.
fn shown_name(name: &str, address: &str) -> String {
    ops::host_name(name).unwrap_or_else(|| address.to_owned())
}

/// The podstage at `address`, pinned to the certificate it shows now, and its
/// name.
fn first_contact(address: &str, own: &Own) -> Result<(Client, Fingerprint, String), Refusal> {
    let open = client(address, CALL);
    let too_old = || Refusal::new(Code::HostTooOld, "it has no API over https");
    let plain = || match open.open_hello() {
        Ok(hello) if hello.product == "podstage" => too_old(),
        _ => no_answer(),
    };
    let cert = open.certificate().map_err(|_| plain())?;
    if own.cert == Some(cert) {
        return Err(invalid("address", "it is this podstage"));
    }
    let client = open.clone().with_pin(cert);
    let hello = match client.open_hello() {
        Ok(hello) => hello,
        Err(ClientError::NoTls(_)) => return Err(plain()),
        Err(_) => return Err(no_answer()),
    };
    if hello.product != "podstage" {
        return Err(no_answer());
    }
    if !hello.api_tls {
        return Err(too_old());
    }
    let host = shown_name(&hello.host, address);
    Ok((client, cert, host))
}

fn no_answer() -> Refusal {
    Refusal::new(Code::NoAnswer, "the other podstage gave no usable answer")
}

/// The refusal of the access request at the other podstage. One that does not
/// know the field `handover` refuses the body.
fn refused(e: ClientError) -> Refusal {
    match e {
        ClientError::Api(e) => match e.code {
            Code::RequestsOff | Code::RequestPending | Code::TooMany => {
                Refusal::new(e.code, "the other podstage takes no request now")
            }
            Code::BadJson => Refusal::new(Code::HostTooOld, "it knows no handover"),
            _ => no_answer(),
        },
        _ => no_answer(),
    }
}

fn route(id: &str) -> Result<&'static podstage_proto::api::Route, Refusal> {
    podstage_proto::api::ROUTES
        .iter()
        .find(|r| r.id == id)
        .ok_or_else(|| Refusal::new(Code::Internal, "no such route"))
}
