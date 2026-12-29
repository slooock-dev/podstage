//! The scripted part of an answer: the start (refused once, then accepted)
//! and the job it leaves running for one poll, and the
//! sizes jobs (one at a time; each runs for one poll, then is done and its
//! figures can be read).

use std::sync::atomic::Ordering;

use serde_json::{Value, json};

use super::{FILES, Response, Scenario, error, error_with, recorded};

/// The sandboxes a sizes measurement exists for, in every scenario that has
/// the files.
const SIZED: &[&str] = &["stream-a", "stream-b", "stream-c"];

/// The suffix of a sandbox's per-sandbox files (`-` is no part of a name in
/// the macro).
pub(super) fn key(sid: &str) -> String {
    sid.replace('-', "_")
}

struct SizesJob {
    sid: &'static str,
    /// The id of the current run: the recorded one for the first run, a
    /// fresh one for every later run.
    job: String,
    started: bool,
    /// The job holds the lane until its done answer was served.
    running: bool,
    polls: usize,
    runs: usize,
    /// Set once a done answer was served; stays set when the job is run again.
    measured: bool,
}

/// What requests have changed: the sizes jobs.
pub(super) struct Moves {
    sizes: Vec<SizesJob>,
    /// The number of the next fresh job id.
    next_job: usize,
}

impl Moves {
    /// One sizes job for each sandbox the scenario has the files of.
    pub(super) fn of(scenario: &str) -> Moves {
        let sizes: Vec<SizesJob> = SIZED
            .iter()
            .filter_map(|sid| {
                let text = recorded(scenario, &format!("sizes_run_{}", key(sid)))?;
                let job = serde_json::from_str::<Value>(text).ok()?["job"]
                    .as_str()?
                    .to_owned();
                Some(SizesJob {
                    sid,
                    job,
                    started: false,
                    running: false,
                    polls: 0,
                    runs: 0,
                    measured: false,
                })
            })
            .collect();
        let next_job = sizes
            .iter()
            .filter_map(|j| j.job.strip_prefix("job-")?.parse::<usize>().ok())
            .max()
            .unwrap_or(1)
            + 1;
        Moves { sizes, next_job }
    }
}

/// `response` with `key` of its JSON body set to `id`.
fn retitle(mut response: Response, key: &str, id: &str) -> Response {
    if let Ok(mut body) = serde_json::from_slice::<Value>(&response.body) {
        body[key] = json!(id);
        response.body = body.to_string().into_bytes();
    }
    response
}

impl Scenario {
    /// Whether the scenario's `sandboxes` file lists `sid`.
    fn holds(&self, sid: &str) -> bool {
        recorded(self.name, "sandboxes")
            .and_then(|t| serde_json::from_str::<Value>(t).ok())
            .and_then(|v| {
                v["sandboxes"]
                    .as_array()
                    .map(|a| a.iter().any(|s| s["name"] == sid))
            })
            .unwrap_or(false)
    }

    /// `sandboxes.sizes_run`: starts the sizes job of `sid` under a fresh id
    /// after the first run; the last measurement stays readable. One sizes
    /// job runs at a time (one lane): another start is `busy` and names it.
    pub(super) fn sizes_run(&self, sid: &str, body: &[u8]) -> Response {
        if let Err(refused) = self.body_of("Empty", body) {
            return refused;
        }
        if !self.holds(sid) {
            return error(404, "not_found", &format!("no sandbox {sid}"), None);
        }
        let mut moves = self.moves();
        if let Some(running) = moves.sizes.iter().find(|j| j.running) {
            let extra = json!({"job": running.job});
            return error_with(409, "busy", "a sizes job holds the lane", &extra);
        }
        let fresh = format!("job-{}", moves.next_job);
        let mut taken = false;
        let Some(job) = moves.sizes.iter_mut().find(|j| j.sid == sid) else {
            return self.recorded(&format!("sizes_run_{}", key(sid)));
        };
        job.started = true;
        job.running = true;
        job.polls = 0;
        job.runs += 1;
        if job.runs > 1 {
            job.job = fresh.clone();
            taken = true;
        }
        let id = job.job.clone();
        if taken {
            moves.next_job += 1;
        }
        drop(moves);
        retitle(
            self.recorded(&format!("sizes_run_{}", key(sid))),
            "job",
            &id,
        )
    }

