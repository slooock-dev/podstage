//! *Wake up* for a PC that does not answer and told this device what wakes
//! it (F-CLT-14): magic packets for this PC alone, then a wait that its
//! answer, Cancel or [`WAIT_MS`] ends. Only a press leads here: a start of
//! the client and a silent PC send nothing.

use std::time::Duration;

use podstage_proto::Mac;
use podstage_sdlui::widgets::color;
use podstage_sdlui::{Action, Frame, tr};

use super::pc::{Key, Pc};
use super::{App, Msg, Overlay, Unreachable, dialog};
use crate::contact;

/// How long the PC is waited for.
const WAIT_MS: u64 = 60_000;
/// A broadcast is never sent again when it is lost, as happens over Wi-Fi.
const PACKETS: usize = 3;
/// Between two packets, and between an unanswered look and the next one.
const PAUSE_MS: u64 = 1000;
/// How long one look for the PC may take. A connection opened while it
/// slept hears nothing for longer and longer pauses after it woke.
const LOOK: Duration = Duration::from_secs(5);

/// The wait for a PC that was woken.
pub struct Wake {
    pub(super) host: Key,
    mac: Mac,
    end_ms: u64,
    shown_s: u64,
    /// The packets still to send, and when the next is due.
    packets: usize,
    packet_ms: u64,
    /// When the PC is looked for next; none while it is.
    look_ms: Option<u64>,
}

impl App {
    /// `pc` gives no answer at all, and what wakes it is known.
    pub(super) fn can_wake(&self, pc: &Pc) -> bool {
        pc.silent && pc.changed.is_none() && !pc.plain && self.state.wake_of(&pc.base).is_some()
    }

    /// Host `key` is woken and waited for. The ticks do both.
    pub(super) fn wake(&mut self, key: Key) {
        let now = self.now_ms;
        let Some(pc) = self.pc_mut(key) else { return };
        pc.unwoken = false;
        let base = pc.base.clone();
        let Some(mac) = self.state.wake_of(&base) else {
            return;
        };
        self.open(Overlay::Wake(Wake {
            host: key,
            mac,
            end_ms: now + WAIT_MS,
            shown_s: WAIT_MS / 1000,
            packets: PACKETS,
            packet_ms: now,
            look_ms: Some(now + PAUSE_MS),
        }));
    }

    /// Runs the wait. True when the picture changed.
    pub(super) fn tick_wake(&mut self) -> bool {
        let now = self.now_ms;
        let Some(Overlay::Wake(wait)) = &mut self.overlay else {
            return false;
        };
        if now >= wait.end_ms {
            self.end_wake(true);
            return true;
        }
        if wait.packets > 0 && now >= wait.packet_ms {
            wait.packets -= 1;
            wait.packet_ms = now + PAUSE_MS;
            (self.env.wake)(wait.mac);
        }
        let left = (wait.end_ms - now).div_ceil(1000);
        let counted = std::mem::replace(&mut wait.shown_s, left) != left;
        if wait.look_ms.is_some_and(|at| now >= at) {
            wait.look_ms = None;
            let host = wait.host;
            self.look_for(host);
        }
        counted
    }

    fn look_for(&self, key: Key) {
        let Some(client) = self.pc(key).and_then(|pc| pc.client.clone()) else {
            return;
        };
        let client = client.with_timeout(LOOK);
        self.ask(key, move || Msg::Hello(contact::greet(&client, None)));
    }

    /// Host `key` was asked and did not say hello: it is looked for again.
    pub(super) fn looked(&mut self, key: Key) {
        let next = self.now_ms + PAUSE_MS;
        if let Some(Overlay::Wake(wait)) = &mut self.overlay
            && wait.host == key
        {
            wait.look_ms = Some(next);
        }
    }

    /// Host `key`, whose last call failed, is still waited for. One that
    /// answers, but not as the host of its certificate, is awake: the wait
    /// ends here.
    pub(super) fn still_waits(&mut self, key: Key) -> bool {
        if !matches!(&self.overlay, Some(Overlay::Wake(wait)) if wait.host == key) {
            return false;
        }
        let sleeps = self.pc(key).is_some_and(|pc| self.can_wake(pc));
        if !sleeps {
            self.close_overlay();
        }
        sleeps
    }

    /// Leaves the wait for where it began, with the line that it was in vain
    /// if it was. A late answer is met there as any other.
    fn end_wake(&mut self, in_vain: bool) {
        let Some(Overlay::Wake(wait)) = &self.overlay else {
            return;
        };
        let host = wait.host;
        if let Some(pc) = self.pc_mut(host) {
            pc.unwoken = in_vain;
        }
        if self.several() && !self.is_on(host) {
            self.close_overlay();
        } else {
            self.open(Overlay::Unreachable(Unreachable::new(self.now_ms, true)));
        }
    }

    pub(super) fn on_wake(&mut self, a: &Action) {
        if matches!(a, Action::Confirm | Action::Back) {
            self.end_wake(false);
        }
    }

    /// The line of a PC that does not answer.
    pub(super) fn silent_line(&self, pc: &Pc) -> (String, color::Color) {
        match self.unwoken_line(pc) {
            Some(line) => (line, color::WARNING),
            None => (tr(self.lang(), "Not reachable", &[]), color::SECONDARY),
        }
    }

    /// What to check after a wait in vain.
    pub(super) fn unwoken_line(&self, pc: &Pc) -> Option<String> {
        pc.unwoken.then(|| {
            tr(
                self.lang(),
                "The PC did not wake up: check its power, that it is in the same network, and wake-on-LAN in its network settings and firmware.",
                &[],
            )
        })
    }

    pub(super) fn view_wake(&self, wait: &Wake, f: &mut Frame) {
        let lang = self.lang();
        let Some(pc) = self.pc(wait.host) else { return };
        let title = tr(lang, "Waking up {host}", &[("host", &self.pc_name(pc))]);
        let left = wait.shown_s.to_string();
        let text = tr(lang, "Waiting for its answer, {s} s left", &[("s", &left)]);
        let labels = [tr(lang, "Cancel", &[])];
        dialog(f, &title, &[(text, color::TEXT)], &labels, 0, false);
    }
}
