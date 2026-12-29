//! The auth routes: sign-in with an invite code or an access request, the
//! invite, sign-out, and the local web session's ticket and its trade. A
//! token leaves only in the answer of `pair` and of the poll that mints it,
//! never in a `Location` and never in a log line (R-AUT-08).

use std::net::{IpAddr, Ipv4Addr};

use hyper::StatusCode;
use hyper::header::{CACHE_CONTROL, HeaderValue, LOCATION, REFERRER_POLICY, SET_COOKIE};
use podstage_core::auth::requests::AccessState as Picked;
use podstage_core::config;
use podstage_core::ops::devices;
use podstage_proto::api::{
    AccessAsk, AccessCancel, AccessPoll, AccessPollState, AccessState, AccessTicket, Empty, Invite,
    InviteRequest, LocalTicket, LocalTicketRequest, PairRequest, Token, WebPage,
};
use podstage_proto::{Code, Sid};

use super::{Answer, Handler, Refusal, Reply, Req};
use crate::auth::{cleared_cookie, token_cookie};
use crate::guards;
use crate::local;
use crate::server::Shared;

pub static HANDLERS: &[(&str, Handler)] = &[
    ("auth.pair", pair),
    ("auth.request", request),
    ("auth.request_poll", request_poll),
    ("auth.request_cancel", request_cancel),
    ("auth.invite", invite),
    ("auth.logout", logout),
    ("auth.local_ticket", local_ticket),
    ("auth.local_open", local_open),
];

/// The address key of a request over the unix socket, which has no peer.
const SOCKET_ADDRESS: &str = "local";

/// `reply` with a `Set-Cookie` of `cookie`.
pub(super) fn with_cookie(reply: Reply, cookie: &str) -> Result<Reply, Refusal> {
    let value = HeaderValue::from_str(cookie)
        .map_err(|_| Refusal::new(Code::Internal, "the cookie is no header value"))?;
    Ok(reply.header(SET_COOKIE, value))
}

/// `POST /api/v1/auth/pair`: the token in the body and as the cookie.
pub fn pair(shared: &Shared, req: Req) -> Answer {
    let ask: PairRequest = req.json()?;
    let token = devices::pair(&shared.ctx, &ask.code, &ask.device)?.into_string();
    let cookie = token_cookie(&token);
    with_cookie(Reply::ok(&Token { token })?, &cookie)
}

/// `POST /api/v1/auth/request`. The address the host is shown, and the
/// limit counts per, is the connected peer's, never a header's and without
/// its port (R-AUT-09).
pub fn request(shared: &Shared, req: Req) -> Answer {
    let ask: AccessAsk = req.json()?;
    let address = req.peer.map_or_else(
        || SOCKET_ADDRESS.to_owned(),
        |p| p.addr.ip().to_canonical().to_string(),
    );
    let ticket = devices::ask(&shared.ctx, &ask.device, &address)?;
    Reply::ok(&AccessTicket {
        id: ticket.id,
        poll: ticket.poll.into_string(),
        check: ticket.check.into(),
    })
}

/// `POST /api/v1/auth/request/poll`. The token comes once: in the body, or
/// with `cookie` only as the cookie.
pub fn request_poll(shared: &Shared, req: Req) -> Answer {
    let ask: AccessPoll = req.json()?;
    let (state, token) = match devices::poll(&shared.ctx, &ask.id, &ask.poll)? {
        Picked::Pending => (AccessState::Pending, None),
        Picked::Allowed { token } => (AccessState::Allowed, Some(token.into_string())),
        Picked::Denied => (AccessState::Denied, None),
        Picked::Expired => (AccessState::Expired, None),
        Picked::Unknown => (AccessState::Unknown, None),
    };
    match token {
        Some(token) if ask.cookie => {
            let cookie = token_cookie(&token);
            with_cookie(Reply::ok(&AccessPollState { state, token: None })?, &cookie)
        }
        token => Reply::ok(&AccessPollState { state, token }),
    }
}

/// `POST /api/v1/auth/request/cancel`: `{}` whether or not anything was
/// removed, so it says nothing about ids or secrets (R-AUT-10).
pub fn request_cancel(shared: &Shared, req: Req) -> Answer {
    let ask: AccessCancel = req.json()?;
    devices::cancel(&shared.ctx, &ask.id, &ask.poll)?;
    Reply::ok(&Empty {})
}

/// `POST /api/v1/auth/invite`. A link invite adds to the calling device,
/// whose id comes from its token and never from the body (R-AUT-07).
pub fn invite(shared: &Shared, req: Req) -> Answer {
    let ask: InviteRequest = req.json()?;
    let made = devices::invite(&shared.ctx, req.caller()?, ask.link).map_err(|e| {
        // Revoked between the token check and here: the sign-in is gone.
        if e.code == Code::BadDevice {
            Refusal::new(Code::Unauthorized, "this device was revoked")
        } else {
            e.into()
        }
    })?;
    let code = made.code.as_str().to_owned();
    let bases = served_urls(shared);
    let urls: Vec<String> = bases.iter().map(|b| format!("{b}/i/{code}")).collect();
    let base = device_base(&req, &bases)?;
    Reply::ok(&Invite {
        url: format!("{base}/i/{code}"),
        urls,
        code,
        expires: made.expires,
        device: made.device,
    })
}

