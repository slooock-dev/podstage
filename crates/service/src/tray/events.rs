//! What the tray tells besides the ends of sessions and starts
//! ([`super::notices`]): a device asking for access, a waiting pairing, a
//! stream starting or dropping, a setup check that newly fails, the
//! session image having become ready. Each once per event, decided from
//! consecutive reads; what holds at the first read is shown, not told.
//!
//! A game can write its session's `stream.json`. The stream notices are
//! therefore bounded in time as well ([`STREAM_QUIET`]): without that,
//! a file that flips raises one notice per read.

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

/// The least time between two notices of one sandbox's stream of the same
/// kind, start or drop; a start that answers a told drop passes anyway, so
/// the last notice does not call a running stream disconnected. With drops
/// bounded, a sandbox raises at most one drop and two starts in it. A real
/// change inside it is not told; the menu shows it.
const STREAM_QUIET: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamNotice {
    Started,
    Dropped,
}

/// The stream notices of one sandbox still inside [`STREAM_QUIET`].
struct StreamTold {
    last: StreamNotice,
    started: Option<Instant>,
    dropped: Option<Instant>,
}

impl StreamTold {
    fn young(at: Option<Instant>, now: Instant) -> bool {
        at.is_some_and(|t| now.saturating_duration_since(t) < STREAM_QUIET)
    }

    /// Records a notice of `kind` at `now` when it may be told.
    fn tell(&mut self, kind: StreamNotice, now: Instant) -> bool {
        let answers_drop = kind == StreamNotice::Started && self.last == StreamNotice::Dropped;
        let at = match kind {
            StreamNotice::Started => &mut self.started,
            StreamNotice::Dropped => &mut self.dropped,
        };
        if Self::young(*at, now) && !answers_drop {
            return false;
        }
        *at = Some(now);
        self.last = kind;
        true
    }
}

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
    /// The sandboxes whose stream runs, with the holding device's name,
    /// None before the first look. A stream runs from `Streaming` until it
    /// is idle, waits in the grace or its session is gone: a resume passes
    /// `Starting` and stays the same stream.
    live: Option<BTreeMap<Sid, Option<String>>>,
    /// The stream notices per sandbox, while one is younger than
    /// [`STREAM_QUIET`].
    stream_told: BTreeMap<Sid, StreamTold>,
    /// The ids of the checks told or failing at the first run, until each
    /// passes; None before the first run.
    failing: Option<BTreeSet<String>>,
    /// The head waited for the image and was not told ready yet.
    waited: bool,
    /// A failed build of the image stands; None before the first read.
    image_failed: Option<bool>,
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
        if let Some(streams) = &extras.streams {
            self.stream_changes(streams, lang, now, &mut out);
        }
        if self.image_failed.replace(extras.image_failed) == Some(false) && extras.image_failed {
            out.push(Notice::text(lang, model::image_failed(lang)).on_click(WebPage::Setup));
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

    /// Follows each stream of `streams` and adds the notices of the ones
    /// that started or dropped to `out`.
    fn stream_changes(
        &mut self,
        streams: &Streams,
        lang: &str,
        at: Instant,
        out: &mut Vec<Notice>,
    ) {
        let first = self.live.is_none();
        let live = self.live.get_or_insert_default();
        live.retain(|sid, _| streams.contains_key(sid));
        self.stream_told
            .retain(|_, t| StreamTold::young(t.started, at) || StreamTold::young(t.dropped, at));
        for (sid, s) in streams {
            let (kind, device) = match s.state.known() {
                Some(StreamPhase::Streaming) => {
                    let was = live.get(sid);
                    let other = matches!(
                        (was, &s.device),
                        (Some(Some(a)), Some(b)) if a != b
                    );
                    let started = was.is_none() || other;
                    // A name that did not resolve leaves the known one.
                    let device = s.device.clone().or_else(|| was.cloned().flatten());
                    live.insert(sid.clone(), device.clone());
                    if !started || first {
                        continue;
                    }
                    (StreamNotice::Started, device)
                }
                Some(StreamPhase::Grace) => match live.remove(sid) {
                    Some(device) => (StreamNotice::Dropped, device),
                    None => continue,
                },
                Some(StreamPhase::Idle) => {
                    live.remove(sid);
                    continue;
                }
                // Starting, or a phase this build does not know: no news.
                _ => continue,
            };
            let told = self.stream_told.entry(sid.clone()).or_insert(StreamTold {
                last: kind,
                started: None,
                dropped: None,
            });
            if told.tell(kind, at) {
                out.push(stream_notice(sid, kind, device, lang));
            }
        }
    }
}

/// The notice of a new access request: the device's name and address, and
/// the number to compare; a click opens the Devices page with the answer.
fn asks(r: &PendingDevice, lang: &str) -> Notice {
    if r.handover {
        let body = [
            tr(
                lang,
                "Hand the devices of this PC over to podstage on '{name}' ({address})?",
                &[("name", &r.name), ("address", &r.address)],
            ),
            tr(
                lang,
                "Allow only if '{name}' shows {check}.",
                &[("name", &r.name), ("check", &r.check.to_string())],
            ),
        ];
        return Notice::text(lang, body.join("\n")).on_click(WebPage::Devices);
    }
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
fn stream_notice(sid: &Sid, kind: StreamNotice, device: Option<String>, lang: &str) -> Notice {
    let device = device.unwrap_or_else(|| tr(lang, "A device", &[]));
    let values = [("device", device.as_str()), ("name", sid.as_str())];
    let body = match kind {
        StreamNotice::Started => tr(lang, "{device} started streaming '{name}'.", &values),
        StreamNotice::Dropped => tr(
            lang,
            "{device} disconnected; the session of '{name}' keeps running.",
            &values,
        ),
    };
    Notice::text(lang, body).on_click(WebPage::Session)
}
