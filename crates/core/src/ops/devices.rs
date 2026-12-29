//! Devices, invites and access requests for every surface. A signed-in
//! device does what the local caller does (the client contract's `auth.*`
//! and `devices.*` routes): either lists, renames, revokes and sets the
//! sandboxes of any device, the calling one included (rights are a play
//! filter, not a security boundary: design 6.6), lists the waiting
//! requests, allows or denies any of them, and creates a plain invite. The
//! caller decides only these:
//!
//! - `current` of the device list is the calling device, None for the
//!   local caller.
//! - A link invite and a logout act on the caller's own sign-in: the
//!   device and the token come from the caller's authentication, never
//!   from a request body (R-AUT-07, F-AUT-02). A local caller has none:
//!   `invalid`.
//! - Revoke names a device by id; the local caller also by name, an id
//!   winning over an equal name (F-AUT-05: by id, the CLI also by name).
//!   [`set_sandboxes`] takes both forms and is the local caller's only.
//! - While access requests are off, the request list of a device caller
//!   is empty; the local caller sees what waits (the CLI lists the store
//!   as it is).
//!
//! A Moonlight pairs by the PIN it shows, through the head
//! ([`pair_moonlight`]): any caller, no running session. The PIN names the
//! waiting request the user saw ([`pending`], name and address), never
//! whichever waits.
//!
//! Signing in with a code, asking, polling and cancelling are open: an unauthenticated
//! device is no caller yet, so these take none.

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use podstage_proto::api::{DeviceKind, PendingList, PendingPairing};
use podstage_proto::host::{MAX_PAIR_REQUEST_BYTES, PairDone, Pending};
use podstage_proto::{Code, DeviceId};

use crate::auth::Secret;
use crate::auth::devices::{self, Device};
use crate::auth::invite::{self, Invite};
use crate::auth::requests::{self, AccessRequest, AccessState, AccessTicket};
use crate::auth::rights::{self, Sandboxes};
use crate::config::{self, has_category_c};
use crate::error::{Error, Result};
use crate::ops::host;
use crate::run::{Caller, Ctx};
use crate::session::headlink::{self, Head};

/// What a pairing waits for the head's answer: the head gives the
/// handshake 30 s and must answer before this ends.
pub const PAIR_WAIT: Duration = Duration::from_secs(60);

/// What a pairing or the pending list waits for the head socket.
pub const HEAD_CONNECT: Duration = Duration::from_secs(2);

/// The certificate size the list keeps room for before a handshake: a
/// Moonlight's is near 1100 base64 characters.
const RESERVED_CERT: usize = 2048;

/// The name of a Moonlight that gave none.
const UNNAMED: &str = "Moonlight";

/// The devices; `current` is the calling device, None for a local caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceList {
    pub devices: Vec<Device>,
    pub current: Option<DeviceId>,
}

/// The requests waiting for an answer; `enabled` is `[web]
/// access_requests`. While it is off a device caller gets none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessRequestList {
    pub enabled: bool,
    pub requests: Vec<AccessRequest>,
}

/// The base URLs of a service bound to `ip`, which invite links and the
/// web address are built on: that address, or for the wildcard (the LAN
/// bind) one per address of `lan`, else the host's `.local` name. Never
/// loopback for the wildcard: another device cannot reach it. `lan` can
/// list container bridges; which one a device reaches only the device
/// knows. `port` is the one served, which `serve --port` sets over the
/// config's.
pub fn base_urls(ip: IpAddr, lan: &[Ipv4Addr], host: &str, port: u16) -> Vec<String> {
    let hosts: Vec<String> = match ip {
        ip if !ip.is_unspecified() => vec![match ip {
            IpAddr::V4(v4) => v4.to_string(),
            IpAddr::V6(v6) => format!("[{v6}]"),
        }],
        _ if lan.is_empty() => vec![format!("{host}.local")],
        _ => lan.iter().map(ToString::to_string).collect(),
    };
    hosts.iter().map(|h| format!("http://{h}:{port}")).collect()
}

fn not_found() -> Error {
    Error::new(Code::NotFound, "no device with this id")
}

pub fn list(ctx: &Ctx, caller: Caller) -> Result<DeviceList> {
    Ok(DeviceList {
        devices: devices::list(ctx)?,
        current: match caller {
            Caller::Device(id) => Some(id),
            Caller::Local => None,
        },
    })
}

/// Changes the name and the sandboxes of device `device` (its id) in one
/// write (`devices::patch`), for any caller and any device, the calling
/// one included. `not_found` for an unknown id or one of another form,
/// `bad_device` for a refused name, `invalid` (field `sandboxes`) for a
/// name that is no configured sandbox.
pub fn patch(
    ctx: &Ctx,
    _caller: Caller,
    device: &str,
    name: Option<&str>,
    sandboxes: Option<Sandboxes>,
) -> Result<Device> {
    let id = DeviceId::parse(device).map_err(|_| not_found())?;
    devices::patch(ctx, &id, name, sandboxes)
}

