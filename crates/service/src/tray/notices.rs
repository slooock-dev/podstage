//! What the tray tells the person, decided from consecutive states.
//!
//! - A session that ended on its own is held and reported by the first
//!   state read at least [`HOLD`] after it was seen gone, unless its
//!   sandbox runs again by then (a restart) or a stop through the API was
//!   noted for it. While one is held, [`Notices::holding`] tells the tray
//!   when to read once more, so the end is told even when nothing else
//!   reads. A failed read hands out no state, so a failure is never read
//!   as an end (R-UI-03). A click on the notice opens the Sessions page.
//! - A stop from any surface passes the one way into the route table, which
//!   notes it in the [`StopLog`] with its job; the end it causes is the
//!   person's own and stays silent. A note is dropped once its job ended
//!   and the sandbox runs (the stop did not end that session, or a new one
//!   started), so a later end of the sandbox is reported.
//! - A start job that ended is looked up in the job store once: failed is a
//!   notice with the sentence of its code, or its error where the code has
//!   none (that detail is English), blocked opens the Sessions page when the
//!   tray started it, done says nothing. The failure of a start the tray
//!   made answers the person's own choice ([`Told::Answer`]). Only running sessions count for
//!   "ended": a reserved one that is cleared is a start that did not
//!   happen, which its job reports.
//!
//! Nothing here keeps a set that grows with the service's life: notes are
//! one per sandbox, the tray's own starts leave once seen ending.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use podstage_core::i18n::{code_sentence, tr};
use podstage_core::session::hostlink::no_codec;
use podstage_proto::api::limits::STATE_CACHE_MS;
use podstage_proto::api::{Job, JobKind, JobState, SessionStatus, State, WebPage};
use podstage_proto::{Code, Sid};

/// How long a session seen gone is held before its end is reported: one
/// build of the state, so the end is told by the next state built after
/// the one that showed it, and a restart in between is not announced.
pub const HOLD: Duration = Duration::from_millis(STATE_CACHE_MS);

/// The sandboxes whose session a stop through the API is ending, with the
/// stop job's id. Filled by the one way into the route table, read by the
/// tray's [`Notices`]. One note per sandbox.
#[derive(Default)]
pub struct StopLog {
    notes: Mutex<BTreeMap<Sid, String>>,
}

impl StopLog {
    pub fn note(&self, sid: Sid, job: String) {
        self.notes().insert(sid, job);
    }

    fn notes(&self) -> std::sync::MutexGuard<'_, BTreeMap<Sid, String>> {
        self.notes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take(&self, sid: &Sid) -> bool {
        self.notes().remove(sid).is_some()
    }

    /// Drops the notes of sandboxes that run in `now` while their stop job
    /// no longer runs.
    fn settle(&self, now: &State, running: &BTreeSet<Sid>) {
        self.notes().retain(|sid, job| {
            let stopping = now
                .jobs
                .iter()
                .any(|j| &j.id == job && j.state == JobState::Running);
            stopping || !running.contains(sid)
        });
    }
}

/// One thing to tell: a title line and a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub summary: String,
    pub body: String,
    /// The web page a click on the notice opens; None opens nothing.
    pub page: Option<WebPage>,
}

impl Notice {
    /// A notice of the title "podstage" with `body`.
    pub fn text(lang: &str, body: String) -> Notice {
        Notice {
            summary: tr(lang, "podstage", &[]),
            body,
            page: None,
        }
    }

    /// The notice with `page` opened by a click on it.
    pub fn on_click(self, page: WebPage) -> Notice {
        Notice {
            page: Some(page),
            ..self
        }
    }
}

/// What a state brings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    Notice(Notice),
    /// Told even with the notices off: what a start the tray made came to.
    Answer(Notice),
    /// The web UI on a page: a start the tray made needs an answer.
    Open(WebPage),
}

/// The tracker: feed it every new state in order.
#[derive(Default)]
pub struct Notices {
    previous: Option<State>,
    /// Sandboxes seen gone, not yet reported, with the time they were.
    held: BTreeMap<Sid, Instant>,
    /// Counts the sessions put on hold, so each hold asks for its read once.
    holds: u64,
    /// Start jobs the tray made itself, until seen ending.
    own_starts: BTreeSet<String>,
}

