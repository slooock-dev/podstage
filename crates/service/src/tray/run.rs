//! The tray's logic on the service's runtime: it keeps the model current,
//! runs what an entry asks for, and decides the notices. The item on the
//! session bus is [`super::bus`].
//!
//! A waiting Moonlight pairing comes from the companion, which asks the
//! head while this runs and touches when it changes.
//!
//! The tray has no timer at rest. It reads the state when something tells
//! it to: a state the snapshot built for anyone (a page's poll feeds the
//! tray too, R-UI-03), a job that starts or ends, a served request that
//! changes something (a device asking for access, a setting), a change the
//! companion saw (a stream, a pairing, the image), the menu
//! about to open, an entry chosen. One wake exists, and only while a
//! session that ended is held ([`Notices::holding`]): one read after the
//! hold, built past the cache, so the end is told without anyone reading
//! again. Should that build fail, the end waits for the next read.
//!
//! At its start the tray runs the doctor once, as 0.10 did; a newer doctor
//! run's count (the Setup page's) replaces it. Failed checks ask for
//! attention, warnings only show the Setup entry.
//!
//! With `app.notifications` off nothing is told unasked; what answers an
//! entry the person chose still is, the failure of a start included: the
//! menu closed with the click, so nothing else would show it.

use std::sync::Arc;
use std::time::Duration;

use podstage_core::config::TrayLoad;
use podstage_core::ops;
use podstage_core::ops::settings::Opened;
use podstage_core::podman::renew;
use podstage_core::run::{Caller, Ctx};
use podstage_proto::api::{CheckStatus, DoctorReport, JobKind, State, WebPage};
use podstage_proto::{ApiError, Code, Sid};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use tokio::task::{JoinError, JoinHandle};

use super::events::Events;
use super::menu::Event;
use super::model::{self, Action, Extras, PendingDevice, TrayModel};
use super::notices::{HOLD, Notice, Notices, Told, reason};
use crate::local;
use crate::server::{Bus, Shared};

/// How the tray runs.
pub struct TrayOpts {
    /// The session bus, for the notices and the check that one answers.
    /// The item goes to the bus `ksni` finds, [`Bus::Session`]'s: name that
    /// one here, or the two may differ.
    pub bus: Bus,
    /// The language when the config says `auto`: the environment's, which
    /// `main` reads.
    pub lang: String,
    /// The checks the tray runs once at its start ([`system_doctor`]).
    pub doctor: Doctor,
}

/// What a doctor run found: its failed and warning checks, and when it
/// ended (unix seconds), so a newer run's count replaces an older one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checked {
    pub fails: u32,
    pub warns: u32,
    pub finished: u64,
    /// The failed checks: id and name.
    pub failed: Vec<(String, String)>,
    /// The ids of the warning checks.
    pub warned: Vec<String>,
}

/// Runs the doctor for the tray. Blocks.
pub type Doctor = Arc<dyn Fn(&Ctx) -> Checked + Send + Sync>;

/// Every check of this machine, as `podstage doctor` runs them, through
/// the op the `setup.doctor_run` job calls. Off the `checks` lane on
/// purpose: the checks only read, and the tray's run at its start must
/// not make a doctor run of the Setup page answer `busy`.
pub fn system_doctor() -> Doctor {
    Arc::new(|ctx: &Ctx| checked(&ops::setup::doctor(ctx, Caller::Local, &Quiet)))
}

/// The failed and warning checks of `report`, and when it ended.
fn checked(report: &DoctorReport) -> Checked {
    let of = |status: CheckStatus| report.checks.iter().filter(move |c| c.status == status);
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let failed: Vec<(String, String)> = of(CheckStatus::Fail)
        .map(|c| (c.id.clone(), c.name.clone()))
        .collect();
    let warned: Vec<String> = of(CheckStatus::Warn).map(|c| c.id.clone()).collect();
    Checked {
        fails: count(failed.len()),
        warns: count(warned.len()),
        finished: report.finished,
        failed,
        warned,
    }
}

/// The doctor's progress lines go nowhere: the tray shows the counts.
struct Quiet;

impl podstage_core::run::Progress for Quiet {
    fn step(&self, _line: &str) {}
}

/// Where the tray's logic sends what the item shows and says.
pub trait Outputs: Send {
    /// The model of `state`, once per state applied, after the notices
    /// that state brought.
    fn model(&mut self, state: &State, model: &TrayModel);
    fn notice(&mut self, notice: Notice);
}