/// Sets the sandboxes of `device`, an id or, an id winning, a name
/// (`devices::set_sandboxes`): for the local caller's command line, which
/// names devices as it revokes them.
pub fn set_sandboxes(ctx: &Ctx, device: &str, sandboxes: Sandboxes) -> Result<Device> {
    devices::set_sandboxes(ctx, device, sandboxes)
}

/// Revokes `device`, for any caller and any device: an id, or for the
/// local caller also a name. `not_found` when it names no device.
pub fn revoke(ctx: &Ctx, caller: Caller, device: &str) -> Result<()> {
    match caller {
        Caller::Device(_) => {
            let id = DeviceId::parse(device).map_err(|_| not_found())?;
            devices::revoke(ctx, &id)
        }
        Caller::Local => devices::revoke_by_id_or_name(ctx, device),
    }
}

/// A new invite; `link` ties it to the calling device.
pub fn invite(ctx: &Ctx, caller: Caller, link: bool) -> Result<Invite> {
    match (link, caller) {
        (false, _) => invite::create(ctx, None),
        (true, Caller::Device(id)) => invite::create(ctx, Some(&id)),
        (true, Caller::Local) => Err(Error::new(
            Code::Invalid,
            "a link invite needs a signed-in device; the host has none",
        )),
    }
}

/// Whether `code` is the live invite's; a wrong one spends a try.
pub fn invite_live(ctx: &Ctx, code: &str) -> Result<bool> {
    invite::is_live(ctx, code)
}

/// Ends the caller's sign-in: `token` is the one its request carried.
pub fn logout(ctx: &Ctx, caller: Caller, token: &str) -> Result<()> {
    match caller {
        Caller::Device(_) => devices::sign_out(ctx, token),
        Caller::Local => Err(Error::new(Code::Invalid, "the host has no sign-in to end")),
    }
}

/// The waiting requests. While access requests are off a device caller
/// gets none; the local caller gets them still, as the store holds them
/// (a failed deny at the switch-off leaves some), and `enabled` tells a
/// surface to hide them.
pub fn requests(ctx: &Ctx, caller: Caller) -> Result<AccessRequestList> {
    let enabled = config::load(ctx)?.web.access_requests;
    Ok(AccessRequestList {
        enabled,
        requests: if enabled || caller == Caller::Local {
            requests::pending(ctx)
        } else {
            Vec::new()
        },
    })
}

pub fn allow(ctx: &Ctx, _caller: Caller, request: &str) -> Result<()> {
    requests::allow(ctx, request)
}

pub fn deny(ctx: &Ctx, _caller: Caller, request: &str) -> Result<()> {
    requests::deny(ctx, request)
}

/// `invalid` (field `pin`) unless `pin` is four digits.
pub fn check_pin(pin: &str) -> Result<()> {
    if pin.len() != 4 || !pin.bytes().all(|b| b.is_ascii_digit()) {
        return Err(config::field("pin", "is four digits"));
    }
    Ok(())
}

/// Hands `pin` to the Moonlight pairing request `request`, stores the
/// paired certificate as a device that opens what `caller` opens (a device
/// never hands out more than it has; the local caller opens every sandbox;
/// a certificate paired already keeps its device and rights), paired by a
/// device caller, and sends the head the new
/// list at once: the head serves a certificate only once `devices.set`
/// lists it. `invalid` (field `pin`) unless the PIN is four digits, (field
/// `request`) unless the id is 1 to 64 bytes, `host_offline` without a
/// proven head, `image_missing` for a head of another contract,
/// `no_pending` when that request is gone, `pair_failed`, and
/// `too_many` when the device would take the list past the head socket's
/// line limit: past it no list reaches the head. That is checked before
/// the PIN goes out, so Moonlight never ends as paired with a host that
/// stores nothing, and again on the real certificate.
/// A list the head does not take after the device is stored is a warn
/// line: the companion sends it again.
pub fn pair_moonlight(ctx: &Ctx, caller: Caller, request: &str, pin: &str) -> Result<Device> {
    check_pin(pin)?;
    if request.is_empty() || request.len() > MAX_PAIR_REQUEST_BYTES {
        return Err(config::field("request", "names no pairing request"));
    }
    room(ctx, &caller)?;
    let mut head = Head::connect(ctx, HEAD_CONNECT).map_err(offline)?;
    let done = head.pair_pin(request, pin, PAIR_WAIT).map_err(gone)?;
    let device = register(ctx, &caller, &done)?;
    let told = devices::moonlight(ctx)
        .and_then(|paired| host::head_devices(ctx, paired))
        .and_then(|list| head.devices_set(list));
    if let Err(e) = told {
        log::warn!("device {} is paired, the head not told yet: {e}", device.id);
    }
    Ok(device)
}

/// Room in the head's list for one more device before its certificate is
/// known: the list with a stand-in of [`RESERVED_CERT`] base64 characters.
fn room(ctx: &Ctx, caller: &Caller) -> Result<()> {
    let id = DeviceId::parse("00000000")
        .map_err(|e| Error::new(Code::Internal, format!("a stand-in id: {e}")))?;
    let stand_in = Device {
        id,
        name: "\u{10000}".repeat(devices::NAME_MAX),
        created: 0,
        kind: DeviceKind::Moonlight,
        last_seen: None,
        sandboxes: rights::of(ctx, caller)?,
    };
    let cert = format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
        "A".repeat(RESERVED_CERT)
    );
    let mut paired = devices::moonlight(ctx)?;
    paired.push((stand_in, cert, "0".repeat(64)));
    fits(ctx, paired)
}

