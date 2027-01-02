//! Devices and pending access requests.

use super::is_false;
use crate::ids::{DeviceId, Sid};
use crate::session_files::present;
use serde::{Deserialize, Serialize};

/// `current` is the calling device, none for a local caller;
/// `handover_open` counts the devices taken over from another podstage that
/// have yet to sign in, none for none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceList {
    pub devices: Vec<Device>,
    pub current: Option<DeviceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handover_open: Option<u32>,
}

/// `last_seen` is none before the first call or launch the register
/// noted; `sandboxes` none means every sandbox, also one added later;
/// `right` is manage where a service without rights leaves it out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub id: DeviceId,
    pub name: String,
    pub created: u64,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub kind: DeviceKind,
    pub last_seen: Option<u64>,
    pub sandboxes: Option<Vec<Sid>>,
    #[serde(
        default = "DeviceRight::absent",
        deserialize_with = "crate::unknown::read"
    )]
    pub right: DeviceRight,
}

str_enum! {
    /// What a signed-in device may do. `play`: the routes of
    /// [`super::Caller::Device`]. `manage`: also those of
    /// [`super::Caller::Manage`].
    DeviceRight {
        Play = "play",
        Manage = "manage",
    }
}

impl DeviceRight {
    /// Of a service without rights: there every device manages.
    pub(super) fn absent() -> DeviceRight {
        DeviceRight::Manage
    }

    /// A right of a newer service is not this one.
    pub fn manages(self) -> bool {
        self == DeviceRight::Manage
    }
}

str_enum! {
    /// `web`: a browser or the podstage client, signed in with a token.
    /// `moonlight`: a Moonlight client, paired by its certificate.
    DeviceKind {
        Web = "web",
        Moonlight = "moonlight",
    }
}

/// Fields to change; an absent one keeps its value. `sandboxes` null
/// opens every sandbox, also one added later; a list opens only those.
/// `right` manage is taken from a local caller only.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevicePatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub sandboxes: Option<Option<Vec<Sid>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<DeviceRight>,
}

/// `right` of the new device, play without it; manage is taken from a
/// local caller only. `sandboxes` as in [`DevicePatch`], for a device that
/// only plays; absent, it opens what the caller opens. `handover` answers a
/// request of another podstage, and no other, without the two.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllowRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<DeviceRight>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub sandboxes: Option<Option<Vec<Sid>>>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub handover: bool,
}

/// The four digits a Moonlight shows while it waits to pair, and the
/// request they were typed for ([`PendingPairing::request`]). `sandboxes`
/// as in [`AllowRequest`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinRequest {
    pub request: String,
    pub pin: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub sandboxes: Option<Option<Vec<Sid>>>,
}

/// The Moonlight pairings that wait for a PIN.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingList {
    pub pending: Vec<PendingPairing>,
}

/// `request` names this pairing for [`PinRequest`]; `name` is what the
/// client gave, empty when it gave none; `address` is the client's IP;
/// `since` Unix seconds of its request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingPairing {
    pub request: String,
    pub name: String,
    pub address: String,
    pub since: u64,
}

/// `enabled` is `web.access_requests`; no requests are listed while it is off.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccessRequestList {
    pub enabled: bool,
    pub requests: Vec<AccessRequest>,
}

/// `handover`: another podstage named `name` asks for the devices of this
/// one; only a local caller answers it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccessRequest {
    pub id: String,
    pub name: String,
    pub address: String,
    pub created: u64,
    pub check: u32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub handover: bool,
}
