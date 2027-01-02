//! Sign-in: an invite code, access requests, invites, logout, and the
//! ticket of a local web session.

use super::{DeviceRight, HandedDevice, is_false};
use crate::ids::Sid;
use crate::session_files::present;
use serde::{Deserialize, Serialize};

/// Sign-in with an invite code; `device` names the new device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairRequest {
    pub code: String,
    pub device: String,
}

/// A device token, also set as the cookie `podstage_token`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Token {
    pub token: String,
}

/// An access request without a code; `device` names the device. `handover`:
/// a podstage of the name `device` asks for the devices of this one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessAsk {
    pub device: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub handover: bool,
}

/// `poll` is the secret for polling and cancelling; `check` (10 to 99) is shown on both ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccessTicket {
    pub id: String,
    pub poll: String,
    pub check: u32,
}

/// `cookie`: hand the token over only as the cookie.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessPoll {
    pub id: String,
    pub poll: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub cookie: bool,
}

/// `token` comes once, at the first poll after the allow, and never with `cookie`;
/// `devices` comes once in its place for a handover.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccessPollState {
    #[serde(deserialize_with = "crate::unknown::read")]
    pub state: AccessState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devices: Option<Vec<HandedDevice>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessCancel {
    pub id: String,
    pub poll: String,
}

/// `link`: the code adds a token to the calling device instead of a new
/// device; refused to every caller, since that device manages. `right` of
/// the new device, play without it; manage is taken from a local caller
/// only. `sandboxes` as in [`super::AllowRequest`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InviteRequest {
    #[serde(default, skip_serializing_if = "is_false")]
    pub link: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<DeviceRight>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub sandboxes: Option<Option<Vec<Sid>>>,
}

/// `url` and `urls` (one per host address) open the invite page; `device` is the name of the
/// device a link invite adds to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Invite {
    pub code: String,
    pub url: String,
    pub urls: Vec<String>,
    pub expires: u64,
    pub device: Option<String>,
}

str_enum! {
    AccessState {
        Pending = "pending",
        Allowed = "allowed",
        Denied = "denied",
        Expired = "expired",
        Unknown = "unknown",
    }
}

/// `page`: the page the browser shows after the trade; the first page without it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalTicketRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<WebPage>,
}

/// A one-time ticket for a local web session and the loopback address that trades it. Both
/// are secrets for `LOCAL_TICKET_S`: never logged, never put into an error.
/// `Debug` prints neither.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalTicket {
    pub ticket: String,
    pub url: String,
}

impl std::fmt::Debug for LocalTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LocalTicket { ticket: .., url: .. }")
    }
}

/// The query of `GET /local`: `t` is the ticket. `Debug` does not print it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalOpen {
    pub t: String,
}

impl std::fmt::Debug for LocalOpen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LocalOpen { t: .. }")
    }
}

str_enum! {
    /// A page of the web UI, as `contracts/surface.toml` names it; `quit` is the quit
    /// dialog over the Sessions page (stop the sessions and quit, or cancel), which the
    /// tray opens for a Quit while a session or a job runs.
    WebPage {
        Session = "session",
        Sandboxes = "sandboxes",
        Games = "games",
        Setup = "setup",
        Logs = "logs",
        Devices = "devices",
        Quit = "quit",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_local_ticket_types_print_no_ticket() {
        podstage_testkit::covers!("R-LOC-02");
        let secret = "00ff00ff";
        let ticket = LocalTicket {
            ticket: secret.to_owned(),
            url: format!("http://127.0.0.1:47900/local?t={secret}"),
        };
        let open = LocalOpen {
            t: secret.to_owned(),
        };
        for printed in [
            format!("{ticket:?}"),
            format!("{open:?}"),
            format!("{ticket:#?}"),
        ] {
            assert!(!printed.contains(secret), "{printed}");
        }
    }
}
