//! Requests from inside a session (0.11 design 6.10): once a second the
//! service looks for `request.json` in the HOME of every session and runs
//! it with [`requests::handle`].
//!
//! A look lists the session states (one folder, no program). Without a
//! session nothing else is read or run. The listing has to be repeated:
//! the CLI starts sessions without the service.
//!
//! One sandbox has one look at a time: two concurrent calls could act on
//! one request. A slow one (a stop with its final save reconcile) holds up
//! its own sandbox only.
//!
//! The same listing feeds the interim save sync ([`Interims`]): every
//! [`INTERIM`] looks each session is asked for it, beside its requests.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use podstage_core::error::Result;
use podstage_core::run::Ctx;
use podstage_core::session::{interim, requests, state};
use podstage_proto::Sid;
use podstage_proto::session_files::RequestOp;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

use crate::discovery::stopped;
use crate::server::Shared;

/// The time between two looks.
const EVERY: Duration = Duration::from_secs(1);

/// The looks between two interim save syncs of a session
/// (`session::interim`): a save reaches the host this long after its quiet
/// minute at the latest. Without a game that left a process behind one reads
/// the vault states of the kept games and runs nothing.
const INTERIM: u32 = 30;

/// What failed per sandbox, so a lasting failure is one log line.
type Failures = BTreeMap<Sid, String>;

/// Looks until the service stops, then waits for the looks in flight.
pub(crate) async fn run(shared: Arc<Shared>) {
    let mut stop = shared.stop_signal();
    let mut tick = tokio::time::interval(EVERY);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut running: BTreeMap<Sid, JoinHandle<Result<()>>> = BTreeMap::new();
    let mut failed = Failures::new();
    let mut interims = Interims::default();
    // Why the states did not list at the last look, so a lasting failure
    // is one line: a request of a session then waits unanswered.
    let mut unlisted: Option<String> = None;
    loop {
        tokio::select! {
            _ = stopped(&mut stop) => break,
            _ = tick.tick() => {}
        }
        reap(&mut running, REQUEST, &mut failed).await;
        let ctx = shared.ctx.clone();
        let Ok(listed) = tokio::task::spawn_blocking(move || sessions(&ctx)).await else {
            continue;
        };
        let sessions = match listed {
            Ok(sessions) => {
                unlisted = None;
                sessions
            }
            Err(why) => {
                if unlisted.as_ref() != Some(&why) {
                    log::warn!(
                        "the session states cannot be listed, no request is answered: {why}"
                    );
                    unlisted = Some(why);
                }
                Vec::new()
            }
        };
        interims.look(&shared, &sessions).await;
        for sid in sessions {
            running.entry(sid.clone()).or_insert_with(|| {
                let shared = shared.clone();
                tokio::task::spawn_blocking(move || look(&shared, &sid))
            });
        }
    }
    for (sid, task) in running {
        report(&sid, REQUEST, task.await, &mut failed);
    }
    interims.end().await;
}

/// What a failed look or sync could not do.
const REQUEST: &str = "the request of the session cannot be handled";
const SYNC: &str = "the saves of a game that left a process behind wait for its end";

/// The interim syncs under way, one per sandbox at most: a slow one holds
/// up neither another sandbox nor the requests.
#[derive(Default)]
struct Interims {
    looks: u32,
    running: BTreeMap<Sid, JoinHandle<Result<()>>>,
    failed: Failures,
}

impl Interims {
    async fn look(&mut self, shared: &Arc<Shared>, sessions: &[Sid]) {
        let due = self.looks.is_multiple_of(INTERIM);
        self.looks = self.looks.wrapping_add(1);
        if !due {
            return;
        }
        reap(&mut self.running, SYNC, &mut self.failed).await;
        for sid in sessions {
            self.running.entry(sid.clone()).or_insert_with(|| {
                let (shared, sid) = (shared.clone(), sid.clone());
                tokio::task::spawn_blocking(move || interim_sync(&shared, &sid))
            });
        }
    }

    async fn end(mut self) {
        for (sid, task) in self.running {
            report(&sid, SYNC, task.await, &mut self.failed);
        }
    }
}

fn interim_sync(shared: &Shared, sid: &Sid) -> Result<()> {
    let lines = interim::sync(&shared.ctx, sid)?;
    for line in &lines {
        log::info!("{sid}: {line}");
    }
    if !lines.is_empty() {
        shared.touch();
    }
    Ok(())
}

/// Takes the finished looks out of `running`.
async fn reap(
    running: &mut BTreeMap<Sid, JoinHandle<Result<()>>>,
    what: &str,
    failed: &mut Failures,
) {
    let done: Vec<Sid> = running
        .iter()
        .filter(|(_, task)| task.is_finished())
        .map(|(sid, _)| sid.clone())
        .collect();
    for sid in done {
        if let Some(task) = running.remove(&sid) {
            report(&sid, what, task.await, failed);
        }
    }
}

fn report(
    sid: &Sid,
    what: &str,
    ended: std::result::Result<Result<()>, tokio::task::JoinError>,
    failed: &mut Failures,
) {
    let why = match ended {
        Ok(Ok(())) => {
            failed.remove(sid);
            return;
        }
        Ok(Err(e)) => e.detail,
        Err(e) => e.to_string(),
    };
    if failed.get(sid) != Some(&why) {
        log::warn!("{sid}: {what}: {why}");
        failed.insert(sid.clone(), why);
    }
}

/// The sandboxes with a session state, one that does not read included:
/// [`requests::handle`] says why. Why the states folder does not list.
fn sessions(ctx: &Ctx) -> std::result::Result<Vec<Sid>, String> {
    let sids = state::sids(ctx).map_err(|e| e.detail)?;
    Ok(sids
        .into_iter()
        .filter(|sid| *sid != Sid::RUNTIME)
        .filter(|sid| !matches!(state::load_session(ctx, sid), Ok(None)))
        .collect())
}

/// Handles the request of `sid`, if one waits.
fn look(shared: &Shared, sid: &Sid) -> Result<()> {
    #[cfg(feature = "stand-ins")]
    shared
        .request_looks
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let Some(answer) = requests::handle(&shared.ctx, sid)? else {
        return Ok(());
    };
    log::info!("{sid}: request {:?} answered, ok {}", answer.op, answer.ok);
    // The person's own stop: the tray stays silent about the end.
    if answer.ok && answer.op == Some(RequestOp::Stop) {
        shared.stops.note(sid.clone(), String::new());
    }
    shared.touch();
    Ok(())
}
