//! One podstage takes over the devices of another: the request a local
//! caller alone answers, the list it gives, the invites the new host makes
//! and the offers the old one keeps.

#[path = "auth_handover/invites.rs"]
mod invites;
#[path = "auth_handover/offers.rs"]
mod offers;
#[path = "auth_handover/request.rs"]
mod request;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use podstage_core::auth::devices::{self, Device};
use podstage_core::auth::handover::Giving;
use podstage_core::auth::requests::{AccessState, AccessTicket};
use podstage_core::auth::rights::Sandboxes;
use podstage_core::ops::handover as ops;
use podstage_core::run::{Caller, Ctx};
use podstage_proto::api::{DeviceRight, HandedDevice, HandoverCode, HandoverCodes};
use podstage_testkit::sid;

use crate::auth_support::{A, World, poll};

/// The certificates of two podstages.
const CERT: &str = "abababababababababababababababababababababababababababababababab";
const OTHER_CERT: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

const INVITES: &str = "handover_invites.json";
const OFFERS: &str = "handover_offers.json";

/// 30 days.
const TTL: u64 = 30 * 24 * 3600;

fn only(names: &[&str]) -> Sandboxes {
    Sandboxes::Only(names.iter().map(|n| sid(n)).collect())
}

fn as_device(d: &Device) -> Caller {
    Caller::Device(d.id.clone())
}

/// Writes a config of the sandboxes `names`.
fn sandboxes(ctx: &Ctx, names: &[&str]) {
    let mut text = String::from("schema = 1\n");
    for (i, name) in names.iter().enumerate() {
        let base = 47989 + 300 * i;
        text.push_str(&format!(
            "[[sandbox]]\nname = {name:?}\nport_base = {base}\n"
        ));
    }
    fs::create_dir_all(&ctx.paths.config_dir).unwrap();
    fs::write(ctx.paths.config_file(), text).unwrap();
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// A device that signed in at `w`, managing if asked.
fn device(w: &World, name: &str, right: DeviceRight) -> Device {
    let (found, _) = w.sign_in(name);
    if right.manages() {
        return devices::set_right(&w.ctx, found.id.as_str(), right).unwrap();
    }
    found
}

/// What an allowed handover of `w` gives the podstage that asked from `A`.
fn handed(w: &World) -> (AccessTicket, Vec<HandedDevice>, Giving) {
    let ticket = ops::ask(&w.ctx, "desk", A).unwrap();
    ops::hand_over(&w.ctx, &Caller::Local, &ticket.id).unwrap();
    match poll(w, &ticket) {
        AccessState::HandedOver { devices, giving } => (ticket, devices, giving),
        other => panic!("not handed over: {other:?}"),
    }
}

/// A code of the right form, told apart by `n`.
fn code(n: usize) -> String {
    format!("{n:064x}")
}

/// What the new host sends for `devices`: the codes 1, 2 ...
fn sent(ticket: &AccessTicket, devices: &[HandedDevice], cert: &str) -> HandoverCodes {
    HandoverCodes {
        id: ticket.id.clone(),
        poll: ticket.poll.as_str().to_owned(),
        port: 47800,
        cert: cert.to_owned(),
        codes: devices
            .iter()
            .enumerate()
            .map(|(i, d)| HandoverCode {
                id: d.id.clone(),
                code: code(i + 1),
            })
            .collect(),
    }
}
