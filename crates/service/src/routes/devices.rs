//! The device routes: the device list, name and sandboxes, revoke, the
//! answers to access requests and the pairing of a Moonlight. A signed-in device does what the host
//! does, its own rights included (rights are a play filter: design 6.6).

use podstage_core::auth::rights::Sandboxes;
use podstage_core::ops::devices;
use podstage_core::run::Caller;
use podstage_proto::api::{
    AccessRequest, AccessRequestList, Device, DeviceList, DevicePatch, Empty, PinRequest,
};

use super::auth::with_cookie;
use super::{Answer, Handler, Reply, Req};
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
];

fn device(d: podstage_core::auth::devices::Device) -> Device {
    Device {
        id: d.id,
        name: d.name,
        created: d.created,
        kind: d.kind,
        last_seen: d.last_seen,
        sandboxes: d.sandboxes.listed(),
    }
}

/// `GET /api/v1/auth/devices`.
pub fn list(shared: &Shared, req: Req) -> Answer {
    let found = devices::list(&shared.ctx, req.caller()?)?;
    Reply::ok(&DeviceList {
        devices: found.devices.into_iter().map(device).collect(),
        current: found.current,
    })
}

/// `PATCH /api/v1/auth/devices/{device}`: name and sandboxes in one
/// write; `sandboxes` null opens every sandbox.
pub fn rename(shared: &Shared, req: Req) -> Answer {
    let ask: DevicePatch = req.json()?;
    let id = req.capture("device").unwrap_or_default();
    let sandboxes = ask.sandboxes.map(Sandboxes::from_listed);
    let changed = devices::patch(
        &shared.ctx,
        req.caller()?,
        id,
        ask.name.as_deref(),
        sandboxes,
    )?;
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
    let paired = devices::pair_moonlight(&shared.ctx, req.caller()?, &ask.request, &ask.pin)?;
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
            })
            .collect(),
    })
}

/// `POST /api/v1/auth/requests/{request}/allow`.
pub fn allow(shared: &Shared, req: Req) -> Answer {
    answer(shared, &req, devices::allow)
}

/// `POST /api/v1/auth/requests/{request}/deny`.
pub fn deny(shared: &Shared, req: Req) -> Answer {
    answer(shared, &req, devices::deny)
}

fn answer(
    shared: &Shared,
    req: &Req,
    op: fn(&podstage_core::run::Ctx, Caller, &str) -> podstage_core::error::Result<()>,
) -> Answer {
    let _: Empty = req.json()?;
    let id = req.capture("request").unwrap_or_default();
    op(&shared.ctx, req.caller()?, id)?;
    Reply::ok(&Empty {})
}