    /// `sandboxes.sizes`: not_found until a sizes job of `sid` was served done.
    pub(super) fn sizes(&self, sid: &str) -> Response {
        if !self.holds(sid) {
            return error(404, "not_found", &format!("no sandbox {sid}"), None);
        }
        let measured = self
            .moves()
            .sizes
            .iter()
            .any(|j| j.sid == sid && j.measured);
        if measured {
            self.recorded(&format!("sizes_{}", key(sid)))
        } else {
            error(
                404,
                "not_found",
                &format!("no measurement of {sid} yet"),
                None,
            )
        }
    }

    /// The poll of a started sizes job: running once, then done; None for an id
    /// that is no sizes job or not started.
    fn sizes_job(&self, id: &str) -> Option<Response> {
        let mut moves = self.moves();
        let job = moves.sizes.iter_mut().find(|j| j.started && j.job == id)?;
        job.polls += 1;
        let sid = job.sid;
        let stem = if job.polls == 1 {
            "sizes_job_running"
        } else {
            job.measured = true;
            job.running = false;
            "sizes_job_done"
        };
        drop(moves);
        Some(retitle(
            self.recorded(&format!("{stem}_{}", key(sid))),
            "id",
            id,
        ))
    }

    /// The running sizes jobs as `State.jobs` lists them.
    pub(super) fn running_jobs(&self) -> Vec<Value> {
        let running: Vec<(&str, String)> = self
            .moves()
            .sizes
            .iter()
            .filter(|j| j.running)
            .map(|j| (j.sid, j.job.clone()))
            .collect();
        running
            .into_iter()
            .filter_map(|(sid, id)| {
                let text = recorded(self.name, &format!("sizes_job_running_{}", key(sid)))?;
                let full: Value = serde_json::from_str(text).ok()?;
                let mut summary = json!({});
                for k in ["lane", "kind", "sandbox", "state", "progress", "started"] {
                    summary[k] = full[k].clone();
                }
                summary["id"] = json!(id);
                Some(summary)
            })
            .collect()
    }

    /// `base`, or what the script has moved on to: the last of `later` the
    /// scenario has that fits the point of the script. `later` lists the
    /// file for a running job first (when it has one), then the one after
    /// the done answer.
    pub(super) fn after_start(&self, base: &str, later: &[&str]) -> Response {
        let accepted = self.accepted.load(Ordering::SeqCst);
        let done = self.done_served.load(Ordering::SeqCst);
        let pick = match (later, accepted, done) {
            ([starting, _], true, false) => Some(*starting),
            ([_, after], _, true) | ([after], _, true) => Some(*after),
            _ => None,
        };
        match pick.filter(|f| recorded(self.name, f).is_some()) {
            Some(file) => self.recorded(file),
            None => self.recorded(base),
        }
    }

    /// The first start is refused, every later one accepted. A scenario
    /// without a sandbox refuses every start as an unknown sandbox.
    pub(super) fn start(&self) -> Response {
        if self.job.is_none() {
            return self.recorded("start_unknown");
        }
        if self.starts.fetch_add(1, Ordering::SeqCst) == 0 {
            self.recorded("start_blocked")
        } else {
            self.accepted.store(true, Ordering::SeqCst);
            self.recorded("start_accepted")
        }
    }

    /// The accepted job runs for one poll, then is done, as does a started
    /// sizes job. Another id, or any id before its start was accepted, is
    /// unknown.
    pub(super) fn job(&self, id: &str) -> Response {
        if let Some(sizes) = self.sizes_job(id) {
            return sizes;
        }
        if !self.accepted.load(Ordering::SeqCst) || self.job.as_deref() != Some(id) {
            return error(404, "not_found", &format!("no job {id}"), None);
        }
        if self.polls.fetch_add(1, Ordering::SeqCst) == 0 {
            self.recorded("job_running")
        } else {
            self.done_served.store(true, Ordering::SeqCst);
            self.recorded("job_done")
        }
    }

    pub(super) fn recorded(&self, file: &str) -> Response {
        let status = FILES
            .iter()
            .find(|f| f.file == file)
            .map_or(200, |f| f.status);
        match recorded(self.name, file) {
            Some(text) => Response {
                status,
                content_type: "application/json",
                body: text.as_bytes().to_vec(),
                allow: None,
            },
            None => error(
                500,
                "internal",
                &format!("the scenario has no {file}.json"),
                None,
            ),
        }
    }
}