/// The tray's logic without its item: reads the state when told to, sends
/// each new model and notice to `out`, runs the entries `events` name, and
/// returns when the service stops. `lang` is the environment's language.
pub async fn drive(
    shared: Arc<Shared>,
    lang: String,
    doctor: Doctor,
    mut out: impl Outputs,
    mut events: mpsc::Receiver<Event>,
) {
    let mut stop = shared.stop_signal();
    let ctx = shared.ctx.clone();
    let mut checking = Some(tokio::task::spawn_blocking(move || doctor(&ctx)));
    // The holds whose read is armed or done, and the armed read's time.
    let mut woken = 0u64;
    let mut wake: Option<tokio::time::Instant> = None;
    let mut states = shared.snapshot.subscribe();
    let mut jobs = shared.jobs.changes();
    let mut touches = shared.touches();
    shared.companion.watch_pairing();
    let mut tray = Tray {
        shared: shared.clone(),
        lang,
        notices: Notices::new(),
        last: None,
        model: None,
        events: Events::new(),
        checked: Checked::default(),
    };
    tray.refresh(&mut out, false).await;
    loop {
        if let Some((holds, since)) = tray.notices.holding()
            && holds != woken
        {
            woken = holds;
            let passed = shared
                .ctx
                .clock
                .monotonic()
                .saturating_duration_since(since);
            wake = Some(tokio::time::Instant::now() + HOLD.saturating_sub(passed) + WAKE_MARGIN);
        }
        tokio::select! {
            _ = crate::discovery::stopped(&mut stop) => break,
            checked = finished(&mut checking) => {
                match checked {
                    Ok(checked) => {
                        let lang = tray.current_lang();
                        tray.take_checked(checked, &lang);
                    }
                    Err(e) => log::warn!("the tray's doctor run failed: {e}"),
                }
                tray.refresh(&mut out, true).await;
            }
            () = sleep_until(wake) => {
                wake = None;
                tray.reread(&mut out).await;
            }
            changed = states.changed() => {
                if changed.is_err() {
                    break;
                }
                let built = states.borrow_and_update().clone();
                if let Some(state) = built {
                    tray.apply(state, false, &mut out).await;
                }
            }
            changed = jobs.changed() => {
                if changed.is_err() {
                    break;
                }
                jobs.borrow_and_update();
                tray.refresh(&mut out, false).await;
            }
            changed = touches.changed() => {
                if changed.is_err() {
                    break;
                }
                touches.borrow_and_update();
                tray.refresh(&mut out, true).await;
            }
            event = events.recv() => match event {
                Some(Event::Shown) => tray.refresh(&mut out, true).await,
                Some(Event::Notice(page)) => tray.open(Some(page), &mut out).await,
                Some(Event::Click(key)) => {
                    tray.click(&key, &mut out).await;
                    tray.refresh(&mut out, true).await;
                    // The click's own call touched; the read above has it.
                    touches.borrow_and_update();
                }
                None => {
                    log::info!("the tray's item ended; the service runs without it");
                    break;
                }
            },
        }
    }
}

struct Tray {
    shared: Arc<Shared>,
    lang: String,
    notices: Notices,
    /// The state the model was made from: a state handed out twice (a read
    /// served from the cache) is applied once.
    last: Option<Arc<State>>,
    model: Option<TrayModel>,
    /// What happens beside the ends of sessions.
    events: Events,
    /// The newest doctor run's count.
    checked: Checked,
}

/// How far past the hold the wake reads: the hold is measured on the
/// context's clock, and a read a moment early would hold again.
const WAKE_MARGIN: Duration = Duration::from_millis(50);

/// The task's result once it ended; never while there is none.
async fn finished<T>(task: &mut Option<JoinHandle<T>>) -> Result<T, JoinError> {
    match task {
        Some(handle) => {
            let result = handle.await;
            *task = None;
            result
        }
        None => std::future::pending().await,
    }
}

/// Returns at `at`; never without one.
async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

impl Tray {
    /// Keeps `checked` when it is no older than the count shown.
    fn take_checked(&mut self, checked: Checked, lang: &str) {
        if checked.finished >= self.checked.finished {
            self.events.checked(&checked, lang);
            self.checked = checked;
        }
    }

    /// Reads the state (built anew only when the cache is stale) and applies
    /// it; `again` reads the rest anew even for the state shown. A failed
    /// read changes nothing.
    async fn refresh(&mut self, out: &mut impl Outputs, again: bool) {
        let shared = self.shared.clone();
        let state =
            tokio::task::spawn_blocking(move || shared.snapshot.get(&shared.ctx, &shared.jobs))
                .await;
        match state {
            Ok(Ok(state)) => self.apply(state, again, out).await,
            Ok(Err(e)) => log::debug!("the tray's read of the state failed: {}", e.detail),
            Err(e) => log::debug!("the tray's read of the state failed: {e}"),
        }
    }

