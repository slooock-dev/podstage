//! A podstage that takes over the signed-in devices of another one: the
//! list it gets once a person at the other host allowed it, the invites it
//! sends back, and the offer each device reads there.
//!
//! No `Debug` here prints a code or a poll secret.

use std::fmt;

use super::DeviceRight;
use crate::ids::Sid;
use crate::session_files::present;
use serde::{Deserialize, Serialize};

/// A device that can be taken over. `id` is random and holds for one
/// handover, never the device's own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandedDevice {
    pub id: String,
    pub name: String,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub right: DeviceRight,
}

/// An invite per device: `id` and `poll` are those of the access request,
/// `port` and `cert` (SHA-256, 64 lowercase hex digits) are where the
/// devices reach the sender over https.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoverCodes {
    pub id: String,
    pub poll: String,
    pub port: u16,
    pub cert: String,
    pub codes: Vec<HandoverCode>,
}

impl fmt::Debug for HandoverCodes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandoverCodes")
            .field("id", &self.id)
            .field("port", &self.port)
            .field("cert", &self.cert)
            .field("codes", &self.codes)
            .finish_non_exhaustive()
    }
}

/// `id` as in [`HandedDevice`], `code` a single use code of 64 lowercase
/// hex digits.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoverCode {
    pub id: String,
    pub code: String,
}

impl fmt::Debug for HandoverCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandoverCode")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// `id` as in [`HandoverOffer`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoverDone {
    pub id: String,
}

/// Where the reading device can sign in as well: the podstage `host` at
/// `address` and `port`, over https with the certificate `cert`, with the
/// single use `code`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoverOffer {
    pub id: String,
    pub host: String,
    pub address: String,
    pub port: u16,
    pub cert: String,
    pub code: String,
}

impl fmt::Debug for HandoverOffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandoverOffer")
            .field("id", &self.id)
            .field("host", &self.host)
            .field("address", &self.address)
            .field("port", &self.port)
            .field("cert", &self.cert)
            .finish_non_exhaustive()
    }
}

/// The other podstages one search found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoverHosts {
    pub hosts: Vec<HandoverHost>,
}

/// `address` is `host:port`, as [`HandoverStart`] takes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoverHost {
    pub name: String,
    pub address: String,
}

/// `address`: a host name or an IP address, with the port where it is not
/// the default one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoverStart {
    pub address: String,
}

str_enum! {
    /// `none`: no handover, no other field. `waiting`: the other host has
    /// not answered. `listed`: its devices are here. `denied`, `expired`:
    /// how it ended.
    HandoverState {
        None = "none",
        Waiting = "waiting",
        Listed = "listed",
        Denied = "denied",
        Expired = "expired",
    }
}

/// The handover this podstage asked another one for: `host` and `address`
/// are the other one's, `check` (10 to 99) is shown on both ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Handover {
    #[serde(deserialize_with = "crate::unknown::read")]
    pub state: HandoverState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devices: Option<Vec<HandedDevice>>,
}

/// The devices to take over.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoverTake {
    pub devices: Vec<HandoverPick>,
}

/// `id` as in [`HandedDevice`]. `right`: what the device may do here, play
/// without it. `sandboxes` of one that only plays: null opens every one, a
/// list those, absent none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoverPick {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<DeviceRight>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub sandboxes: Option<Option<Vec<Sid>>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_no_code_and_no_poll_secret_is_printed() {
        podstage_testkit::covers!("F-HND-06");
        let codes = HandoverCodes {
            id: "0a1b2c3d".into(),
            poll: "poll-secret".into(),
            port: 47800,
            cert: "ab".repeat(32),
            codes: vec![HandoverCode {
                id: "1a2b3c4d".into(),
                code: "code-secret".into(),
            }],
        };
        let offer = HandoverOffer {
            id: "0a1b2c3d".into(),
            host: "desk".into(),
            address: "192.0.2.7".into(),
            port: 47800,
            cert: "ab".repeat(32),
            code: "code-secret".into(),
        };
        for printed in [
            format!("{codes:?}"),
            format!("{codes:#?}"),
            format!("{offer:?}"),
            format!("{offer:#?}"),
        ] {
            assert!(!printed.contains("secret"), "{printed}");
        }
    }
}
