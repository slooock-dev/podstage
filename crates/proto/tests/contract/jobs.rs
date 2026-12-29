//! Full and minimal samples of the `api::jobs` objects (neutral test data).

use podstage_proto::api::*;
use podstage_proto::codes::Code;
use serde_json::json;

use super::common::{Sample, full_blocker, full_error, full_extra, min_error, min_extra, obj, sid};

pub fn f_empty() -> Empty {
    Empty {}
}

pub fn m_empty() -> Empty {
    Empty {}
}

pub fn f_error_body() -> ErrorBody {
    ErrorBody {
        error: full_error(),
    }
}

pub fn m_error_body() -> ErrorBody {
    ErrorBody { error: min_error() }
}

pub fn f_job_started() -> JobStarted {
    JobStarted { job: "j1".into() }
}

pub fn m_job_started() -> JobStarted {
    JobStarted { job: "j1".into() }
}

pub fn f_job() -> Job {
    Job {
        id: "r1".into(),
        lane: "session:stream-a".into(),
        kind: JobKind::PlayStart,
        sandbox: Some(sid("stream-a")),
        state: JobState::Running,
        progress: Some(f_progress()),
        log: vec!["step one".into()],
        result: Some(obj(json!({"key": 1}))),
        blockers: vec![full_blocker()],
        error: Some("failed".into()),
        code: Some(Code::Blocked),
        extra: full_extra(),
        started: 1797490000,
        finished: Some(1797490060),
    }
}

pub fn m_job() -> Job {
    Job {
        id: "r1".into(),
        lane: "session:stream-a".into(),
        kind: JobKind::PlayStart,
        sandbox: None,
        state: JobState::Running,
        progress: None,
        log: vec![],
        result: None,
        blockers: vec![],
        error: None,
        code: None,
        extra: min_extra(),
        started: 1797490000,
        finished: None,
    }
}

pub fn f_job_summary() -> JobSummary {
    JobSummary {
        id: "r1".into(),
        lane: "session:stream-a".into(),
        kind: JobKind::PlayStart,
        sandbox: Some(sid("stream-a")),
        state: JobState::Running,
        progress: Some(f_progress()),
        started: 1797490000,
    }
}

pub fn m_job_summary() -> JobSummary {
    JobSummary {
        id: "r1".into(),
        lane: "session:stream-a".into(),
        kind: JobKind::PlayStart,
        sandbox: None,
        state: JobState::Running,
        progress: None,
        started: 1797490000,
    }
}

pub fn f_progress() -> Progress {
    Progress {
        text: "line".into(),
        index: Some(1),
        total: Some(1),
        fraction: Some(0.5),
    }
}

pub fn m_progress() -> Progress {
    Progress {
        text: "line".into(),
        index: None,
        total: None,
        fraction: None,
    }
}

pub fn samples(out: &mut Vec<Sample>) {
    out.push(sample!(Empty, f_empty(), m_empty()));
    out.push(sample!(ErrorBody, f_error_body(), m_error_body()));
    out.push(sample!(JobStarted, f_job_started(), m_job_started()));
    out.push(sample!(Job, f_job(), m_job()));
    out.push(sample!(JobSummary, f_job_summary(), m_job_summary()));
    out.push(sample!(Progress, f_progress(), m_progress()));
}