    /// Builds the state anew, past the cache, and applies it: the read
    /// after a hold. A state built inside the hold would still hold the
    /// end and, cached, answer this read. A failed build changes nothing;
    /// the end is then told at the next state read.
    async fn reread(&mut self, out: &mut impl Outputs) {
        let shared = self.shared.clone();
        let state =
            tokio::task::spawn_blocking(move || shared.snapshot.rebuild(&shared.ctx, &shared.jobs))
                .await;
        match state {
            Ok(Ok(state)) => self.apply(state, false, out).await,
            Ok(Err(e)) => log::debug!("the tray's read after a hold failed: {}", e.detail),
            Err(e) => log::debug!("the tray's read after a hold failed: {e}"),
        }
    }

    /// Applies `state`: the notices it brings, then its model. A state
    /// already shown is applied again only with `again`, and then brings no
    /// notice of sessions or jobs: those come from new states only.
    async fn apply(&mut self, state: Arc<State>, again: bool, out: &mut impl Outputs) {
        let fresh = !self.last.as_ref().is_some_and(|l| Arc::ptr_eq(l, &state));
        if !fresh && !again {
            return;
        }
        self.last = Some(state.clone());
        let shared = self.shared.clone();
        let env_lang = self.lang.clone();
        let read = tokio::task::spawn_blocking(move || {
            (extras(&shared), ops::host::language(&shared.ctx, &env_lang))
        })
        .await;
        let Ok(((mut extras, from_job), lang)) = read else {
            return;
        };
        if let Some(checked) = from_job {
            self.take_checked(checked, &lang);
        }
        extras.fails = self.checked.fails;
        extras.warns = self.checked.warns;
        let mut told = Vec::new();
        if fresh {
            let at = self.shared.ctx.clock.monotonic();
            let jobs = self.shared.jobs.clone();
            told = self
                .notices
                .observe(&state, at, &self.shared.stops, &|id| jobs.get(id), &lang);
        }
        told.extend(
            self.events
                .observe(&extras, &lang)
                .into_iter()
                .map(Told::Notice),
        );
        // Off, the trackers still follow, so switching on replays nothing.
        // What the person's own start came to is no unasked notice.
        if extras.quiet {
            told.retain(|t| !matches!(t, Told::Notice(_)));
        }
        for t in told {
            match t {
                Told::Notice(n) | Told::Answer(n) => out.notice(n),
                Told::Open(page) => self.open(Some(page), out).await,
            }
        }
        let model = model::model(&state, &extras, &lang);
        out.model(&state, &model);
        self.model = Some(model);
    }

    /// Runs the action of the entry `key` of the current model. A key the
    /// model does not hold (a click on a menu of an older shape) does
    /// nothing.
    async fn click(&mut self, key: &str, out: &mut impl Outputs) {
        let Some(action) = self
            .model
            .as_ref()
            .and_then(|m| m.find(key))
            .filter(|e| e.enabled)
            .and_then(|e| e.action.clone())
        else {
            return;
        };
        match action {
            Action::Open(page) => self.open(page, out).await,
            Action::Session(sid) => {
                self.open_on(Some(WebPage::Session), Some(sid), out).await;
            }
            Action::Call { route, body } => self.call(route, Vec::new(), body, out).await,
            Action::Allow { request, sandbox } => {
                let body = json!({ "right": "play", "sandboxes": [sandbox] });
                self.call("devices.allow", vec![("request", request)], body, out)
                    .await;
            }
        }
    }

    /// The web UI on `page` in the browser, as a local session.
    async fn open(&mut self, page: Option<WebPage>, out: &mut impl Outputs) {
        self.open_on(page, None, out).await;
    }

    /// [`Tray::open`] with the tab of `sandbox` selected.
    async fn open_on(
        &mut self,
        page: Option<WebPage>,
        sandbox: Option<Sid>,
        out: &mut impl Outputs,
    ) {
        let shared = self.shared.clone();
        let opened = tokio::task::spawn_blocking(move || {
            let (_ticket, url) = local::open_url_on(&shared, page, sandbox)?;
            Ok::<_, podstage_core::error::Error>(ops::settings::open_browser(&shared.ctx, &url))
        })
        .await;
        let why = match opened {
            Ok(Ok(Opened::Started)) => return,
            Ok(Ok(Opened::NotStarted(why))) => why,
            Ok(Err(e)) => e.detail,
            Err(e) => e.to_string(),
        };
        log::warn!("the tray could not open the web UI: {why}");
        let lang = self.current_lang();
        out.notice(Notice::text(
            &lang,
            podstage_core::i18n::tr(&lang, "The web UI could not be opened in the browser.", &[]),
        ));
    }