/// `POST /api/v1/auth/logout`: ends the calling token and drops the cookie.
pub fn logout(shared: &Shared, req: Req) -> Answer {
    let _: Empty = req.json()?;
    let token = req.token.as_ref().map_or("", |t| t.as_str());
    devices::logout(&shared.ctx, req.caller()?, token)?;
    with_cookie(Reply::ok(&Empty {})?, &cleared_cookie())
}

/// Where a device reaches this service, from the address bound now.
fn served_urls(shared: &Shared) -> Vec<String> {
    let (ip, port) = match shared.tcp_addr() {
        Some(addr) => (addr.ip(), addr.port()),
        // No bind succeeded, so no URL works; the config's port names
        // the one that was asked for.
        None => {
            let port = config::load(&shared.ctx)
                .map_or_else(|_| config::WebConfig::default().port, |c| c.web.port);
            (IpAddr::V4(Ipv4Addr::LOCALHOST), port)
        }
    };
    let lan = if ip.is_unspecified() {
        guards::lan_addresses(&shared.ctx)
    } else {
        Vec::new()
    };
    devices::base_urls(ip, &lan, &guards::host_name(), port)
}

/// The base URL for another device: the address this browser used, which
/// reaches the host by definition, unless that is loopback (the host's own
/// browser), then the first of `bases`.
fn device_base(req: &Req, bases: &[String]) -> Result<String, Refusal> {
    let host = guards::host(&req.headers)?;
    if guards::is_loopback(&host.name) {
        bases
            .first()
            .cloned()
            .ok_or_else(|| Refusal::new(Code::Internal, "the service has no address"))
    } else {
        Ok(format!("http://{}", host.display()))
    }
}

/// `POST /api/v1/auth/local-ticket`, a socket route: a ticket and the
/// loopback address that trades it. The pipeline refuses every TCP
/// request before this runs.
pub fn local_ticket(shared: &Shared, req: Req) -> Answer {
    let ask: LocalTicketRequest = req.json()?;
    let (ticket, url) = local::open_url(shared, ask.page)?;
    Reply::ok(&LocalTicket {
        ticket: ticket.as_str().to_owned(),
        url,
    })
}

/// `GET /local?t=<ticket>`: trades the ticket for a local session (a new
/// cookie value, 303 to the page) or answers the sign-in page, which shows
/// its one line, for every failure alike: a ticket that is wrong, used or
/// old, and a caller that is not local. Neither the ticket nor the reason
/// reaches the log or the answer. `no-store` keeps the answer out of every
/// cache and `no-referrer` keeps the address with the ticket out of the
/// next request.
pub fn local_open(shared: &Shared, req: Req) -> Answer {
    let host = guards::host(&req.headers)?;
    let ticket = req.query.get("t").map(String::as_str).unwrap_or_default();
    let traded = shared.local.trade(
        &shared.ctx,
        ticket,
        req.peer.as_ref(),
        shared.uid,
        &req.headers,
        &host,
    );
    let reply = match traded {
        Ok(session) => {
            let cookie = HeaderValue::from_str(&session.cookie())
                .map_err(|_| Refusal::new(Code::Internal, "the cookie is no header value"))?;
            Reply::bytes(StatusCode::SEE_OTHER, "text/plain", "")
                .header(LOCATION, location(session.page, session.sandbox.as_ref())?)
                .header(SET_COOKIE, cookie)
        }
        Err(refusal) if refusal.code == Code::Internal => return Err(refusal),
        Err(_) => {
            let file = shared
                .files
                .get("login.html")
                .ok_or_else(|| Refusal::new(Code::Internal, "login.html is not built in"))?;
            Reply::bytes(StatusCode::OK, file.content_type, file.bytes)
        }
    };
    Ok(reply
        .header(CACHE_CONTROL, HeaderValue::from_static("no-store"))
        .header(REFERRER_POLICY, HeaderValue::from_static("no-referrer")))
}

/// [`page`], with the sandbox's tab after a colon (`/#session:stream-a`).
fn location(to: Option<WebPage>, sandbox: Option<&Sid>) -> Result<HeaderValue, Refusal> {
    let mut url = page(to).to_owned();
    if let Some(sid) = sandbox {
        url.push(':');
        url.push_str(sid.as_str());
    }
    HeaderValue::from_str(&url)
        .map_err(|_| Refusal::new(Code::Internal, "the page is no header value"))
}

/// Where the browser goes after a trade.
fn page(page: Option<WebPage>) -> &'static str {
    match page {
        None | Some(WebPage::Other(_)) => "/",
        Some(WebPage::Session) => "/#session",
        Some(WebPage::Sandboxes) => "/#sandboxes",
        Some(WebPage::Games) => "/#games",
        Some(WebPage::Setup) => "/#setup",
        Some(WebPage::Logs) => "/#logs",
        Some(WebPage::Devices) => "/#devices",
        Some(WebPage::Quit) => "/#quit",
    }
}
