//! Full and minimal samples of the `api::handover` objects (neutral test
//! data).

use podstage_proto::api::*;

use super::common::{Sample, sid};

pub fn f_handed_device() -> HandedDevice {
    HandedDevice {
        id: "1a2b3c4d".into(),
        name: "steamdeck".into(),
        right: DeviceRight::Manage,
    }
}

fn f_handover_code() -> HandoverCode {
    HandoverCode {
        id: "1a2b3c4d".into(),
        code: "0".repeat(64),
    }
}

fn handover_codes(codes: Vec<HandoverCode>) -> HandoverCodes {
    HandoverCodes {
        id: "0a1b2c3d".into(),
        poll: "poll-secret".into(),
        port: 47800,
        cert: "ab".repeat(32),
        codes,
    }
}

fn f_handover_done() -> HandoverDone {
    HandoverDone {
        id: "0a1b2c3d".into(),
    }
}

pub fn f_handover_offer() -> HandoverOffer {
    HandoverOffer {
        id: "0a1b2c3d".into(),
        host: "desk".into(),
        address: "192.0.2.7".into(),
        port: 47800,
        cert: "ab".repeat(32),
        code: "0".repeat(64),
    }
}

fn f_handover_host() -> HandoverHost {
    HandoverHost {
        name: "desk".into(),
        address: "192.0.2.7:47800".into(),
    }
}

fn f_handover_start() -> HandoverStart {
    HandoverStart {
        address: "192.0.2.7:47800".into(),
    }
}

fn f_handover() -> Handover {
    Handover {
        state: HandoverState::Listed,
        host: Some("desk".into()),
        address: Some("192.0.2.7:47800".into()),
        check: Some(42),
        devices: Some(vec![f_handed_device()]),
    }
}

fn m_handover() -> Handover {
    Handover {
        state: HandoverState::None,
        host: None,
        address: None,
        check: None,
        devices: None,
    }
}

fn f_handover_pick() -> HandoverPick {
    HandoverPick {
        id: "1a2b3c4d".into(),
        right: Some(DeviceRight::Play),
        sandboxes: Some(Some(vec![sid("stream-a")])),
    }
}

fn m_handover_pick() -> HandoverPick {
    HandoverPick {
        id: "1a2b3c4d".into(),
        right: None,
        sandboxes: None,
    }
}

pub fn samples(out: &mut Vec<Sample>) {
    out.push(sample!(HandedDevice, f_handed_device(), f_handed_device()));
    out.push(sample!(
        HandoverCodes,
        handover_codes(vec![f_handover_code()]),
        handover_codes(vec![])
    ));
    out.push(sample!(HandoverCode, f_handover_code(), f_handover_code()));
    out.push(sample!(HandoverDone, f_handover_done(), f_handover_done()));
    out.push(sample!(
        HandoverOffer,
        f_handover_offer(),
        f_handover_offer()
    ));
    out.push(sample!(
        HandoverHosts,
        HandoverHosts {
            hosts: vec![f_handover_host()]
        },
        HandoverHosts { hosts: vec![] }
    ));
    out.push(sample!(HandoverHost, f_handover_host(), f_handover_host()));
    out.push(sample!(
        HandoverStart,
        f_handover_start(),
        f_handover_start()
    ));
    out.push(sample!(Handover, f_handover(), m_handover()));
    out.push(sample!(
        HandoverTake,
        HandoverTake {
            devices: vec![m_handover_pick()]
        },
        HandoverTake { devices: vec![] }
    ));
    out.push(sample!(HandoverPick, f_handover_pick(), m_handover_pick()));
}
