//! The job runner: a route that starts a job answers 202 with its id, the
//! work runs on a thread of its own, the client reads it with `jobs.get`.
//!
//! One job runs per lane (`session:<sid>`, `maintenance`, `checks`);
//! another start on a busy lane is `busy` with the holding job's id, and
//! that refusal comes before the start's own checks run. Two session
//! lanes run in parallel. The last `JOBS_KEPT` finished jobs are kept for
//! reading; running ones are never dropped. Every running job holds
//! `locks::jobs_shared`, so a restart of the service sees it; the start
//! answers once the job's thread holds it ([`LOCK_HANDOFF`]).
//!
//! A job id is `<per-start part>-<counter>`. The first part is random per
//! [`Jobs`], so an id never repeats across a service restart: a client
//! that still polls an id from before the restart gets `not_found`, never
//! another job that reused the number.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, UNIX_EPOCH};

use podstage_core::auth::rights::Access;
use podstage_core::error::{Error, Result};
use podstage_core::fsx;
use podstage_core::locks;
use podstage_core::run::{Caller, Ctx, Progress as Steps};
use podstage_proto::api::limits::{JOB_LOG_LINES, JOBS_KEPT};
use podstage_proto::api::{Job, JobKind, JobState, JobSummary, Progress};
use podstage_proto::codes::ErrorExtra;
use podstage_proto::{ApiError, Code, DeviceId};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::watch;

mod spec;
mod view;

pub use spec::{Lane, Spec};
use view::{access, own, reduced, shown};

/// What a start waits for its job's thread to hold the jobs lock. Taken
/// at once unless a hold of another process has it exclusive (a restart
/// or a stop of this service, which ends the process with the job still
/// waiting): the start then answers after this wait and the job never
/// begins.
const LOCK_HANDOFF: Duration = Duration::from_secs(5);

/// The jobs of one service start. Cheap to clone; clones share the board.
#[derive(Clone)]
pub struct Jobs {
    inner: Arc<Inner>,
}

struct Inner {
    ctx: Ctx,
    /// Random per start: the part of an id that differs across restarts.
    start: String,
    board: Mutex<Board>,
    /// The board's generation, sent at each change.
    changed: watch::Sender<u64>,
}

#[derive(Default)]
struct Board {
    next: u64,
    jobs: HashMap<String, Entry>,
    /// Lane key to the id that holds it, a job whose checks run included.
    lanes: HashMap<String, String>,
    finished: VecDeque<String>,
    generation: u64,
    /// Set by a quit ([`Jobs::close`]): every start is refused `busy`.
    closed: bool,
}

struct Entry {
    job: Job,
    log: VecDeque<String>,
    local_only: bool,
    plays: bool,
    owner: Option<DeviceId>,
    /// Its checks passed: the job is in `State.jobs`. Before that it holds
    /// its lane and `jobs.get` knows it, so the id a `busy` names is never
    /// unknown.
    listed: bool,
}

enum Outcome {
    Done(serde_json::Map<String, Value>),
    Refused(Box<ApiError>),
}

impl Outcome {
    fn internal(detail: &str) -> Outcome {
        Outcome::Refused(Box::new(ApiError::new(Code::Internal, detail)))
    }
}

/// A job's hold on its lane while its start runs. Dropped armed, on any
/// way out of `start` (a refusal, a panic of the checks), it removes the
/// job and frees the lane; without it a failed start would keep the lane
/// busy for good, every later start answering `busy` with a dead id.
struct Reservation<'a> {
    jobs: &'a Jobs,
    id: String,
    lane: String,
    armed: bool,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut board = self.jobs.board();
        board.jobs.remove(&self.id);
        if board.lanes.get(&self.lane) == Some(&self.id) {
            board.lanes.remove(&self.lane);
        }
    }
}

impl Jobs {
    pub fn new(ctx: Ctx) -> Jobs {
        Jobs {
            inner: Arc::new(Inner {
                start: start_part(&ctx),
                ctx,
                board: Mutex::new(Board::default()),
                changed: watch::channel(0).0,
            }),
        }
    }

    pub fn ctx(&self) -> &Ctx {
        &self.inner.ctx
    }

