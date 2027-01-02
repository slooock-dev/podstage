//! Full and minimal samples of the `api::devices` objects (neutral test data).

use podstage_proto::api::*;

use super::common::{Sample, did, sid};

pub fn f_device_list() -> DeviceList {
    DeviceList {
        devices: vec![f_device()],
        current: Some(did("0a1b2c3d")),
        handover_open: Some(2),
    }
}

pub fn m_device_list() -> DeviceList {
    DeviceList {
        devices: vec![],
        current: None,
        handover_open: None,
    }
}

pub fn f_device() -> Device {
    Device {
        id: did("0a1b2c3d"),
        name: "steamdeck".into(),
        created: 1797490000,
        kind: DeviceKind::Moonlight,
        last_seen: Some(1797490060),
        sandboxes: Some(vec![sid("stream-a"), sid("stream-b")]),
        right: DeviceRight::Play,
    }
}

pub fn m_device() -> Device {
    Device {
        id: did("0a1b2c3d"),
        name: "steamdeck".into(),
        created: 1797490000,
        kind: DeviceKind::Web,
        last_seen: None,
        sandboxes: None,
        right: DeviceRight::Manage,
    }
}

pub fn f_device_patch() -> DevicePatch {
    DevicePatch {
        name: Some("tablet".into()),
        sandboxes: Some(Some(vec![sid("stream-a")])),
        right: Some(DeviceRight::Play),
    }
}

pub fn m_device_patch() -> DevicePatch {
    DevicePatch::default()
}

pub fn f_allow_request() -> AllowRequest {
    AllowRequest {
        right: Some(DeviceRight::Play),
        sandboxes: Some(Some(vec![sid("stream-a")])),
        handover: true,
    }
}

pub fn m_allow_request() -> AllowRequest {
    AllowRequest::default()
}

pub fn f_access_request_list() -> AccessRequestList {
    AccessRequestList {
        enabled: true,
        requests: vec![f_access_request()],
    }
}

pub fn m_access_request_list() -> AccessRequestList {
    AccessRequestList {
        enabled: true,
        requests: vec![],
    }
}

pub fn f_access_request() -> AccessRequest {
    AccessRequest {
        id: "r1".into(),
        name: "tablet".into(),
        address: "192.168.1.50".into(),
        created: 1797490000,
        check: 42,
        handover: true,
    }
}

pub fn m_access_request() -> AccessRequest {
    AccessRequest {
        id: "r1".into(),
        name: "tablet".into(),
        address: "192.168.1.50".into(),
        created: 1797490000,
        check: 42,
        handover: false,
    }
}

pub fn f_pin_request() -> PinRequest {
    PinRequest {
        request: "5f1c9a0e".into(),
        pin: "0042".into(),
        sandboxes: Some(Some(vec![sid("stream-a")])),
    }
}

pub fn m_pin_request() -> PinRequest {
    PinRequest {
        request: "5f1c9a0e".into(),
        pin: "0042".into(),
        sandboxes: None,
    }
}

pub fn f_pending_list() -> PendingList {
    PendingList {
        pending: vec![f_pending_pairing()],
    }
}

pub fn m_pending_list() -> PendingList {
    PendingList { pending: vec![] }
}

pub fn f_pending_pairing() -> PendingPairing {
    PendingPairing {
        request: "5f1c9a0e".into(),
        address: "192.168.1.50".into(),
        name: "tablet".into(),
        since: 1797490000,
    }
}

pub fn m_pending_pairing() -> PendingPairing {
    PendingPairing {
        request: "5f1c9a0e".into(),
        address: "192.168.1.50".into(),
        name: String::new(),
        since: 1797490000,
    }
}

pub fn samples(out: &mut Vec<Sample>) {
    out.push(sample!(DeviceList, f_device_list(), m_device_list()));
    out.push(sample!(Device, f_device(), m_device()));
    out.push(sample!(DevicePatch, f_device_patch(), m_device_patch()));
    out.push(sample!(AllowRequest, f_allow_request(), m_allow_request()));
    out.push(sample!(PinRequest, f_pin_request(), m_pin_request()));
    out.push(sample!(PendingList, f_pending_list(), m_pending_list()));
    out.push(sample!(
        PendingPairing,
        f_pending_pairing(),
        m_pending_pairing()
    ));
    out.push(sample!(
        AccessRequestList,
        f_access_request_list(),
        m_access_request_list()
    ));
    out.push(sample!(
        AccessRequest,
        f_access_request(),
        m_access_request()
    ));
}