/// The sandboxes of running sessions of this version.
fn running(state: &State) -> BTreeSet<Sid> {
    state
        .sessions
        .iter()
        .filter(|s| !s.foreign && s.status != SessionStatus::Reserved)
        .filter_map(|s| s.sandbox.clone())
        .collect()
}

fn job_running(state: &State, id: &str) -> bool {
    state
        .jobs
        .iter()
        .any(|j| j.id == id && j.state == JobState::Running)
}

impl Notices {
    pub fn new() -> Notices {
        Notices::default()
    }

    /// While a session is held: the count of holds so far and the newest
    /// hold's start. A state read [`HOLD`] after that start reports every
    /// held session or finds it running again.
    pub fn holding(&self) -> Option<(u64, Instant)> {
        self.held.values().max().map(|since| (self.holds, *since))
    }

    /// The tray started job `id` itself: a blocked end opens the Sessions
    /// page instead of passing silently.
    pub fn started(&mut self, id: String) {
        self.own_starts.insert(id);
    }

    /// What `now`, read at `at`, brings. `job` looks a job up in the store.
    /// The first state only becomes the reference: nothing ended before
    /// the tray looked.
    pub fn observe(
        &mut self,
        now: &State,
        at: Instant,
        stops: &StopLog,
        job: &dyn Fn(&str) -> Option<Job>,
        lang: &str,
    ) -> Vec<Told> {
        let mut out = Vec::new();
        let here = running(now);
        stops.settle(now, &here);
        let Some(before) = self.previous.replace(now.clone()) else {
            return out;
        };

        // A held session reports once the hold passed, when it is still
        // gone and nobody stopped it; running again, it was a restart.
        let held = std::mem::take(&mut self.held);
        for (sid, since) in held {
            if here.contains(&sid) || stops.take(&sid) {
                continue;
            }
            if at.saturating_duration_since(since) < HOLD {
                self.held.insert(sid, since);
                continue;
            }
            let body = tr(
                lang,
                "The session of '{name}' ended.",
                &[("name", sid.as_str())],
            );
            out.push(Told::Notice(
                Notice::text(lang, body).on_click(WebPage::Session),
            ));
        }
        for sid in running(&before).difference(&here) {
            if !stops.take(sid) {
                self.held.insert(sid.clone(), at);
                self.holds += 1;
            }
        }

        // Start jobs that ended since: the ones running before, and the
        // tray's own, which may have started and ended between two states.
        let mut ended: BTreeSet<String> = before
            .jobs
            .iter()
            .filter(|j| j.kind == JobKind::PlayStart && j.state == JobState::Running)
            .map(|j| j.id.clone())
            .collect();
        ended.extend(self.own_starts.iter().cloned());
        for id in ended {
            if job_running(now, &id) {
                continue;
            }
            let own = self.own_starts.remove(&id);
            match job(&id) {
                Some(j) if j.state == JobState::Failed => {
                    let notice = failed_start(&j, lang);
                    out.push(if own {
                        Told::Answer(notice)
                    } else {
                        Told::Notice(notice)
                    });
                }
                Some(j) if j.state == JobState::Blocked && own => {
                    out.push(Told::Open(WebPage::Session));
                }
                Some(j) if j.state == JobState::Running => {
                    // Listed after this state was built: still to come.
                    if own {
                        self.own_starts.insert(id);
                    }
                }
                _ => {}
            }
        }
        out
    }
}

/// The notice of a failed start: the sentence of its code, else its
/// detail. A streamer that probed no codec words the probe's cause
/// instead: its code's sentence names the vendor gate and would send the
/// user to the vendor override.
fn failed_start(job: &Job, lang: &str) -> Notice {
    let name = job.sandbox.as_ref().map_or("", Sid::as_str);
    if let Some(problem) = no_codec::problem(&job.extra) {
        return Notice::text(lang, no_codec::sentence(lang, name, &problem))
            .on_click(WebPage::Session);
    }
    let error = reason(lang, job.code, job.error.as_deref().unwrap_or_default());
    let body = match error {
        Some(error) => tr(
            lang,
            "The start of '{name}' failed: {error}",
            &[("name", name), ("error", &error)],
        ),
        None => tr(lang, "The start of '{name}' failed.", &[("name", name)]),
    };
    Notice::text(lang, body).on_click(WebPage::Session)
}