    /// The route as the local caller. A refusal that asks a question opens
    /// its page: Quit refused because something runs opens the quit
    /// dialog, a blocked start the Sessions page. Any other refusal is a
    /// notice and a log line.
    async fn call(
        &mut self,
        route: &'static str,
        captures: Vec<(&'static str, String)>,
        body: Value,
        out: &mut impl Outputs,
    ) {
        let shared = self.shared.clone();
        let map = match body {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        let called =
            tokio::task::spawn_blocking(move || shared.call_local(route, captures, map)).await;
        let refused = match called {
            Ok(Ok(answer)) => {
                if route == "play.start"
                    && let Some(job) = answer.body.get("job").and_then(Value::as_str)
                {
                    self.notices.started(job.to_owned());
                }
                return;
            }
            Ok(Err(e)) => *e,
            Err(e) => ApiError::new(Code::Internal, e.to_string()),
        };
        match (route, refused.code) {
            ("settings.quit", Code::SessionRunning | Code::Busy) => {
                self.open(Some(WebPage::Quit), out).await;
            }
            ("play.start", Code::Blocked) => self.open(Some(WebPage::Session), out).await,
            _ => {
                log::info!(
                    "the tray's call of {route} was refused: {}: {}",
                    refused.code.as_str(),
                    refused.detail
                );
                let lang = self.current_lang();
                let page = match route {
                    "devices.allow" => WebPage::Devices,
                    _ => WebPage::Session,
                };
                out.notice(Notice::text(&lang, refusal_text(&lang, &refused)).on_click(page));
            }
        }
    }

    fn current_lang(&self) -> String {
        ops::host::language(&self.shared.ctx, &self.lang)
    }
}

/// The sentence of a refusal of the tray's call: the sentence of its
/// code, else the service's detail (English), or one line for a detail
/// that was blanked (`internal`).
fn refusal_text(lang: &str, e: &ApiError) -> String {
    match reason(lang, Some(e.code), &e.detail) {
        Some(why) => podstage_core::i18n::tr(
            lang,
            "The tray's request was refused: {detail}",
            &[("detail", &why)],
        ),
        None => podstage_core::i18n::tr(lang, "The tray's request failed inside the service.", &[]),
    }
}

/// What the tray shows besides `State`, with the count of the newest
/// finished doctor job when one is kept. Blocks: reads files.
fn extras(shared: &Shared) -> (Extras, Option<Checked>) {
    let ctx = &shared.ctx;
    let from_job = shared
        .jobs
        .last_finished(JobKind::SetupDoctorRun)
        .and_then(|job| job.result)
        .and_then(|result| serde_json::from_value::<DoctorReport>(Value::Object(result)).ok())
        .map(|report| checked(&report));
    // While access requests are off, a request left from a failed deny is
    // no question: its Allow would answer `requests_off`. No entry, no
    // notice; the Devices page shows it and can deny it.
    let requests = match ops::devices::requests(ctx, Caller::Local) {
        Ok(list) if list.enabled => list.requests,
        Ok(_) => Vec::new(),
        Err(e) => {
            log::debug!(
                "the tray's read of the access requests failed: {}",
                e.detail
            );
            Vec::new()
        }
    };
    let requests = requests
        .into_iter()
        .map(|r| PendingDevice {
            id: r.id,
            name: r.name,
            address: r.address,
            check: u32::from(r.check),
            handover: r.handover,
        })
        .collect();
    let view = ops::settings::tray_view(ctx);
    let login_tray = view.login_tray;
    // While the window is open: the web UI is the window, open while a
    // local page polls the state.
    let load = match view.tray_load {
        Some(TrayLoad::Always) | None => true,
        Some(TrayLoad::Window) => shared.snapshot.page_open(ctx),
        Some(TrayLoad::Off) => false,
    };
    let extras = Extras {
        fails: 0,
        warns: 0,
        requests,
        pairing: shared.companion.pairing(),
        no_image: shared.companion.image_missing(),
        image_failed: renew::failed(ctx).is_some(),
        login_tray,
        load,
        quiet: !view.notifications,
        streams: shared.companion.streams(),
        head_up: shared.companion.up(),
    };
    (extras, from_job)
}
