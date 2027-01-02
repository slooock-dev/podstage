//! The device that streams beside the one that plays, to watch or with pads
//! of its own. The one that plays lets it in: its client is asked on its own
//! control stream, under its key, so nobody else can answer, not a game and
//! not the device that asks.
//!
//! What the player said holds for this player alone. Everything here is
//! forgotten, and the stream beside it ended, before the engine hands the
//! session to another ([`Streamer::empty`]): kept any longer, a device one
//! person let in would see what the next one plays, silently.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use podstage_proto::host::beside::{ASK_S, Beside, ToClient, ToHost, body, read};
use podstage_proto::host::{
    Guest as Shown, HostCode, Over, Peer, PrepareAnswer, PrepareRequest, Sends, StreamPhase,
};
use tokio::sync::{broadcast, oneshot};

use super::answers::{answer, refuse};
use super::{Streamer, lock};
use crate::engine::{Engine, Join, Keys};

/// How long the one that plays has for its answer.
pub const ASK: Duration = Duration::from_secs(ASK_S);

/// How long the device beside it streams on after the one that plays went
/// away: it was let into that one's game and does not hold the session.
/// Long enough for a client that reconnects.
pub const ALONE: Duration = Duration::from_secs(30);

/// The device let in, until its stream ends.
#[derive(Debug)]
struct Guest {
    device: String,
    name: String,
    sends: Sends,
    /// The one that let it in.
    player: Option<String>,
    /// Unix seconds of its `prepare`'s answer: its client connects within
    /// the hold, as one that launches does.
    answered: u64,
    /// Seen on the control stream. Until then an open gate is its own.
    connected: bool,
}

/// A question that waits for the player.
#[derive(Debug)]
struct Asking {
    id: u64,
    device: String,
    sends: Sends,
    /// Unix seconds of the question.
    at: u64,
    /// What becomes of it; dropped once nobody can answer any more.
    said: oneshot::Sender<Result<(), No>>,
}

/// The device beside the one that plays, the question about one, and what
/// the one that plays said.
#[derive(Debug, Default)]
pub(super) struct Guests {
    guest: Option<Guest>,
    asking: Option<Asking>,
    /// The id of the last question. Never used again: a late answer is to
    /// its own question only.
    asked: u64,
    yes: HashMap<String, Sends>,
    no: HashMap<String, Sends>,
    /// Since when nobody plays beside the guest.
    alone: Option<u64>,
    /// Unix seconds of the answer to a resume of the one that plays, until
    /// its handshake is over.
    resumed: Option<u64>,
}