/// Why something failed, in `lang`: the sentence the web UI shows for
/// `code` ([`code_sentence`]), else the service's `detail`, which is
/// English; None for neither.
pub(crate) fn reason(lang: &str, code: Option<Code>, detail: &str) -> Option<String> {
    code.and_then(|c| code_sentence(lang, c))
        .or_else(|| (!detail.is_empty()).then(|| detail.to_owned()))
}

#[cfg(test)]
mod tests {
    use podstage_proto::host::{Open, ProbeCause, ProbeProblem};

    use super::*;

    #[test]
    fn test_a_reason_is_the_code_sentence_else_the_detail() {
        podstage_testkit::covers!("F-TRY-01");
        assert_eq!(
            reason("en", Some(Code::ImageMissing), "detail").as_deref(),
            Some(
                "The streaming image is missing or outdated. Build it, then start the session again."
            )
        );
        assert_eq!(
            reason("de", Some(Code::ImageMissing), "detail").as_deref(),
            Some(
                "Das Streaming-Image fehlt oder ist veraltet. Image bauen, dann die Session neu starten."
            )
        );
        assert_eq!(
            reason("de", Some(Code::Internal), "an English detail").as_deref(),
            Some("an English detail")
        );
        assert_eq!(reason("en", None, "a detail").as_deref(), Some("a detail"));
        assert_eq!(reason("en", Some(Code::Internal), ""), None);
    }

    /// A failed start's job as the board keeps it: the refusal as it
    /// crosses to a client.
    fn failed(sid: &Sid, e: podstage_core::error::Error) -> Job {
        let e = podstage_proto::codes::ApiError::from(e);
        Job {
            id: "j1".into(),
            lane: format!("session:{sid}"),
            kind: JobKind::PlayStart,
            sandbox: Some(sid.clone()),
            state: JobState::Failed,
            progress: None,
            log: Vec::new(),
            result: None,
            blockers: Vec::new(),
            error: Some(e.detail),
            code: Some(e.code),
            extra: e.extra,
            started: 1,
            finished: Some(2),
        }
    }

    #[test]
    fn test_a_start_whose_streamer_probed_no_codec_names_the_cause() {
        podstage_testkit::covers!("F-TRY-01", "F-SES-01");
        let sid = Sid::parse("stream-a").unwrap();
        let device = ProbeProblem {
            cause: ProbeCause::GpuDevice.into(),
            detail: "Vulkan: Failed to initialize Vulkan: vkCreateDevice failed: \
                     ERROR_OUT_OF_DEVICE_MEMORY"
                .into(),
        };
        let job = failed(&sid, no_codec::refusal(&sid, Some(&device)));
        let n = failed_start(&job, "en");
        assert_eq!(
            n.body,
            "stream-a cannot stream: the GPU device could not be opened, another program may hold its memory."
        );
        assert_eq!(n.page, Some(WebPage::Session));
        assert_eq!(
            failed_start(&job, "de").body,
            "stream-a kann nicht streamen: Das GPU-Gerät ließ sich nicht öffnen, womöglich belegt ein anderes Programm seinen Speicher."
        );
        // A streamer without a probe: no encoder, still not the vendor gate.
        let job = failed(&sid, no_codec::refusal(&sid, None));
        assert_eq!(
            failed_start(&job, "en").body,
            "stream-a cannot stream: the GPU offers no video encoder podstage uses."
        );
        // A cause this build does not know: the failed check with its line.
        let newer = ProbeProblem {
            cause: Open::Unknown("gpu_lost".into()),
            detail: "Vulkan: device lost".into(),
        };
        let job = failed(&sid, no_codec::refusal(&sid, Some(&newer)));
        assert_eq!(
            failed_start(&job, "de").body,
            "stream-a kann nicht streamen: Eine GPU-Prüfung seines Streamers ist fehlgeschlagen (Vulkan: device lost)."
        );
        // The vendor gate's gpu_unknown keeps its sentence.
        let gate = podstage_core::error::Error::new(Code::GpuUnknown, "no GPU of a known vendor");
        assert_eq!(
            failed_start(&failed(&sid, gate), "en").body,
            "The start of 'stream-a' failed: No GPU of a known vendor was found."
        );
    }
}