    /// Starts `work` as a job in `spec`'s lane and returns its id.
    ///
    /// A busy lane is `busy` with the holder's id in `job`, before `check`
    /// runs: a second start never reaches a gate. Then `check` runs on the
    /// calling thread; its refusal is the start's refusal and no job
    /// remains (a panic in it is logged and answers `internal`). Then
    /// `work` runs on a thread of its own. Its result must serialise to a
    /// JSON object; an error ends the job `blocked` (code `blocked`) or
    /// `failed`, with the code and its extras; a panic ends it `internal`.
    /// The start returns once the job's thread holds the jobs lock, waited
    /// for up to [`LOCK_HANDOFF`].
    pub fn start<R, C, W>(&self, spec: Spec, check: C, work: W) -> Result<String>
    where
        R: Serialize,
        C: FnOnce() -> Result<()>,
        W: FnOnce(&JobCtx) -> Result<R> + Send + 'static,
    {
        let lane = spec.lane.key();
        let id = {
            let mut board = self.board();
            if board.closed {
                return Err(Error::new(Code::Busy, "the service quits; no job starts"));
            }
            if let Some(holder) = board.lanes.get(&lane) {
                return Err(
                    Error::new(Code::Busy, format!("job {holder} runs in lane {lane}"))
                        .with("job", holder.clone()),
                );
            }
            board.next += 1;
            let id = format!("{}-{}", self.inner.start, board.next);
            board.lanes.insert(lane.clone(), id.clone());
            let job = Job {
                id: id.clone(),
                lane: lane.clone(),
                kind: spec.kind,
                sandbox: spec.sandbox,
                state: JobState::Running,
                progress: None,
                log: Vec::new(),
                result: None,
                blockers: Vec::new(),
                error: None,
                code: None,
                extra: ErrorExtra::default(),
                started: self.inner.ctx.unix_secs(),
                finished: None,
            };
            let entry = Entry {
                job,
                log: VecDeque::new(),
                local_only: spec.local_only,
                plays: spec.plays,
                owner: spec.owner,
                listed: false,
            };
            board.jobs.insert(id.clone(), entry);
            id
        };
        let mut reservation = Reservation {
            jobs: self,
            id: id.clone(),
            lane,
            armed: true,
        };
        match catch_unwind(AssertUnwindSafe(check)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(e),
            Err(_) => {
                log::error!("the checks of job {id} ({}) panicked", spec.kind.as_str());
                return Err(Error::new(
                    Code::Internal,
                    "the start's checks failed inside the service",
                ));
            }
        }
        {
            let mut board = self.board();
            if let Some(entry) = board.jobs.get_mut(&id) {
                entry.listed = true;
            }
            board.generation += 1;
            self.inner.changed.send_replace(board.generation);
        }
        // From here the job ends through `finish`, which frees the lane.
        reservation.armed = false;
        let jobs = self.clone();
        let job_id = id.clone();
        let (held_tx, held) = mpsc::sync_channel(1);
        let spawned = std::thread::Builder::new()
            .name(format!("job {id}"))
            .spawn(move || jobs.run(job_id, work, held_tx));
        if let Err(e) = spawned {
            let detail = format!("cannot start a thread for job {id}: {e}");
            self.finish(&id, Outcome::internal(&detail));
            return Err(Error::new(Code::Internal, detail));
        }
        // Answered before the thread holds the lock, a probe of another
        // process right after the answer (a restart, an uninstall) reads
        // no job and stops the service under it.
        if held.recv_timeout(LOCK_HANDOFF).is_err() {
            log::info!("job {id} waits for the jobs lock");
        }
        Ok(id)
    }

    fn run<R, W>(&self, id: String, work: W, held: mpsc::SyncSender<()>)
    where
        R: Serialize,
        W: FnOnce(&JobCtx) -> Result<R>,
    {
        let ctx = JobCtx {
            jobs: self.clone(),
            id: id.clone(),
        };
        CURRENT.with(|c| *c.borrow_mut() = Some(ctx.clone()));
        let outcome = {
            // Released before the job reads as finished: once a client
            // sees the end, a restart no longer waits for this job.
            let _held = locks::jobs_shared(&self.inner.ctx);
            let _ = held.send(());
            catch_unwind(AssertUnwindSafe(|| work(&ctx)))
        };
        CURRENT.with(|c| *c.borrow_mut() = None);
        let outcome = match outcome {
            Ok(Ok(result)) => match serde_json::to_value(result) {
                Ok(Value::Object(map)) => Outcome::Done(map),
                Ok(_) => Outcome::internal("the job's result is no JSON object"),
                Err(e) => Outcome::internal(&format!("the job's result does not serialise: {e}")),
            },
            Ok(Err(e)) => Outcome::Refused(Box::new(ApiError::from(e))),
            Err(_) => {
                log::error!("job {id} panicked");
                Outcome::internal("the job failed inside the service")
            }
        };
        self.finish(&id, outcome);
    }

