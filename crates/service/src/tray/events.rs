//! What the tray tells besides the ends of sessions and starts
//! ([`super::notices`]): a device asking for access, a waiting pairing, a
//! stream starting or dropping, a setup check that newly fails, the
//! session image having become ready. Each once per event, decided from
//! consecutive reads; what holds at the first read is shown, not told.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use podstage_core::i18n::tr;
use podstage_proto::Sid;
use podstage_proto::api::{SessionStream, WebPage};
use podstage_proto::host::StreamPhase;

use super::model::{self, Extras, PendingDevice};
use super::notices::Notice;
use super::run::Checked;

/// The stream of each running session.
pub type Streams = BTreeMap<Sid, SessionStream>;

/// The least time between two pairing notices.
const PAIRING_QUIET: Duration = Duration::from_secs(60);

/// The trackers. Each holds only what the last read showed, so nothing
/// grows with the service's life.
#[derive(Default)]
pub struct Events {
    /// The ids of the access requests seen, None before the first read.
    asked: Option<BTreeSet<String>>,
    /// Whether a pairing waited, None before the first read.
    pairing: Option<bool>,
    /// The last pairing notice.
    pairing_told: Option<Instant>,
    streams: Option<Streams>,
    /// The ids of the checks told or failing at the first run, until each
    /// passes; None before the first run.
    failing: Option<BTreeSet<String>>,
    /// The head waited for the image and was not told ready yet.
    waited: bool,
    /// Notices of doctor runs, handed out with the next read's.
    queued: Vec<Notice>,
}

impl Events {
    pub fn new() -> Events {
        Events::default()
    }

    /// A doctor run's result; its notices come with the next
    /// [`Events::observe`]. A check that only warns did not pass.
    pub fn checked(&mut self, checked: &Checked, lang: &str) {
        let unpassed = |id: &String| {
            checked.failed.iter().any(|(f, _)| f == id) || checked.warned.contains(id)
        };
        let first = self.failing.is_none();
        let told = self.failing.get_or_insert_default();
        told.retain(unpassed);
        for (id, name) in &checked.failed {
            if told.insert(id.clone()) && !first {
                let body = tr(lang, "Setup check failed: {name}", &[("name", name)]);
                self.queued
                    .push(Notice::text(lang, body).on_click(WebPage::Setup));
            }
        }
    }

    /// What the read `extras` brings.
    pub fn observe(&mut self, extras: &Extras, lang: &str) -> Vec<Notice> {
        self.observe_at(extras, lang, Instant::now())
    }

    /// [`Events::observe`] with the time of the read.
    pub fn observe_at(&mut self, extras: &Extras, lang: &str, now: Instant) -> Vec<Notice> {
        let mut out = std::mem::take(&mut self.queued);
        let ids: BTreeSet<String> = extras.requests.iter().map(|r| r.id.clone()).collect();
        if let Some(seen) = self.asked.replace(ids) {
            let new = extras.requests.iter().filter(|r| !seen.contains(&r.id));
            out.extend(new.map(|r| asks(r, lang)));
        }
        // One notice per waiting period and quiet time, never one per
        // request: any host on the LAN can replace its request at will.
        if self.pairing.replace(!extras.pairing.is_empty()) == Some(false)
            && let Some(first) = extras.pairing.first()
            && self
                .pairing_told
                .is_none_or(|told| now.saturating_duration_since(told) >= PAIRING_QUIET)
        {
            self.pairing_told = Some(now);
            out.push(
                Notice::text(lang, model::pairing_line(first, lang)).on_click(WebPage::Devices),
            );
        }
        if let Some(now) = &extras.streams
            && let Some(before) = self.streams.replace(now.clone())
        {
            out.extend(
                now.iter()
                    .filter_map(|(sid, s)| stream_change(sid, before.get(sid), s, lang)),
            );
        }
        if extras.no_image {
            self.waited = true;
        } else if self.waited && extras.head_up {
            self.waited = false;
            let body = tr(lang, "Ready to stream", &[]);
            out.push(Notice::text(lang, body).on_click(WebPage::Session));
        }
        out
    }
}

/// The notice of a new access request: the device's name and address, and
/// the number to compare; a click opens the Devices page with the answer.
fn asks(r: &PendingDevice, lang: &str) -> Notice {
    let body = [
        tr(
            lang,
            "Allow device '{name}' ({address})?",
            &[("name", &r.name), ("address", &r.address)],
        ),
        tr(
            lang,
            "Allow only if the device shows {check}.",
            &[("check", &r.check.to_string())],
        ),
    ];
    Notice::text(lang, body.join("\n")).on_click(WebPage::Devices)
}

/// A device starting to stream `sid`, or its stream dropping while the
/// session waits for it in the grace.
fn stream_change(
    sid: &Sid,
    before: Option<&SessionStream>,
    now: &SessionStream,
    lang: &str,
) -> Option<Notice> {
    let streaming = |s: &SessionStream| s.state.known() == Some(StreamPhase::Streaming);
    let was = before.filter(|s| streaming(s));
    let name =
        |device: &Option<String>| device.clone().unwrap_or_else(|| tr(lang, "A device", &[]));
    let body = if streaming(now) {
        if was.is_some_and(|w| w.device == now.device) {
            return None;
        }
        tr(
            lang,
            "{device} started streaming '{name}'.",
            &[("device", &name(&now.device)), ("name", sid.as_str())],
        )
    } else if now.state.known() == Some(StreamPhase::Grace) {
        tr(
            lang,
            "{device} disconnected; the session of '{name}' keeps running.",
            &[("device", &name(&was?.device)), ("name", sid.as_str())],
        )
    } else {
        return None;
    };
    Some(Notice::text(lang, body).on_click(WebPage::Session))
}
