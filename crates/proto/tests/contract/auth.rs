//! Full and minimal samples of the `api::auth` objects (neutral test data).

use podstage_proto::api::*;

use super::common::{Sample, sid};

pub fn f_pair_request() -> PairRequest {
    PairRequest {
        code: "ABC234".into(),
        device: "steamdeck".into(),
    }
}

pub fn m_pair_request() -> PairRequest {
    PairRequest {
        code: "ABC234".into(),
        device: "steamdeck".into(),
    }
}

pub fn f_token() -> Token {
    Token {
        token: "secret".into(),
    }
}

pub fn m_token() -> Token {
    Token {
        token: "secret".into(),
    }
}

pub fn f_access_ask() -> AccessAsk {
    AccessAsk {
        device: "tablet".into(),
        handover: true,
    }
}

pub fn m_access_ask() -> AccessAsk {
    AccessAsk {
        device: "tablet".into(),
        handover: false,
    }
}

pub fn f_access_ticket() -> AccessTicket {
    AccessTicket {
        id: "r1".into(),
        poll: "poll-secret".into(),
        check: 42,
    }
}

pub fn m_access_ticket() -> AccessTicket {
    AccessTicket {
        id: "r1".into(),
        poll: "poll-secret".into(),
        check: 42,
    }
}

pub fn f_access_poll() -> AccessPoll {
    AccessPoll {
        id: "r1".into(),
        poll: "poll-secret".into(),
        cookie: true,
    }
}

pub fn m_access_poll() -> AccessPoll {
    AccessPoll {
        id: "r1".into(),
        poll: "poll-secret".into(),
        cookie: false,
    }
}

pub fn f_access_poll_state() -> AccessPollState {
    AccessPollState {
        state: AccessState::Pending,
        token: Some("secret".into()),
        devices: Some(vec![super::handover::f_handed_device()]),
    }
}

pub fn m_access_poll_state() -> AccessPollState {
    AccessPollState {
        state: AccessState::Pending,
        token: None,
        devices: None,
    }
}

pub fn f_access_cancel() -> AccessCancel {
    AccessCancel {
        id: "r1".into(),
        poll: "poll-secret".into(),
    }
}

pub fn m_access_cancel() -> AccessCancel {
    AccessCancel {
        id: "r1".into(),
        poll: "poll-secret".into(),
    }
}

pub fn f_invite_request() -> InviteRequest {
    InviteRequest {
        link: true,
        right: Some(DeviceRight::Play),
        sandboxes: Some(Some(vec![sid("stream-a")])),
    }
}

pub fn m_invite_request() -> InviteRequest {
    InviteRequest::default()
}

pub fn f_invite() -> Invite {
    Invite {
        code: "ABC234".into(),
        url: "http://192.168.1.50:47800/i/ABC234".into(),
        urls: vec!["http://192.168.1.50:47800/i/ABC234".into()],
        expires: 1797500000,
        device: Some("steamdeck".to_owned()),
    }
}

pub fn m_invite() -> Invite {
    Invite {
        code: "ABC234".into(),
        url: "http://192.168.1.50:47800/i/ABC234".into(),
        urls: vec![],
        expires: 1797500000,
        device: None,
    }
}

pub fn f_local_ticket_request() -> LocalTicketRequest {
    LocalTicketRequest {
        page: Some(WebPage::Setup),
    }
}

pub fn m_local_ticket_request() -> LocalTicketRequest {
    LocalTicketRequest { page: None }
}

pub fn f_local_ticket() -> LocalTicket {
    LocalTicket {
        ticket: "00ff".into(),
        url: "http://127.0.0.1:47900/local?t=00ff".into(),
    }
}

pub fn m_local_ticket() -> LocalTicket {
    f_local_ticket()
}

pub fn f_local_open() -> LocalOpen {
    LocalOpen { t: "00ff".into() }
}

pub fn m_local_open() -> LocalOpen {
    f_local_open()
}

pub fn samples(out: &mut Vec<Sample>) {
    out.push(sample!(PairRequest, f_pair_request(), m_pair_request()));
    out.push(sample!(Token, f_token(), m_token()));
    out.push(sample!(AccessAsk, f_access_ask(), m_access_ask()));
    out.push(sample!(AccessTicket, f_access_ticket(), m_access_ticket()));
    out.push(sample!(AccessPoll, f_access_poll(), m_access_poll()));
    out.push(sample!(
        AccessPollState,
        f_access_poll_state(),
        m_access_poll_state()
    ));
    out.push(sample!(AccessCancel, f_access_cancel(), m_access_cancel()));
    out.push(sample!(
        InviteRequest,
        f_invite_request(),
        m_invite_request()
    ));
    out.push(sample!(Invite, f_invite(), m_invite()));
    out.push(sample!(
        LocalTicketRequest,
        f_local_ticket_request(),
        m_local_ticket_request()
    ));
    out.push(sample!(LocalTicket, f_local_ticket(), m_local_ticket()));
    out.push(sample!(LocalOpen, f_local_open(), m_local_open()));
}
