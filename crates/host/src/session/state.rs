//! The stream state of one session: the prepared launch and the phase the
//! engine reports reduced to the contract's four. The RTSP gate is
//! [`super::gate`].

use std::time::Duration;

use podstage_proto::host::{AppCommand, Codec, Guest, Mode, StreamPhase, StreamState};

use crate::engine::Phase;

/// A client that pinged the control stream within this long is there. The
/// pings, not the frames, tell: a connected client receives no frame while
/// the screen stands still or shows nothing (a first-run Steam update), and
/// judging by frames would hand its session to the next device.
pub const CLIENT_GONE: Duration = Duration::from_secs(2);

/// How long the answer to a launch or resume holds the session for its
/// device until that device's client connects: the client's RTSP handshake
/// follows the answer within this. Later a device that never came holds
/// nothing, so a launch nobody connects to does not lock the session out.
/// Counted from the answer, not the request: a launch can take a minute.
pub const HOLD: Duration = Duration::from_secs(30);

/// The launch the service prepared: who, which app, at which mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub device: Option<String>,
    pub app_id: i32,
    pub mode: Mode,
    /// The client asks its player whether another device may stream beside
    /// it.
    pub lets_in: bool,
    /// The launch is HDR: the picture of the session, whoever streams it.
    pub hdr: bool,
}

/// A browser stream prepared and not started yet: its device holds the
/// session until `until` (Unix seconds), and only the token of this
/// generation may still start it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub prepared: Prepared,
    /// Replaces `session.json`'s app for a launch.
    pub app: Option<AppCommand>,
    pub generation: u64,
    until: u64,
}

/// One look at the engine and the video stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub phase: Option<Phase>,
    /// The age of the client's last control ping; `None` without streams.
    pub client_idle: Option<Duration>,
    /// The stream's codec, once its first frame went out.
    pub codec: Option<Codec>,
}

/// What a `prepare` becomes, judged against the state now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    /// No stream session: start compositor and app.
    Launch,
    /// New keys for the running stream session.
    Resume,
    /// A launch is under way, or another device holds the stream.
    InUse(&'static str),
}

/// The stream state and the launch behind it.
#[derive(Debug, Clone)]
pub struct Tracker {
    state: StreamState,
    prepared: Option<Prepared>,
    /// A client connected since the last launch or resume.
    streamed: bool,
    /// Unix seconds of the last launch or resume answer; `None` while the
    /// engine call runs.
    answered: Option<u64>,
    /// [`HOLD`] in seconds, or the test's.
    hold_s: u64,
    /// The browser stream prepared last, until it starts, its hold runs
    /// out or the stream session ends.
    browser: Option<Waiting>,
    /// The last [`Waiting::generation`] given out.
    generations: u64,
    /// A page started the stream session of the last take: the library
    /// lets a page join no other.
    paged: bool,
    /// The last look found no stream session while a launch was
    /// prepared. The library takes its session out and puts it back while
    /// a client starts the streams, and a look in that moment finds none;
    /// only a second look in a row without one ends the stream state.
    /// Ended at once, the streaming device no longer holds the session and
    /// a second device's `prepare` resumes it, silently.
    missed: bool,
}

impl Tracker {
    /// Idle since `now`; a launch or resume holds the session for `hold`.
    pub fn new(now: u64, hold: Duration) -> Tracker {
        Tracker {
            state: StreamState {
                state: StreamPhase::Idle.into(),
                device: None,
                app_id: None,
                since: now,
                mode: None,
                codec: None,
                lets_in: false,
                hdr: false,
                beside: None,
            },
            prepared: None,
            streamed: false,
            answered: None,
            hold_s: hold.as_secs(),
            browser: None,
            generations: 0,
            paged: false,
            missed: false,
        }
    }

    pub fn state(&self) -> &StreamState {
        &self.state
    }

    pub fn phase(&self) -> StreamPhase {
        self.state.state.known().unwrap_or(StreamPhase::Idle)
    }

    pub fn prepared(&self) -> Option<&Prepared> {
        self.prepared.as_ref()
    }

