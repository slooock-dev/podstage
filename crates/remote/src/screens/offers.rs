//! Another PC a known host offers a sign-in at (F-HND-07): the podstage
//! there took this device over. A thread signs in at it with the offered
//! code, on a connection that takes the offered certificate alone, and tells
//! the host that offered it once nothing is left to do. A PC that is off is
//! tried again with a later state, silently.
//!
//! Offers count from a state asked for with the host's certificate known
//! (`inbox::asked_state`). A known PC is never changed: one with the offered
//! certificate is done already, and one that has the offered address with
//! another certificate keeps it. At [`PCS_MAX`] known PCs offers wait, so no
//! host fills the list.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use podstage_client::{Client, ClientError, Fingerprint, normalize_host};
use podstage_core::auth::handover::host_name;
use podstage_proto::Code;
use podstage_proto::api::{HandoverDone, HandoverOffer, PairRequest, limits};
use podstage_sdlui::tr;

use super::pc::Key;
use super::{App, Page, Pc};
use crate::contact::{self, Way};
use crate::state::Known;

/// How long one call of an attempt may take.
const CALL: Duration = Duration::from_secs(5);
/// Known PCs from which on no offered one is added.
const PCS_MAX: usize = 16;
/// How often an offer is tried.
const RETRY_MS: u64 = 60_000;
/// How long the end of the client waits for an attempt: a PC that answers
/// does so at once, and its code is used by then.
const AT_THE_END: Duration = Duration::from_secs(1);

/// An offer after its check, with what the sign-in will be. Without `Debug`:
/// it holds the code.
struct Offer {
    id: String,
    cert: Fingerprint,
    code: String,
    known: Known,
}

/// The host that offers: its address, and its client.
struct From {
    base: String,
    client: Client,
}

/// How an attempt ended.
enum Outcome {
    Added(Known),
    /// Nothing to add: the PC is known, or refuses the code, which is used,
    /// withdrawn or too old.
    Nothing,
    /// The PC does not answer, or not as the one offered.
    Later,
}

#[derive(Default)]
pub(super) struct Offers {
    /// The attempt that runs, and the address of the host it is for.
    running: Option<(String, Receiver<Outcome>)>,
    /// When an offer was last tried, by the host and the offer's id; of
    /// those in the host's last state.
    tried: BTreeMap<(String, String), u64>,
    /// The PCs added since the start page was left last, each with the one
    /// that offered it.
    pub(super) added: Vec<(Key, Key)>,
}

/// `offer` for a device called `device`. None for one no podstage sends.
fn checked(offer: HandoverOffer, device: &str) -> Option<Offer> {
    let hex = |s: &str, len: usize| {
        s.len() == len && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
    };
    let address = offer.address.parse::<IpAddr>().ok()?.to_canonical();
    let nobody = match address {
        IpAddr::V4(v4) => v4.is_broadcast(),
        IpAddr::V6(_) => false,
    };
    if nobody
        || address.is_unspecified()
        || address.is_multicast()
        || offer.port == 0
        || !hex(&offer.id, 8)
        || !hex(&offer.code, 64)
    {
        return None;
    }
    let cert: Fingerprint = offer.cert.parse().ok()?;
    let at = std::net::SocketAddr::new(address, offer.port);
    Some(Offer {
        id: offer.id,
        cert,
        code: offer.code,
        known: Known {
            host: normalize_host(&at.to_string()).ok()?,
            token: String::new(),
            device: device.to_owned(),
            name: host_name(&offer.host)?,
            cert: Some(cert),
            wake: None,
        },
    })
}

/// Tells the host that nothing is left to do. Unheard, the next state
/// offers it again: the PC is known by then, or refuses the code again.
fn done(from: &From, id: String) {
    let client = from.client.clone().with_timeout(CALL);
    if let Err(e) = client.auth_handover_done(&HandoverDone { id }) {
        log::warn!("the host was not told that its offer is done: {e}");
    }
}

/// Signs in at the offered PC. Another certificate there ends it before
/// anything is sent.
fn sign_in(offer: &Offer) -> Outcome {
    let client = contact::open(&offer.known.host, Way::Pinned(offer.cert)).with_timeout(CALL);
    let answer = client.auth_pair(&PairRequest {
        code: offer.code.clone(),
        device: offer.known.device.clone(),
    });
    match answer {
        Ok(token) => Outcome::Added(Known {
            token: token.token,
            ..offer.known.clone()
        }),
        Err(ClientError::Api(e))
            if matches!(e.code, Code::NoInvite | Code::BadCode | Code::BadDevice) =>
        {
            Outcome::Nothing
        }
        Err(e) => {
            log::info!("an offered PC is tried again later: {e}");
            Outcome::Later
        }
    }
}