    fn finish(&self, id: &str, outcome: Outcome) {
        if let Outcome::Refused(e) = &outcome
            && e.code != Code::Blocked
        {
            // Logged before the board's lock: a logger that writes to a job
            // takes that lock too. A device that only plays reads no cause
            // and is sent to the log for it (`reader::job`).
            let kind = self.get(id).map_or("", |j| j.kind.as_str());
            if e.code == Code::Internal {
                log::error!("job {id} ({kind}) failed inside the service: {}", e.detail);
            } else {
                let code = e.code.as_str();
                log::warn!("job {id} ({kind}) failed, {code}: {}", e.detail);
            }
        }
        let now = self.inner.ctx.unix_secs();
        let mut board = self.board();
        let Some(entry) = board.jobs.get_mut(id) else {
            return;
        };
        let job = &mut entry.job;
        job.finished = Some(now);
        match outcome {
            Outcome::Done(result) => {
                job.state = JobState::Done;
                job.result = Some(result);
            }
            Outcome::Refused(e) => {
                job.state = if e.code == Code::Blocked {
                    JobState::Blocked
                } else {
                    JobState::Failed
                };
                job.code = Some(e.code);
                // The detail of `internal` describes the service's inside;
                // it goes to the log, written above.
                job.error = Some(if e.code == Code::Internal {
                    String::new()
                } else {
                    e.detail
                });
                job.blockers = e.blockers.unwrap_or_default();
                job.extra = e.extra;
            }
        }
        let lane = job.lane.clone();
        if board.lanes.get(&lane).map(String::as_str) == Some(id) {
            board.lanes.remove(&lane);
        }
        board.finished.push_back(id.to_owned());
        while board.finished.len() > JOBS_KEPT as usize {
            if let Some(old) = board.finished.pop_front() {
                board.jobs.remove(&old);
            }
        }
        board.generation += 1;
        self.inner.changed.send_replace(board.generation);
    }

    /// The job `id` as the service holds it, unreduced; None once it is
    /// forgotten. Crate only: a reader outside goes through [`Jobs::read`],
    /// which reduces a local-only job for a device.
    pub(crate) fn get(&self, id: &str) -> Option<Job> {
        let board = self.board();
        board.jobs.get(id).map(|entry| Job {
            log: entry.log.iter().cloned().collect(),
            ..entry.job.clone()
        })
    }

    /// The job `id` as `jobs.get` answers `caller`. A device that only
    /// plays gets its own ones ([`own`]) as `reader::job` leaves them, and
    /// None for any other, as for a job that never was. To a managing one a
    /// job of a local-only route shows its id, lane, kind, sandbox, state,
    /// code and times only ([`reduced`]): no result, error text, extra,
    /// blockers, log or progress.
    pub fn read(&self, id: &str, caller: Option<&Caller>) -> Result<Option<Job>> {
        let access = access(&self.inner.ctx, caller)?;
        let board = self.board();
        Ok(board
            .jobs
            .get(id)
            .and_then(|entry| shown(entry, caller, &access)))
    }

    /// The oldest job that holds a lane: one that runs, or one whose
    /// checks still run and that [`Jobs::running`] does not list yet. None
    /// while every lane is free.
    pub fn holder(&self) -> Option<String> {
        let board = self.board();
        board.lanes.values().min_by_key(|id| counter(id)).cloned()
    }

    /// Closes the board to new jobs unless one runs, its checks included:
    /// the oldest one's id then ([`Jobs::holder`]), None once closed. The
    /// look and the close are one step under the board's lock, so no job
    /// begins between them; every later start is refused `busy`. A quit
    /// closes before its stop: a job begun during it would be cut when
    /// the process ends, also when the jobs lock cannot be opened and no
    /// hold keeps jobs out. [`Jobs::reopen`] undoes it.
    pub fn close(&self) -> Option<String> {
        let mut board = self.board();
        if let Some(id) = board.lanes.values().min_by_key(|id| counter(id)).cloned() {
            return Some(id);
        }
        board.closed = true;
        None
    }

    /// Takes back [`Jobs::close`]: the quit was refused.
    pub fn reopen(&self) {
        self.board().closed = false;
    }

    /// The running jobs whose checks passed, oldest first: `State.jobs`.
    pub fn running(&self) -> Vec<JobSummary> {
        let board = self.board();
        let mut out: Vec<(u64, JobSummary)> = board
            .jobs
            .values()
            .filter(|e| e.listed && e.job.state == JobState::Running)
            .map(|e| {
                let j = &e.job;
                let summary = JobSummary {
                    id: j.id.clone(),
                    lane: j.lane.clone(),
                    kind: j.kind,
                    sandbox: j.sandbox.clone(),
                    state: j.state,
                    progress: j.progress.clone(),
                    started: j.started,
                };
                (counter(&j.id), summary)
            })
            .collect();
        out.sort_by_key(|(n, _)| *n);
        out.into_iter().map(|(_, s)| s).collect()
    }