    /// Why a device that asks for `hdr` cannot have the running session: the
    /// compositor draws in one dynamic range from the launch on, and a
    /// stream in the other would show wrong colours.
    pub fn other_range(&self, hdr: bool) -> Option<&'static str> {
        let running = self.prepared.as_ref()?.hdr;
        match (running, hdr) {
            (true, false) => Some("The running session streams HDR, and this client asks for SDR."),
            (false, true) => Some("The running session streams SDR, and this client asks for HDR."),
            _ => None,
        }
    }

    /// The browser stream waiting at `now` to start, if any.
    pub fn waiting(&self, now: u64) -> Option<&Waiting> {
        self.browser.as_ref().filter(|w| now < w.until)
    }

    /// Whether a page started the stream session ([`Tracker::page_took`]).
    pub fn paged(&self) -> bool {
        self.paged
    }

    /// The take before was a page's start.
    pub fn page_took(&mut self) {
        self.paged = true;
    }

    /// The generation of the waiting browser stream at `now`, 0 for none:
    /// the only token that may start it.
    pub fn live_browser(&self, now: u64) -> u64 {
        self.waiting(now).map_or(0, |w| w.generation)
    }

    /// Whether a `prepare` from `device` at `now` launches, resumes or is
    /// refused, with the engine at `engine`. One streaming device per
    /// session: the device that holds the stream (its client pings, or it
    /// was answered a launch or resume within the hold and has not
    /// connected yet) resumes, another is refused; once the holder is gone
    /// (grace, or the hold ran out) any device resumes, also into a
    /// launched session nobody connected to. A browser stream waiting to
    /// start holds the session for its device as a launch's answer does.
    /// The refusal text stays generic: the service names the holder.
    pub fn admit(&self, device: Option<&str>, engine: Option<Phase>, now: u64) -> Admission {
        let other = Admission::InUse("another device streams this session");
        let browser = self.waiting(now).map(|w| w.prepared.device.as_deref());
        if engine != Some(Phase::Initialized) && browser.is_some_and(|b| b != device) {
            return other;
        }
        match engine {
            None => Admission::Launch,
            Some(Phase::Initialized) => Admission::InUse("a launch of this session is under way"),
            Some(Phase::Launched | Phase::Active) => {
                let holder = self.prepared.as_ref().map(|p| p.device.as_deref());
                let held = match self.phase() {
                    StreamPhase::Streaming => true,
                    StreamPhase::Starting => self
                        .answered
                        .is_some_and(|at| now < at.saturating_add(self.hold_s)),
                    StreamPhase::Idle | StreamPhase::Grace => false,
                };
                if held && holder.is_some_and(|h| h != device) {
                    other
                } else {
                    Admission::Resume
                }
            }
        }
    }

    /// A launch or resume for `prepared` is under way: the stream starts
    /// over for it, and a waiting browser stream is dropped (only its own
    /// device gets here past [`Tracker::admit`]). True when the state
    /// changed.
    pub fn take(&mut self, prepared: Prepared, now: u64) -> bool {
        self.browser = None;
        self.paged = false;
        self.missed = false;
        let next = StreamState {
            state: StreamPhase::Starting.into(),
            device: prepared.device.clone(),
            app_id: Some(prepared.app_id),
            since: self.state.since,
            mode: Some(prepared.mode.clone()),
            codec: self.state.codec.clone(),
            lets_in: prepared.lets_in,
            hdr: prepared.hdr,
            beside: self.beside_of(prepared.device.as_deref()),
        };
        self.prepared = Some(prepared);
        self.streamed = false;
        self.answered = None;
        self.replace(next, now)
    }

    /// The launch or resume of the last [`Tracker::take`] was answered at
    /// `now`: the hold runs from here.
    pub fn hold(&mut self, now: u64) {
        self.answered = Some(now);
    }

    /// A browser stream for `prepared` waits to start from `now` on, in
    /// place of any earlier one: its device holds the session for the
    /// hold. Without a stream session the state names it as starting.
    /// The new generation, and whether the state changed.
    pub fn wait_browser(
        &mut self,
        prepared: Prepared,
        app: Option<AppCommand>,
        now: u64,
    ) -> (u64, bool) {
        self.generations += 1;
        self.browser = Some(Waiting {
            prepared,
            app,
            generation: self.generations,
            until: now.saturating_add(self.hold_s),
        });
        (self.generations, self.show_browser(now))
    }

    /// The browser stream of `generation` starts at `now`: taken, so its
    /// token and any older one start nothing more. None when that one does
    /// not wait (any more); a newer one that waits stays untouched.
    pub fn start_browser(&mut self, generation: u64, now: u64) -> Option<Waiting> {
        let ours = self
            .waiting(now)
            .is_some_and(|w| w.generation == generation);
        if ours { self.browser.take() } else { None }
    }

    /// A cancel naming `device` (None: any): the browser stream that
    /// device waits to start is dropped. True when the state changed.
    pub fn forget_browser(&mut self, device: Option<&str>, now: u64) -> bool {
        let names = |w: &Waiting| device.is_none_or(|d| w.prepared.device.as_deref() == Some(d));
        if !self.browser.as_ref().is_some_and(names) {
            return false;
        }
        self.browser = None;
        self.prepared.is_none() && self.clear(now)
    }

    /// The waiting browser stream as the state, while no stream session
    /// is prepared. True when the state changed.
    fn show_browser(&mut self, now: u64) -> bool {
        let Some(w) = self.waiting(now).filter(|_| self.prepared.is_none()) else {
            return false;
        };
        let next = StreamState {
            state: StreamPhase::Starting.into(),
            device: w.prepared.device.clone(),
            app_id: Some(w.prepared.app_id),
            since: self.state.since,
            mode: Some(w.prepared.mode.clone()),
            codec: None,
            lets_in: false,
            hdr: false,
            beside: None,
        };
        self.replace(next, now)
    }

    /// The stream session ended (cancel, app exit, grace over); a browser
    /// stream waiting to start is dropped with it. True when the state
    /// changed.
    pub fn clear(&mut self, now: u64) -> bool {
        self.browser = None;
        self.paged = false;
        self.missed = false;
        self.prepared = None;
        self.streamed = false;
        let next = StreamState {
            state: StreamPhase::Idle.into(),
            device: None,
            app_id: None,
            since: self.state.since,
            mode: None,
            codec: None,
            lets_in: false,
            hdr: false,
            beside: None,
        };
        self.replace(next, now)
    }

    /// One look at the engine. Starting: the client of the last launch or
    /// resume has not connected yet. Streaming: a client pings the control
    /// stream, whether frames go out or not. Grace: the client was there
    /// and stopped pinging. No session: idle, after a second look in a row
    /// while a launch is prepared ([`Tracker::missed`]). True when the
    /// state changed, which sends the stream event.
    pub fn observe(&mut self, seen: Seen, now: u64) -> bool {
        if self.waiting(now).is_none() {
            self.browser = None;
        }
        let missed = std::mem::replace(&mut self.missed, false);
        let phase = match seen.phase {
            None if self.prepared.is_none() && self.browser.is_some() => {
                return self.show_browser(now);
            }
            None if self.prepared.is_some() && !missed => {
                self.missed = true;
                return false;
            }
            None => return self.clear(now),
            Some(Phase::Initialized | Phase::Launched) => StreamPhase::Starting,
            Some(Phase::Active) => {
                let there = seen.client_idle.is_some_and(|idle| idle < CLIENT_GONE);
                if there {
                    self.streamed = true;
                    StreamPhase::Streaming
                } else if self.streamed {
                    StreamPhase::Grace
                } else {
                    StreamPhase::Starting
                }
            }
        };
        let prepared = self.prepared.as_ref();
        let device = prepared.and_then(|p| p.device.as_deref());
        let next = StreamState {
            state: phase.into(),
            device: device.map(str::to_owned),
            app_id: prepared.map(|p| p.app_id),
            since: self.state.since,
            mode: prepared.map(|p| p.mode.clone()),
            codec: seen.codec.map(Into::into),
            lets_in: prepared.is_some_and(|p| p.lets_in),
            hdr: prepared.is_some_and(|p| p.hdr),
            beside: self.beside_of(device),
        };
        self.replace(next, now)
    }

    /// The device beside the one that plays is `guest` now. True when the
    /// state changed.
    pub fn beside(&mut self, guest: Option<Guest>) -> bool {
        let changed = self.state.beside != guest;
        self.state.beside = guest;
        changed
    }

    /// The device beside the one that plays, if that is still `device`.
    fn beside_of(&self, device: Option<&str>) -> Option<Guest> {
        let same = self.state.device.as_deref() == device;
        self.state.beside.clone().filter(|_| same)
    }

    /// `since` moves with a change of state or device only.
    fn replace(&mut self, mut next: StreamState, now: u64) -> bool {
        if next.state != self.state.state || next.device != self.state.device {
            next.since = now;
        }
        let changed = next != self.state;
        self.state = next;
        changed
    }
}