impl App {
    /// The offers in a state of host `key`, those due: one at a time.
    pub(super) fn offered(&mut self, key: Key, offers: Vec<HandoverOffer>) {
        let Some(from) = self.pc(key).and_then(|pc| {
            Some(From {
                base: pc.base.clone(),
                client: pc.client.clone()?,
            })
        }) else {
            return;
        };
        let device = match self.state.known(&from.base) {
            Some(known) if !known.device.is_empty() => known.device,
            _ => self.env.device_name.clone(),
        };
        let offers: Vec<Offer> = offers
            .into_iter()
            .take(limits::HANDOVER_OFFERS_MAX as usize)
            .filter_map(|offer| checked(offer, &device))
            .collect();
        self.offers.tried.retain(|(base, id), _| {
            *base != from.base || offers.iter().any(|offer| offer.id == *id)
        });
        if self.offers.running.is_some() {
            return;
        }
        let now = self.now_ms;
        let full = self.pcs.len() >= PCS_MAX;
        let next = offers.into_iter().find(|offer| {
            let last = self
                .offers
                .tried
                .get(&(from.base.clone(), offer.id.clone()));
            // One at the address of a known PC waits until that one is gone.
            let waits = full || self.state.signed_in_at(&offer.known.host);
            (self.knows(offer.cert) || !waits)
                && last.is_none_or(|at| now.saturating_sub(*at) >= RETRY_MS)
        });
        if let Some(offer) = next {
            let tried = (from.base.clone(), offer.id.clone());
            self.offers.tried.insert(tried, now);
            self.attempt(from, offer);
        }
    }

    /// A PC with this certificate is known.
    fn knows(&self, cert: Fingerprint) -> bool {
        let others = self.state.hosts.iter().filter_map(|known| known.cert);
        self.state.cert.into_iter().chain(others).any(|c| c == cert)
    }

    /// The outcome has a channel of its own: the answers of a host that was
    /// signed in anew meanwhile are dropped, and a used code is good once.
    fn attempt(&mut self, from: From, offer: Offer) {
        let (tx, rx) = mpsc::channel();
        let known = self.knows(offer.cert);
        let base = from.base.clone();
        let started = thread::Builder::new()
            .name("offered-pc".to_owned())
            .spawn(move || {
                let outcome = if known {
                    Outcome::Nothing
                } else {
                    sign_in(&offer)
                };
                let settled = !matches!(outcome, Outcome::Later);
                // First what counts here: an unheard "done" is repeated.
                let _ = tx.send(outcome);
                if settled {
                    done(&from, offer.id);
                }
            });
        match started {
            Ok(_) => self.offers.running = Some((base, rx)),
            Err(e) => log::error!("no thread for an offered PC: {e}"),
        }
    }

    /// Reads how the attempt ended. True when the picture changed.
    pub(super) fn offers_tick(&mut self) -> bool {
        let Some((_, rx)) = &self.offers.running else {
            return false;
        };
        let outcome = match rx.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Outcome::Later,
        };
        self.attempted(outcome)
    }

    /// Before the client ends: a sign-in that is through is kept.
    pub(super) fn offers_end(&mut self) {
        if let Some((_, rx)) = &self.offers.running
            && let Ok(outcome) = rx.recv_timeout(AT_THE_END)
        {
            self.attempted(outcome);
        }
    }

    fn attempted(&mut self, outcome: Outcome) -> bool {
        let base = self.offers.running.take().map(|(base, _)| base);
        let Outcome::Added(known) = outcome else {
            return false;
        };
        // Signed out of the host that offered it, or signed in at this PC
        // by hand, while the answer was on its way.
        let from = base
            .filter(|base| self.state.signed_in_at(base))
            .and_then(|base| self.pcs.iter().find(|pc| pc.base == base))
            .map(|pc| pc.key);
        let there =
            known.cert.is_some_and(|cert| self.knows(cert)) || self.state.signed_in_at(&known.host);
        let Some(from) = from.filter(|_| !there) else {
            return false;
        };
        self.add_offered(known, from);
        true
    }

    /// `known`, offered by host `from`, joins the hosts as the last of them;
    /// every page stays as it is but for the lists of hosts.
    fn add_offered(&mut self, known: Known, from: Key) {
        let first = self.pcs[0].name.clone();
        self.state.hosts.push(known.clone());
        // From the second host on the file has the name of each.
        self.state.name = first;
        self.save();
        let (key, pause) = (self.next_key(), self.env.pause);
        self.offers.added.push((key, from));
        self.keep_row(|app| app.pcs.push(Pc::new(key, known, pause)));
        self.list_all();
        self.generation += 1;
        self.ask_hello(key);
    }

    /// The line about the PCs added, on the start page until it is left. It
    /// names who offered each: the name of the new one is that host's word.
    pub fn added_line(&self) -> String {
        let line = |(added, from): &(Key, Key)| {
            let (host, from) = (self.pc(*added)?, self.pc(*from)?);
            let names = [
                ("host", &*self.pc_name(host)),
                ("from", &*self.pc_name(from)),
            ];
            Some(tr(
                self.lang(),
                "{host} was added, offered by {from}.",
                &names,
            ))
        };
        let lines: Vec<String> = self.offers.added.iter().filter_map(line).collect();
        lines.join(" ")
    }

    /// The page is about to change.
    pub(super) fn added_seen(&mut self) {
        if matches!(self.page, Page::Tiles(_)) {
            self.offers.added.clear();
        }
    }
}
