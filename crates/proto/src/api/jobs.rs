//! Shared objects: the empty body, the error body, jobs and their progress.

use crate::codes::{ApiError, Blocker, Code, ErrorExtra};
use crate::ids::Sid;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// `{}`: the body of a route that takes or answers nothing.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Empty {}

/// Every refusal: `{"error": ApiError}` under the code's HTTP status.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: ApiError,
}

/// The 202 answer of a job route; the job is read with `jobs.get`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobStarted {
    pub job: String,
}

/// A job as `jobs.get` reads it. `lane` is `session:<sid>`, `maintenance` or `checks`. `result`
/// holds the route's result object once `state` is `done`; a `failed` or `blocked` job carries
/// `code`, `error`, its blockers in `blockers` and the other extras of its code in `extra`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub lane: String,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub kind: JobKind,
    pub sandbox: Option<Sid>,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub state: JobState,
    pub progress: Option<Progress>,
    pub log: Vec<String>,
    pub result: Option<Map<String, Value>>,
    pub blockers: Vec<Blocker>,
    pub error: Option<String>,
    #[serde(default, deserialize_with = "crate::unknown::read")]
    pub code: Option<Code>,
    pub extra: ErrorExtra,
    pub started: u64,
    pub finished: Option<u64>,
}

/// A running or recently finished job in `State`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobSummary {
    pub id: String,
    pub lane: String,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub kind: JobKind,
    pub sandbox: Option<Sid>,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub state: JobState,
    pub progress: Option<Progress>,
    pub started: u64,
}

/// What a job does now: `index` of `total` items where it counts them, `fraction` where it
/// measures.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub text: String,
    pub index: Option<u32>,
    pub total: Option<u32>,
    pub fraction: Option<f64>,
}

str_enum! {
    JobState {
        Running = "running",
        Done = "done",
        Failed = "failed",
        Blocked = "blocked",
    }
}

str_enum! {
    /// The id of the route that started a job.
    JobKind {
        PlayStart = "play.start",
        PlayStop = "play.stop",
        PlayLogin = "play.login",
        PlayFinishLogin = "play.finish_login",
        SandboxesDelete = "sandboxes.delete",
        SandboxesClearOverlay = "sandboxes.clear_overlay",
        SandboxesSizesRun = "sandboxes.sizes_run",
        SandboxesHostLoginPrepare = "sandboxes.host_login_prepare",
        SandboxesHostLoginFinish = "sandboxes.host_login_finish",
        SandboxesHostLoginRun = "sandboxes.host_login_run",
        SandboxesMoveRoot = "sandboxes.move_root",
        GamesSources = "games.sources",
        GamesBatch = "games.batch",
        GamesPrefix = "games.prefix",
        GamesDetach = "games.detach",
        GamesSourceCheck = "games.source_check",
        GamesSourceApply = "games.source_apply",
        GamesBackupDelete = "games.backup_delete",
        SavesCandidates = "saves.candidates",
        SetupDoctorRun = "setup.doctor_run",
        SetupPlanRun = "setup.plan_run",
        SetupFix = "setup.fix",
        SetupFixAll = "setup.fix_all",
        SetupFixRun = "setup.fix_run",
        SetupImageBuild = "setup.image_build",
        SetupImagePrune = "setup.image_prune",
        SetupUpdateInstall = "setup.update_install",
        SetupUpdateBack = "setup.update_back",
        SetupUninstallRun = "setup.uninstall_run",
        SettingsAppimagePlace = "settings.appimage_place",
    }
}
