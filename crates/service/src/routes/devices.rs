//! The device routes: the device list, name, sandboxes and right, revoke,
//! the answers to access requests and the pairing of a Moonlight. A device
//! that manages does here what the host does, but for one thing: it lets
//! no device manage (`ops::devices`).

use podstage_core::auth::devices::Change;
use podstage_core::auth::rights::Sandboxes;
use podstage_core::ops::devices::{self, Ask};
use podstage_core::run::Caller;
use podstage_proto::api::{
    AccessRequest, AccessRequestList, AllowRequest, Device, DeviceList, DevicePatch, Empty,
    PinRequest,
};

use super::auth::with_cookie;
use super::{Answer, Handler, Reply, Req, handover, invalid};
use crate::auth::cleared_cookie;
use crate::server::Shared;

pub static HANDLERS: &[(&str, Handler)] = &[
    ("devices.list", list),
    ("devices.rename", rename),
    ("devices.revoke", revoke),
    ("devices.requests", requests),
    ("devices.allow", allow),
    ("devices.deny", deny),
    ("devices.pair", pair),
    ("devices.pending", pending),
    ("devices.handover_hosts", handover::hosts),
    ("devices.handover_start", handover::start),
    ("devices.handover", handover::read),
    ("devices.handover_cancel", handover::cancel),
    ("devices.handover_take", handover::take),
    ("devices.handover_withdraw", handover::withdraw),
];

fn device(d: podstage_core::auth::devices::Device) -> Device {
    Device {
        id: d.id,
        name: d.name,
        created: d.created,
        kind: d.kind,
        last_seen: d.last_seen,
        sandboxes: d.sandboxes.listed(),
        right: d.right,
    }
}

/// `GET /api/v1/auth/devices`.
pub fn list(shared: &Shared, req: Req) -> Answer {
    let found = devices::list(&shared.ctx, req.caller()?)?;
    let open = match podstage_core::ops::handover::open(&shared.ctx) {
        0 => None,
        open => u32::try_from(open).ok(),
    };
    Reply::ok(&DeviceList {
        devices: found.devices.into_iter().map(device).collect(),
        current: found.current,
        handover_open: open,
    })
}

/// `PATCH /api/v1/auth/devices/{device}`: name, sandboxes and right in
/// one write; `sandboxes` null opens every sandbox.
pub fn rename(shared: &Shared, req: Req) -> Answer {
    let ask: DevicePatch = req.json()?;
    let id = req.capture("device").unwrap_or_default();
    let change = Change {
        name: ask.name.as_deref(),
        sandboxes: ask.sandboxes.map(Sandboxes::from_listed),
        right: ask.right,
    };
    let changed = devices::patch(&shared.ctx, req.caller()?, id, change)?;
    Reply::ok(&device(changed))
}

/// `DELETE /api/v1/auth/devices/{device}`; revoking the calling device
/// drops its cookie.
pub fn revoke(shared: &Shared, req: Req) -> Answer {
    let _: Empty = req.json()?;
    let key = req.capture("device").unwrap_or_default();
    let caller = req.caller()?;
    let own = matches!(&caller, Caller::Device(id) if id.to_string() == key);
    devices::revoke(&shared.ctx, caller, key)?;
    let reply = Reply::ok(&Empty {})?;
    if own {
        with_cookie(reply, &cleared_cookie())
    } else {
        Ok(reply)
    }
}

/// `POST /api/v1/auth/devices/pair`: waits for the handshake.
pub fn pair(shared: &Shared, req: Req) -> Answer {
    let ask: PinRequest = req.json()?;
    let sandboxes = ask.sandboxes.map(Sandboxes::from_listed);
    let paired = devices::pair_moonlight(
        &shared.ctx,
        req.caller()?,
        &ask.request,
        &ask.pin,
        sandboxes,
    )?;
    shared.companion.forget_pushed();
    Reply::ok(&device(paired))
}

/// `GET /api/v1/auth/devices/pending`.
pub fn pending(shared: &Shared, req: Req) -> Answer {
    Reply::ok(&devices::pending(&shared.ctx, req.caller()?)?)
}

/// `GET /api/v1/auth/requests`.
pub fn requests(shared: &Shared, req: Req) -> Answer {
    let found = devices::requests(&shared.ctx, req.caller()?)?;
    Reply::ok(&AccessRequestList {
        enabled: found.enabled,
        requests: found
            .requests
            .into_iter()
            .map(|r| AccessRequest {
                id: r.id,
                name: r.name,
                address: r.address,
                created: r.created,
                check: r.check.into(),
                handover: r.handover,
            })
            .collect(),
    })
}

/// `POST /api/v1/auth/requests/{request}/allow`. The request of another
/// podstage takes `handover` and nothing else: a surface that does not know
/// one cannot allow it by mistake.
pub fn allow(shared: &Shared, req: Req) -> Answer {
    let ask: AllowRequest = req.json()?;
    let id = req.capture("request").unwrap_or_default();
    if ask.handover {
        if ask.right.is_some() || ask.sandboxes.is_some() {
            return Err(invalid("handover", "takes no right and no sandboxes"));
        }
        podstage_core::ops::handover::hand_over(&shared.ctx, &req.caller()?, id)?;
        return Reply::ok(&Empty {});
    }
    let wants = Ask {
        right: ask.right,
        sandboxes: ask.sandboxes.map(Sandboxes::from_listed),
    };
    devices::allow(&shared.ctx, req.caller()?, id, wants)?;
    Reply::ok(&Empty {})
}

/// `POST /api/v1/auth/requests/{request}/deny`.
pub fn deny(shared: &Shared, req: Req) -> Answer {
    let _: Empty = req.json()?;
    let id = req.capture("request").unwrap_or_default();
    devices::deny(&shared.ctx, req.caller()?, id)?;
    Reply::ok(&Empty {})
}
