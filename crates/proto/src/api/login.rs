//! Steam's sign-in over the stream.

use super::is_false;
use crate::ids::Sid;
use serde::{Deserialize, Serialize};

/// `POST /api/v1/session/login`: Steam's sign-in over the stream. `resolution` answers
/// resolution_needed as in [`StartRequest`](super::StartRequest); each flag answers the login blocker whose answers
/// name it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginRequest {
    pub sandbox: Sid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub close_sandbox_steam: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub confirm_desktop_steam: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub always_close_desktop_steam: bool,
}

/// `POST /api/v1/session/finish-login`: the streamed login of `sandbox` makes way for its
/// regular session. `since` names the login session the caller saw (absent: the one that runs);
/// each flag answers the regular start's blocker whose answers name it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinishLogin {
    pub sandbox: Sid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub force: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub close_sandbox_steam: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub confirm_desktop_steam: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub always_close_desktop_steam: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub leave_out_taken_over: bool,
}