/// A `prepare` that is refused.
type No = (HostCode, &'static str);

const NOBODY: No = (HostCode::InUse, "nobody plays who could let a device in");
const TAKEN: No = (HostCode::InUse, "the player has another device beside it");
const DECLINED: No = (HostCode::Declined, "the player does not let this device in");
const UNANSWERED: No = (HostCode::Unanswered, "the player did not answer");

impl Guests {
    /// Whether `device` may join by what the player said so far; None while
    /// the player has not said.
    fn said(&self, device: &str, sends: Sends) -> Result<Option<()>, No> {
        // Also while the question about this device waits: a new one would
        // take its place behind the menu of the one that plays, and the
        // *Refuse* said to what the menu shows would count for nothing.
        let other = self.guest.as_ref().is_some_and(|g| g.device != device);
        if other || self.asking.is_some() {
            return Err(TAKEN);
        }
        // A no to watching is one to playing along too.
        if self.no.get(device).is_some_and(|no| sends.covers(*no)) {
            return Err(DECLINED);
        }
        let yes = self.yes.get(device).is_some_and(|yes| yes.covers(sends));
        Ok(yes.then_some(()))
    }
}

/// What the client that plays tells, until the engine ends.
pub(super) async fn hear<E: Engine>(
    streamer: Arc<Streamer<E>>,
    mut heard: broadcast::Receiver<Vec<u8>>,
) {
    loop {
        match heard.recv().await.map(|body| read(&body)) {
            Ok(Some(ToHost::Answer { id, allow })) => streamer.answered(id, allow),
            Ok(Some(ToHost::End)) => streamer.sent_away().await,
            Ok(None) | Err(broadcast::error::RecvError::Lagged(_)) => {}
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}

impl<E: Engine> Streamer<E> {
    /// A `prepare` with `beside`: asks the one that plays, unless it said
    /// already, then lets the device in. The answer line.
    pub(super) async fn join(
        &self,
        req: PrepareRequest,
        keys: Keys,
        beside: Beside,
    ) -> serde_json::Result<String> {
        let id = req.id;
        let Some(device) = req.device else {
            return refuse(id, HostCode::BadRequest, "beside needs a device");
        };
        // Else the picture of a session that leaves encrypted would leave
        // once more in the clear.
        if self.capabilities.sealed && !req.sealed {
            return refuse(id, HostCode::BadRequest, "beside needs sealed");
        }
        let joins = Join {
            device,
            keys,
            sends: beside.sends,
            sealed: req.sealed,
        };
        match self.let_in(joins, beside, req.peer, req.hdr).await {
            Ok(()) => answer(&PrepareAnswer::new(id, self.file.ports.rtsp, true)),
            Err((code, text)) => refuse(id, code, text),
        }
    }

    /// `busy` is free while the question waits: the one that plays can leave
    /// or reconnect meanwhile. So its yes alone lets nobody in; what counts
    /// is what the one that plays then has said.
    async fn let_in(&self, join: Join, beside: Beside, peer: Peer, hdr: bool) -> Result<(), No> {
        let device = join.device.clone();
        if let Some(said) = self.ask(&device, &beside, hdr).await? {
            said.await.unwrap_or(Err(NOBODY))?;
        }
        let _busy = self.busy.lock().await;
        let player = self.player(&device, hdr)?;
        let Beside { name, sends } = beside;
        lock(&self.guests).said(&device, sends)?.ok_or(NOBODY)?;
        if let Err(text) = self.engine.join(join).await {
            tracing::warn!("{text}");
            return Err((HostCode::InUse, "the stream takes no second device now"));
        }
        let shown = Shown {
            device: device.clone(),
            sends: sends.into(),
        };
        {
            let mut guests = lock(&self.guests);
            guests.alone = None;
            guests.guest = Some(Guest {
                device,
                name,
                sends,
                player: Some(player),
                answered: self.now(),
                connected: false,
            });
        }
        self.gate.arm(self.sources(peer));
        self.change(|t, _| t.beside(Some(shown)));
        self.show().await;
        tracing::info!(sends = sends.as_str(), "a device joins the one that plays");
        Ok(())
    }

    /// The device that plays now, if `device` may ask it: another one whose
    /// client takes the question and is not about to come back, and whose
    /// session has the dynamic range `device` asks for.
    fn player(&self, device: &str, hdr: bool) -> Result<String, No> {
        if self.resuming() {
            return Err(NOBODY);
        }
        let tracker = self.tracker();
        let plays =
            tracker.phase() == StreamPhase::Streaming && tracker.waiting(self.now()).is_none();
        let prepared = tracker.prepared().filter(|p| plays && p.lets_in);
        let player = prepared.and_then(|p| p.device.clone());
        let player = player.filter(|p| p != device).ok_or(NOBODY)?;
        match tracker.other_range(hdr) {
            Some(text) => Err((HostCode::OtherRange, text)),
            None => Ok(player),
        }
    }

    /// Whether the one that plays was answered a resume and its handshake
    /// has not come to its PLAY, for the hold at most. Another device let in
    /// now would take the gate from it, and both handshakes run over one
    /// port: that device could end up with the player's own stream.
    fn resuming(&self) -> bool {
        let over = |at: u64| self.now() >= at.saturating_add(self.hold_s);
        let mut guests = lock(&self.guests);
        guests
            .resumed
            .take_if(|at| over(*at) || self.gate.is_closed());
        guests.resumed.is_some()
    }

    /// The resume of the one that plays was answered: its handshake follows.
    pub(super) fn comes_back(&self) {
        lock(&self.guests).resumed = Some(self.now());
    }

    /// Asks the one that plays about `device`; None when it has said yes
    /// before. Under `busy`, so the question goes to the player it is
    /// remembered for.
    async fn ask(
        &self,
        device: &str,
        beside: &Beside,
        hdr: bool,
    ) -> Result<Option<oneshot::Receiver<Result<(), No>>>, No> {
        let _busy = self.busy.lock().await;
        self.player(device, hdr)?;
        let (said, answer) = oneshot::channel();
        let id = {
            let mut guests = lock(&self.guests);
            if guests.said(device, beside.sends)?.is_some() {
                return Ok(None);
            }
            guests.asked += 1;
            let id = guests.asked;
            guests.asking = Some(Asking {
                id,
                device: device.to_owned(),
                sends: beside.sends,
                at: self.now(),
                said,
            });
            id
        };
        let question = ToClient::Ask {
            id,
            name: beside.name.clone(),
            sends: beside.sends,
        };
        if !self.engine.tell(body(&question)).await {
            self.unask(device);
            return Err(NOBODY);
        }
        Ok(Some(answer))
    }

    /// The question about `device` waits no longer.
    fn unask(&self, device: &str) {
        lock(&self.guests).asking.take_if(|a| a.device == device);
    }

    /// The player's answer to question `id`, remembered in the same hold that
    /// takes the question: one that is gone was another player's.
    fn answered(&self, id: u64, allow: bool) {
        let mut guests = lock(&self.guests);
        let Some(asked) = guests.asking.take_if(|a| a.id == id) else {
            return;
        };
        let said = if allow {
            &mut guests.yes
        } else {
            &mut guests.no
        };
        said.insert(asked.device, asked.sends);
        let _ = asked.said.send(if allow { Ok(()) } else { Err(DECLINED) });
    }

    /// The player ends the stream beside it: that device is asked about
    /// again before it comes back.
    async fn sent_away(&self) {
        let _busy = self.busy.lock().await;
        let guest = {
            let mut guests = lock(&self.guests);
            let guest = guests.guest.take();
            if let Some(guest) = &guest {
                guests.yes.remove(&guest.device);
            }
            guest
        };
        self.end(guest, Some(Over::Player)).await;
    }

    /// The tick's look at the question and at the device beside the one that
    /// plays, under `busy`. Nothing to do for a session without either.
    pub(super) async fn tend_guest(&self) {
        let played = {
            let tracker = self.tracker();
            let holder = tracker.prepared().and_then(|p| p.device.clone());
            holder.filter(|_| tracker.phase() == StreamPhase::Streaming)
        };
        let now = self.now();
        {
            let mut guests = lock(&self.guests);
            if played.is_none() {
                guests.asking = None;
            }
            let late = |a: &mut Asking| now >= a.at.saturating_add(ASK.as_secs());
            if let Some(asked) = guests.asking.take_if(late) {
                let _ = asked.said.send(Err(UNANSWERED));
            }
            if guests.guest.is_none() {
                return;
            }
        }
        let gone = self.look().await;
        let (guest, why) = {
            let mut guests = lock(&self.guests);
            guests.alone = (played.is_none()).then(|| guests.alone.unwrap_or(now));
            let left = (guests.alone).is_some_and(|at| now >= at.saturating_add(ALONE.as_secs()));
            let Some(guest) = &guests.guest else {
                return;
            };
            // The library ends only a device it saw on the control stream.
            let late = !guest.connected && now >= guest.answered.saturating_add(self.hold_s);
            let why = if played.is_some() && guest.player != played {
                Some(Over::Taken)
            } else if left {
                Some(Over::Left)
            } else {
                None
            };
            let over = gone || late || why.is_some();
            (if over { guests.guest.take() } else { None }, why)
        };
        match guest {
            Some(_) => self.end(guest, why).await,
            // Again each time: a client that came back does not know yet.
            None => self.show().await,
        }
    }

    /// Whether the library has the guest no longer; notes whether its client
    /// connected.
    async fn look(&self) -> bool {
        let joined = self.engine.joined().await;
        let mut guests = lock(&self.guests);
        let Some(guest) = &mut guests.guest else {
            return false;
        };
        let there = joined.iter().find(|j| j.device == guest.device);
        guest.connected |= there.is_some_and(|j| j.connected);
        there.is_none()
    }

    /// Tells the player who is beside it, for the mark in its picture.
    async fn show(&self) {
        let beside = lock(&self.guests).guest.as_ref().map(|g| Beside {
            name: g.name.clone(),
            sends: g.sends,
        });
        self.engine.tell(body(&ToClient::Beside(beside))).await;
    }

    /// Ends the stream of `guest`, taken out of [`Guests`] before; `why` is
    /// the last it hears. `stream.json` names it until the engine is done
    /// with it.
    async fn end(&self, guest: Option<Guest>, why: Option<Over>) {
        let Some(guest) = guest else {
            return;
        };
        if !guest.connected {
            self.gate.close();
        }
        let farewell = why.map_or_else(Vec::new, |why| body(&ToClient::Over(why)));
        self.engine.part(&guest.device, farewell).await;
        self.change(|t, _| t.beside(None));
        tracing::info!(
            why = why.map(Over::as_str),
            "the stream beside the one that plays is over"
        );
        self.show().await;
    }

    /// A cancel names `device`, which does not hold the session: under
    /// `busy`, its stream beside the one that plays ends and no question
    /// about it waits. The service names one that lost its right: with the
    /// right back, it is asked about again.
    pub(super) async fn part(&self, device: &str) {
        self.unask(device);
        let guest = {
            let mut guests = lock(&self.guests);
            guests.yes.remove(device);
            guests.guest.take_if(|g| g.device == device)
        };
        self.end(guest, Some(Over::Right)).await;
    }

    /// Nobody beside the session any more, and nothing said about anybody:
    /// before the session ends or gets another player.
    pub(super) async fn empty(&self, why: Over) {
        let guest = {
            let mut guests = lock(&self.guests);
            let asked = guests.asked;
            let before = std::mem::take(&mut *guests);
            guests.asked = asked;
            before.guest
        };
        self.end(guest, Some(why)).await;
    }

    /// Before the engine resumes the session for `device`: another one gets
    /// it without what the last player said, and so does a client of the same
    /// device that takes no questions and shows no mark.
    pub(super) async fn resumes(&self, device: Option<&str>, lets_in: bool) {
        let same = (self.tracker().prepared()).is_some_and(|p| p.device.as_deref() == device);
        if !same || !lets_in {
            let why = if same { Over::Left } else { Over::Taken };
            return self.empty(why).await;
        }
        {
            let mut guests = lock(&self.guests);
            // The client that was asked is gone. A no ends here: nothing in
            // the overlay takes back one pressed by mistake.
            guests.asking = None;
            guests.no.clear();
        }
        // The library drops a handshake beside the player's own.
        self.look().await;
        let joining = lock(&self.guests).guest.take_if(|g| !g.connected);
        self.end(joining, None).await;
    }
}