fn fits(ctx: &Ctx, paired: Vec<(Device, String, String)>) -> Result<()> {
    if headlink::devices_fit(&host::head_devices(ctx, paired)?) {
        return Ok(());
    }
    Err(Error::new(
        Code::TooMany,
        "the head's device list is full; remove a Moonlight device first",
    ))
}

fn register(ctx: &Ctx, caller: &Caller, done: &PairDone) -> Result<Device> {
    let by = match caller {
        Caller::Device(id) => Some(id),
        Caller::Local => None,
    };
    devices::add_moonlight_if(
        ctx,
        &client_name(&done.name),
        &done.cert,
        by,
        || rights::of(ctx, caller),
        |paired| fits(ctx, paired.to_vec()),
    )
    .map_err(|e| {
        // The only invalid input left is the head's certificate.
        if e.code == Code::Invalid {
            Error::new(Code::PairFailed, e.detail)
        } else {
            e
        }
    })
}

/// The client's own name as a device name may be: the client chooses it
/// freely, and a refusal after the handshake would leave it paired on its
/// side only.
fn client_name(given: &str) -> String {
    match printable(given) {
        name if name.is_empty() => UNNAMED.to_owned(),
        name => name,
    }
}

/// `given` without control and format characters, trimmed, at most as long
/// as a device name.
fn printable(given: &str) -> String {
    let kept: String = given
        .chars()
        .filter(|c| !has_category_c(c.encode_utf8(&mut [0; 4])))
        .collect();
    let name: String = kept.trim().chars().take(devices::NAME_MAX).collect();
    name.trim().to_owned()
}

/// The Moonlight pairings that wait for a PIN. `host_offline` without a
/// proven head, `image_missing` for a head of another contract.
pub fn pending(ctx: &Ctx, _caller: Caller) -> Result<PendingList> {
    let mut head = Head::connect(ctx, HEAD_CONNECT).map_err(offline)?;
    let pending = head.pair_pending().map_err(gone)?;
    Ok(PendingList {
        pending: waiting(pending),
    })
}

/// The head's waiting pairings as every surface shows them: the name
/// without control characters (the client chooses it, and a terminal or
/// tray would act on them), the address IPv4-mapped as IPv4.
pub fn waiting(pending: Vec<Pending>) -> Vec<PendingPairing> {
    pending
        .into_iter()
        .map(|p| PendingPairing {
            request: p.request,
            name: printable(&p.name),
            address: p.address.to_canonical().to_string(),
            since: p.since,
        })
        .collect()
}

/// No head to talk to, whatever the reason; a head of another contract
/// keeps its own code, which a retry cannot mend.
fn offline(e: Error) -> Error {
    match e.code {
        Code::ImageMissing => e,
        _ => Error::new(Code::HostOffline, e.detail),
    }
}

/// A head lost under a call is offline; its own refusals stay.
fn gone(e: Error) -> Error {
    match e.code {
        Code::NoAnswer | Code::Forbidden => offline(e),
        _ => e,
    }
}

/// Open: signs in with an invite code.
pub fn pair(ctx: &Ctx, code: &str, device: &str) -> Result<Secret> {
    invite::redeem(ctx, code, device)
}

/// Open: asks for access without a code; `address` is the connected
/// peer's, as the service derived it.
pub fn ask(ctx: &Ctx, device: &str, address: &str) -> Result<AccessTicket> {
    requests::ask(ctx, device, address)
}

/// Open: the answer for the holder of the poll secret.
pub fn poll(ctx: &Ctx, request: &str, poll: &str) -> Result<AccessState> {
    requests::poll(ctx, request, poll)
}

/// Open: the requester withdraws its request.
pub fn cancel(ctx: &Ctx, request: &str, poll: &str) -> Result<()> {
    requests::cancel(ctx, request, poll)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_base_urls_name_every_address_a_device_can_try() {
        let any = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
        let lan = [Ipv4Addr::new(192, 168, 1, 50), Ipv4Addr::new(10, 89, 0, 1)];
        assert_eq!(
            base_urls(any, &lan, "podstage", 47900),
            ["http://192.168.1.50:47900", "http://10.89.0.1:47900"]
        );
        // The LAN bind with no address known names the host, never loopback.
        assert_eq!(
            base_urls(any, &[], "podstage", 47900),
            ["http://podstage.local:47900"]
        );
        let one = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50));
        assert_eq!(
            base_urls(one, &lan, "podstage", 1),
            ["http://192.168.1.50:1"]
        );
        let six = IpAddr::V6(std::net::Ipv6Addr::LOCALHOST);
        assert_eq!(base_urls(six, &[], "podstage", 1), ["http://[::1]:1"]);
    }
}