/// Whether the stream session's grace is over: the client of an active
/// stream has been gone for `grace` (`None`: never over).
pub fn grace_over(seen: &Seen, grace: Option<Duration>) -> bool {
    match (seen.phase, seen.client_idle, grace) {
        (Some(Phase::Active), Some(idle), Some(grace)) => idle >= grace,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepared(device: &str) -> Prepared {
        Prepared {
            device: Some(device.to_owned()),
            app_id: 1,
            mode: Mode {
                width: 1280,
                height: 800,
                fps: 60,
                fps_millihz: None,
            },
            lets_in: false,
            hdr: false,
        }
    }

    #[test]
    fn a_launch_holds_the_session_from_its_answer_for_a_while_only() {
        podstage_testkit::covers!("F-HST-08");
        let hold = HOLD.as_secs();
        let mut t = Tracker::new(100, HOLD);
        t.take(prepared("steamdeck"), 100);
        // The engine took a minute to launch.
        t.hold(160);
        let launched = Some(Phase::Launched);
        let other = Admission::InUse("another device streams this session");
        assert_eq!(t.admit(Some("tablet"), launched, 160 + hold - 1), other);
        assert_eq!(t.admit(Some("steamdeck"), launched, 161), Admission::Resume);
        // Nobody connected: its device and, after the hold, any device
        // resume the launched session.
        let late = 160 + hold * 10;
        assert_eq!(
            t.admit(Some("steamdeck"), launched, late),
            Admission::Resume
        );
        assert_eq!(
            t.admit(Some("tablet"), launched, 160 + hold),
            Admission::Resume
        );
        assert_eq!(
            t.admit(Some("tablet"), Some(Phase::Initialized), 101),
            Admission::InUse("a launch of this session is under way")
        );
        assert_eq!(t.admit(Some("tablet"), None, 101), Admission::Launch);
    }

    #[test]
    fn a_streaming_device_holds_the_session_until_it_goes() {
        podstage_testkit::covers!("F-HST-08", "F-HST-11");
        let mut t = Tracker::new(100, HOLD);
        t.take(prepared("steamdeck"), 100);
        let mut seen = Seen {
            phase: Some(Phase::Active),
            client_idle: Some(Duration::ZERO),
            codec: Some(Codec::Hevc),
        };
        assert!(t.observe(seen, 101));
        assert_eq!(t.phase(), StreamPhase::Streaming);
        let later = 100 + HOLD.as_secs() * 10;
        let active = Some(Phase::Active);
        let other = Admission::InUse("another device streams this session");
        assert_eq!(t.admit(Some("tablet"), active, later), other);
        seen.client_idle = Some(CLIENT_GONE);
        assert!(t.observe(seen, later));
        assert_eq!(t.phase(), StreamPhase::Grace);
        assert_eq!(t.state().since, later);
        assert_eq!(t.admit(Some("tablet"), active, later), Admission::Resume);
    }

    /// The library takes its session out and puts it back while a client
    /// starts the streams; one look in that moment finds no session. Only
    /// a second look in a row without one ends the stream state: dropped
    /// at once, the device would no longer hold the session it streams.
    #[test]
    fn one_look_without_a_session_keeps_the_device_two_end_it() {
        podstage_testkit::covers!("F-HST-08", "F-HST-11");
        let mut t = Tracker::new(100, HOLD);
        t.take(prepared("steamdeck"), 100);
        let streaming = Seen {
            phase: Some(Phase::Active),
            client_idle: Some(Duration::ZERO),
            codec: Some(Codec::Hevc),
        };
        let none = Seen {
            phase: None,
            client_idle: None,
            codec: None,
        };
        t.observe(streaming, 101);
        assert!(!t.observe(none, 102), "one look without a session");
        assert_eq!(t.phase(), StreamPhase::Streaming);
        assert_eq!(t.prepared(), Some(&prepared("steamdeck")));
        // Back: the next miss is again a first one.
        assert!(!t.observe(streaming, 103));
        assert!(!t.observe(none, 104));
        assert_eq!(t.phase(), StreamPhase::Streaming);
        assert!(t.observe(none, 105), "the second look in a row");
        assert_eq!(t.phase(), StreamPhase::Idle);
        assert_eq!(t.prepared(), None);
    }

    #[test]
    fn grace_is_over_after_its_time_only_and_never_at_zero() {
        podstage_testkit::covers!("F-HST-11");
        let seen = |idle: u64| Seen {
            phase: Some(Phase::Active),
            client_idle: Some(Duration::from_secs(idle)),
            codec: None,
        };
        let grace = Some(Duration::from_secs(60));
        assert!(!grace_over(&seen(59), grace));
        assert!(grace_over(&seen(60), grace));
        assert!(!grace_over(&seen(u64::MAX / 2), None));
    }
}