    /// `State.jobs` (`summaries`, as [`Jobs::running`] listed them) as
    /// `caller`, who may do `access`, reads it, by the rule of
    /// [`Jobs::read`]: a job `read` does not give it is left out, and one it
    /// reduces loses its progress, the one field of a summary `read`
    /// withholds. A job the board no longer knows is reduced too.
    pub fn summaries_for(
        &self,
        summaries: &[JobSummary],
        caller: Option<&Caller>,
        access: &Access,
    ) -> Vec<JobSummary> {
        let board = self.board();
        summaries
            .iter()
            .filter(|s| {
                !access.plays_only()
                    || board
                        .jobs
                        .get(&s.id)
                        .is_some_and(|e| own(e, caller, access))
            })
            .map(|s| {
                if access.plays_only() || reduced(board.jobs.get(&s.id), caller) {
                    JobSummary {
                        progress: None,
                        ..s.clone()
                    }
                } else {
                    s.clone()
                }
            })
            .collect()
    }

    /// One line per job still running, for the log of the service's stop:
    /// its thread is not joined and ends with the process, so the job's
    /// end is never recorded. Without the line such a job vanishes
    /// without a trace.
    pub fn abandoned(&self) -> Vec<String> {
        self.running()
            .iter()
            .map(|j| {
                format!(
                    "job {} ({}, lane {}) abandoned at stop",
                    j.id,
                    j.kind.as_str(),
                    j.lane
                )
            })
            .collect()
    }

    /// Changes when a job starts or ends; the state cache compares it.
    pub fn generation(&self) -> u64 {
        self.board().generation
    }

    /// The generation at each change: a job started or ended. What the tray
    /// waits on instead of reading the state on a timer.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.inner.changed.subscribe()
    }

    /// The newest finished job of `kind` the board still keeps.
    pub fn last_finished(&self, kind: JobKind) -> Option<Job> {
        let board = self.board();
        board
            .finished
            .iter()
            .rev()
            .filter_map(|id| board.jobs.get(id))
            .find(|e| e.job.kind == kind)
            .map(|e| e.job.clone())
    }

    fn board(&self) -> MutexGuard<'_, Board> {
        self.inner
            .board
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn update(&self, id: &str, f: impl FnOnce(&mut Entry)) {
        if let Some(entry) = self.board().jobs.get_mut(id) {
            f(entry);
        }
    }
}

/// A running job's handle on itself: progress and log lines.
#[derive(Clone)]
pub struct JobCtx {
    jobs: Jobs,
    id: String,
}

impl JobCtx {
    /// Appends a line to the job's log, keeping the last `JOB_LOG_LINES`.
    pub fn log_line(&self, line: &str) {
        self.jobs.update(&self.id, |entry| push_line(entry, line));
    }
}

impl Steps for JobCtx {
    /// A progress line: logged and shown as the progress text.
    fn step(&self, line: &str) {
        self.jobs.update(&self.id, |entry| {
            push_line(entry, line);
            entry.job.progress = Some(Progress {
                text: line.to_owned(),
                index: None,
                total: None,
                fraction: None,
            });
        });
    }
}

fn push_line(entry: &mut Entry, line: &str) {
    if entry.log.len() >= JOB_LOG_LINES as usize {
        entry.log.pop_front();
    }
    entry.log.push_back(line.to_owned());
}

thread_local! {
    /// The job whose thread this is; its log takes the thread's log lines.
    static CURRENT: RefCell<Option<JobCtx>> = const { RefCell::new(None) };
}

/// Appends `line` to the log of the job whose thread this is, if any; the
/// process logger calls it for every line. A line logged while the
/// thread ends finds no slot and is dropped here (stderr still has it).
pub(crate) fn to_current_job(line: &str) {
    let _ = CURRENT.try_with(|c| {
        if let Ok(current) = c.try_borrow()
            && let Some(job) = current.as_ref()
        {
            job.log_line(line);
        }
    });
}

/// 16 hex digits from the system's random source; if that fails, from
/// the clock's nanoseconds, which also differ per start.
fn start_part(ctx: &Ctx) -> String {
    let mut bytes = [0u8; 8];
    let part = match getrandom::fill(&mut bytes) {
        Ok(()) => u64::from_le_bytes(bytes),
        Err(e) => {
            log::warn!("job ids from the clock: no random source: {e}");
            ctx.clock
                .now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos() as u64)
        }
    };
    fsx::hex(&part.to_le_bytes())
}

/// The counter part of an id, for ordering.
fn counter(id: &str) -> u64 {
    id.rsplit_once('-')
        .and_then(|(_, n)| n.parse().ok())
        .unwrap_or(0)
}
