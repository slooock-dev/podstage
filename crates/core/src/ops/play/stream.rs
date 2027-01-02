//! A podstage client's way into a running session (0.11 design 6.14,
//! 6.16): the single-use stream ticket, native or for the stream page, and
//! the facts Moonlight needs to add the host and open a sandbox.
//!
//! A native ticket carries fresh session keys, a browser ticket the
//! streamer's token. They go to or come from the proven streamer and into
//! the answer, nowhere else: nothing here logs them, puts them in an error
//! or stores them; the streamer consumes the prepared launch at the
//! client's RTSP SETUP, the token at the page's connection. The route
//! answers the ticket itself, never through a job: a job's result is
//! readable by every caller of `jobs.get`.

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use podstage_proto::api::{
    BrowserTicket, ConnectInfo, ConnectRequest, NativeTicket, StreamAudio, StreamKind, StreamMode,
    StreamRequest, StreamTicket,
};
use podstage_proto::host::beside::ASK_S;
use podstage_proto::host::{
    AppCommand, Audio, BROWSER_FPS, BROWSER_HEIGHT, BROWSER_WIDTH, Beside, BrowserPrepareRequest,
    Mode, Peer, PrepareRequest, Sends, browser_mode_fits,
};
use podstage_proto::stream::{PlayCodec, exact_fps};
use podstage_proto::{Code, Sid};

use crate::auth::{devices, rights};
use crate::config::{self, Config};
use crate::error::{Error, Result};
use crate::ops::host;
use crate::run::{Caller, Cmd, Ctx, Outcome};
use crate::sandbox;
use crate::session::files::{self, App, Queued};
use crate::session::hostlink::{self, Hello, Link};
use crate::session::keys::Keys;
use crate::session::state::{self, Record};
use crate::session::{Kind, apps};
use crate::sys;

use super::device::{self, SANDBOX};
use super::{into, queued, refusal};

/// What a ticket waits for each answer of the streamer.
pub const TICKET_WAIT: Duration = Duration::from_secs(20);
/// The same for a ticket beside the device that plays: the streamer answers
/// once its player did.
pub const ASK_WAIT: Duration = Duration::from_secs(ASK_S + 15);
/// What `ip` may take to list the host's addresses.
const IP_TIMEOUT: Duration = Duration::from_secs(5);
/// The arguments of `ip` that list the host's global IPv4 addresses.
const IP_ARGS: [&str; 6] = ["-4", "-o", "addr", "show", "scope", "global"];
/// The largest width and height a ticket names (`podstage-play`'s bound).
const SIZE_MAX: u32 = 8192;
/// The highest frame rate a ticket names (`podstage-play`'s bound).
const FPS_MAX: u32 = 1000;
/// Stereo: two channels, front left and front right.
const STEREO: Audio = Audio {
    channels: 2,
    mask: 3,
};

/// A single-use ticket of `req.kind` for `caller` into the running
/// session of `req.sandbox` at `req.mode`, `address` the host's address
/// the request arrived on, `client` the address it came from: the streamer
/// takes the ticket's RTSP handshake or page connection from `client`
/// alone ([`peer_of`]; for a client on the host from the address pasta
/// hands its connection in from), so a LAN host that races the client
/// gets nothing. A native ticket for a client on loopback names the
/// session's own address instead ([`session_address`]) while the host
/// still holds it; a browser ticket keeps the address and class the page's
/// request came by. In order: `Code::Forbidden` for a sandbox the caller may
/// not open (before anything else is read); `Code::Invalid` for a mode out
/// of range (field `mode`; a browser ticket within the stream library's
/// page bounds, [`browser_mode_fits`]); `Code::NotFound` for an unknown
/// sandbox; `Code::NotRunning` while its session does not run (the client
/// starts it first); the streamer's link refusals (a listener not proven
/// to be the session's streamer gets `hello` only, `Code::Forbidden`);
/// `Code::GpuUnknown` naming the probe's cause for a streamer that
/// encodes no codec ([`hostlink::no_codec::refusal`]); `Code::Busy`
/// naming the holder while another device streams the session;
/// `Code::Forbidden` again when the caller's rights narrowed while the
/// launch was prepared (the launch is cancelled). A resume of the
/// caller's own stream answers that stream's mode.
///
/// The ticket is HDR where the client names a codec it shows in HDR that the
/// session encodes at 10 bit, and the session started with
/// `experimental.hdr`, which is still on. A running session keeps its
/// dynamic range: the ticket of an SDR one is SDR whatever was asked, and a
/// client that names no codec gets `Code::Invalid` with the field `hdr` for
/// an HDR one, the session left as it is.
///
/// With `req.beside` the ticket is one beside the device that plays
/// ([`beside`]): it starts nothing, answers the running stream's mode, and
/// its client sends neither mouse nor keyboard.
///
/// `req.game` is the game the session goes into ([`into`]), started only
/// once the ticket stands.
pub fn stream_ticket(
    ctx: &Ctx,
    caller: Caller,
    req: StreamRequest,
    address: IpAddr,
    client: IpAddr,
) -> Result<StreamTicket> {
    let sid = &req.sandbox;
    rights::require(ctx, &caller, sid)?;
    let mode = checked(
        req.mode.width,
        req.mode.height,
        req.mode.fps,
        req.fps_millihz,
    )?;
    if req.kind == StreamKind::Browser {
        page_mode(&mode)?;
        if req.beside.is_some() {
            return Err(config::field("beside", "a browser streams beside nobody"));
        }
    }
    if req.beside.is_some() && req.game.is_some() {
        return Err(config::field("game", "a stream beside starts no game"));
    }
    let cfg = config::load(ctx)?;
    sandbox::find(&cfg, sid)?;
    let record = match state::load_session(ctx, sid)? {
        Some(record) if record.container.is_some() => record,
        _ => {
            return Err(Error::new(
                Code::NotRunning,
                format!("{sid} does not run; start it first"),
            )
            .with(SANDBOX, sid.as_str()));
        }
    };
    let asked = into::asked(ctx, &cfg, sid, &record, req.game.as_deref())?;
    let container = record.container.as_deref().unwrap_or_default();
    let (mut link, hello) = device::proven(ctx, sid, container, TICKET_WAIT)?;
    let codecs = hello.capabilities.codecs;
    if codecs == 0 {
        return Err(hostlink::no_codec::refusal(sid, hello.probe.as_ref()));
    }
    let queued = into::carried(asked, queued::pending(ctx, sid, &record));
    let app = files::app_command(App::of(record.kind, record.surface), queued);
    let device = match &caller {
        Caller::Device(id) => Some(id.as_str().to_owned()),
        Caller::Local => None,
    };
    if req.kind == StreamKind::Browser {
        let page = Page {
            cfg: &cfg,
            sid,
            record: &record,
            container,
            device,
            // The stream page starts at whole rates.
            mode: Mode {
                fps_millihz: None,
                ..mode
            },
            app,
            carried: queued,
            asked,
        };
        return browser_ticket(ctx, &mut link, &caller, page, address, client)
            .map(StreamTicket::Browser);
    }
    let (address, peer) = match peer_of(client) {
        Peer::Loopback => session_address(ctx, sid, &hello.addresses)
            .map_or((address, Peer::Loopback), |a| (IpAddr::V4(a), Peer::Host)),
        peer => (address, peer),
    };
    let mode = device::taken(mode, &hello);
    let beside = match req.beside {
        Some(sends) => Some(beside(ctx, &caller, sends, req.sealed, &hello)?),
        None => None,
    };
    let joins = beside.is_some();
    if joins {
        link.set_timeout(ASK_WAIT);
    }
    let ten_bit = |c: &PlayCodec| c.hdr_bit().is_some_and(|bit| codecs & bit != 0);
    let hdr = cfg.experimental.contains("hdr")
        && device::keeps_range(&hello)
        && req.hdr.iter().any(ten_bit);
    let keys = Keys::new()?;
    let mut prepare = PrepareRequest {
        id: 0,
        device,
        app_id: apps::app_id(sid),
        mode: mode.clone(),
        keys: keys.wire(),
        audio: STEREO,
        hdr,
        bitrate_kbps: None,
        app: (!joins).then_some(app),
        own_guide: req.own_guide && hello.capabilities.own_guide,
        sealed: req.sealed && hello.capabilities.sealed,
        // Nobody watches somebody sign in to Steam.
        lets_in: req.lets_in && hello.capabilities.beside && record.kind != Kind::Login,
        beside,
        peer,
    };
    let first = device::prepare_on(ctx, sid, container, &mut link, &caller, prepare.clone());
    let answer = match first {
        // The running session is SDR, which this device shows too. The
        // streamer judges again: the range it takes is the session's, and
        // the ticket's.
        Err(e) if hdr && refusal::other_range(&e) => {
            prepare.hdr = false;
            device::prepare_on(ctx, sid, container, &mut link, &caller, prepare.clone())?
        }
        answer => answer?,
    };
    queued::sent(ctx, sid, &record, queued, !answer.resumed);
    if let Some(app) = asked.filter(|_| answer.resumed) {
        into::running(ctx, &cfg, sid, &record, app);
    }
    // A resume keeps the running stream's mode; the client draws that one.
    let shown = answer
        .resumed
        .then(|| host::stream(ctx, sid).and_then(|s| s.mode))
        .flatten()
        .unwrap_or(mode);
    Ok(StreamTicket::Native(NativeTicket {
        sandbox: sid.clone(),
        address,
        rtsp_port: answer.rtsp_port,
        app_id: app_id_of(sid),
        keys: keys.ticket(),
        mode: StreamMode {
            width: shown.width,
            height: shown.height,
            fps: shown.fps,
        },
        // `stream.json` of a resume is a file a game can write.
        fps_millihz: shown
            .fps_millihz
            .filter(|&m| exact_fps(shown.fps, m, FPS_MAX)),
        audio: StreamAudio {
            channels: STEREO.channels,
            mask: STEREO.mask,
        },
        codecs,
        hdr: prepare.hdr,
        mouse_keyboard: record.mouse_keyboard && !joins,
        sealed: hello.capabilities.sealed,
    }))
}

/// What the streamer is told of `caller`, which wants to stream beside the
/// device that plays: its name from the register, never one it sends.
/// `Code::Invalid` with the field `beside` for a caller without one, for one
/// that does not take the stream encrypted alone (`sealed`), and for a
/// streamer of an older build, which would take the request for a launch.
fn beside(ctx: &Ctx, caller: &Caller, sends: Sends, sealed: bool, hello: &Hello) -> Result<Beside> {
    let device = match caller {
        Caller::Device(id) if hello.capabilities.beside && sealed => devices::find(ctx, id)?,
        _ => None,
    };
    let none = || config::field("beside", "this session takes no device beside its player");
    let name = device.ok_or_else(none)?.name;
    Ok(Beside { name, sends })
}

/// What a browser ticket launches: `device`'s stream of `sid` (session
/// `record`, container `container`) with `app` at `mode`, `app` carrying
/// the queued app `carried`, which is the game `asked` for if there is one.
struct Page<'a> {
    cfg: &'a Config,
    sid: &'a Sid,
    record: &'a Record,
    container: &'a str,
    device: Option<String>,
    mode: Mode,
    app: AppCommand,
    carried: Option<Queued>,
    asked: Option<u64>,
}

/// The streamer's ticket for the stream page of `page`, on the proven
/// `link`, with the refusals of a native ticket's prepare. A ticket the
/// streamer answers as launching is booked as a native launch is
/// ([`queued::sent`]): the queued app counts as gone out and the last
/// run's launch hold goes, although the launch waits for the page.
fn browser_ticket(
    ctx: &Ctx,
    link: &mut Link,
    caller: &Caller,
    page: Page<'_>,
    address: IpAddr,
    client: IpAddr,
) -> Result<BrowserTicket> {
    let sid = page.sid;
    let prepare = BrowserPrepareRequest {
        id: 0,
        device: page.device.clone(),
        app_id: apps::app_id(sid),
        mode: page.mode,
        host: address.to_canonical(),
        app: Some(page.app),
        peer: peer_of(client),
    };
    let answer = device::prepare_with(ctx, sid, page.container, link, caller, page.device, |l| {
        l.browser_prepare(prepare)
    })?;
    queued::sent(ctx, sid, page.record, page.carried, answer.launches);
    if let Some(app) = page.asked.filter(|_| !answer.launches) {
        into::running(ctx, page.cfg, sid, page.record, app);
    }
    Ok(BrowserTicket {
        sandbox: sid.clone(),
        url: answer.url,
        cert_hash: answer.cert_hash,
        token: answer.token,
    })
}

/// The client of a ticket whose request came from `client`, judged
/// against the host's interface addresses read now: loopback (the unix
/// socket too) is [`Peer::Loopback`], a host address [`Peer::Host`]. The
/// ticket names the address the request arrived on, so a client on the
/// host reaches RTSP the way its request came. Only the socket's peer
/// reaches here, never a value the client sends. A list that cannot be
/// read leaves loopback as the only local address, with a log line.
fn peer_of(client: IpAddr) -> Peer {
    let host = sys::interface_addresses().unwrap_or_else(|e| {
        log::warn!("the host's interface addresses do not read: {e}");
        Vec::new()
    });
    Peer::of(client, &host)
}

/// The address a ticket for a client on the host names: the first of the
/// session's own IPv4 addresses (`HelloAnswer.addresses`, what pasta
/// copied into the session at its start) that a host interface still
/// holds (`ip -4 -o addr show scope global`, read now). A client that
/// connects to it sends from it, pasta shows that source as the map-guest
/// address, and the stream takes pasta's tap path ([`Peer::Host`]).
/// Through loopback it would pass pasta's splice socket, whose receive
/// buffer is the host's `rmem_default` (not settable inside the
/// namespace) and drops a sixth of a 125 Mbit/s stream, silently. Never a
/// host address of the host's own choosing: one pasta did not copy keeps
/// its source, and the streamer refuses that handshake. None, with a log
/// line, when the session names no address or the host holds none of
/// them any more (a network change, a new DHCP lease): loopback then,
/// lossy at a high bitrate but working.
fn session_address(ctx: &Ctx, sid: &Sid, session: &[Ipv4Addr]) -> Option<Ipv4Addr> {
    if session.is_empty() {
        log::info!(
            "{sid} names no address of its own: a ticket on the host streams through loopback"
        );
        return None;
    }
    let host = match global_ipv4(ctx) {
        Ok(host) => host,
        Err(why) => {
            log::info!("{why}: a ticket on the host streams through loopback");
            return None;
        }
    };
    let found = session.iter().copied().find(|a| host.contains(a));
    if found.is_none() {
        log::info!(
            "the host holds none of the addresses of {sid} ({}): a ticket on the host streams \
             through loopback",
            session
                .iter()
                .map(Ipv4Addr::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    found
}

/// The host's global IPv4 addresses, read now (`ip -4 -o addr show scope
/// global`): the session address of a ticket and the LAN names the
/// service's Host guard allows. Why they are unknown when `ip` is
/// missing, gives no answer or exits with an error; each caller logs it.
pub fn global_ipv4(ctx: &Ctx) -> std::result::Result<Vec<Ipv4Addr>, String> {
    let shown = IP_ARGS.join(" ");
    let cmd = Cmd::new("ip").args(IP_ARGS).timeout(IP_TIMEOUT);
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, out, .. } => Ok(inet_addresses(&out)),
        Outcome::Ran { status, err, .. } => {
            Err(format!("ip {shown} exited with {status}: {}", err.trim()))
        }
        Outcome::NoAnswer => Err(format!("ip {shown} did not answer")),
        Outcome::NotFound => Err("ip is not installed".to_owned()),
    }
}

/// The address after each `inet` word of `ip -o` output.
fn inet_addresses(out: &str) -> Vec<Ipv4Addr> {
    out.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            words.find(|w| *w == "inet")?;
            words.next()?.split('/').next()?.parse().ok()
        })
        .collect()
}

/// The mode of a ticket or a Moonlight launch, or `Code::Invalid` with the
/// field `mode` for a size or rate of 0 or past `podstage-play`'s bounds, or
/// an exact rate that does not round to `fps`. A whole exact rate is dropped:
/// `fps` says it.
pub(super) fn checked(width: u32, height: u32, fps: u32, millihz: Option<u32>) -> Result<Mode> {
    let size = 1..=SIZE_MAX;
    if !size.contains(&width) || !size.contains(&height) || !(1..=FPS_MAX).contains(&fps) {
        return Err(config::field(
            "mode",
            format!(
                "width and height run from 1 to {SIZE_MAX}, fps from 1 to {FPS_MAX}; got {width}x{height}@{fps}"
            ),
        ));
    }
    if let Some(m) = millihz.filter(|&m| !exact_fps(fps, m, FPS_MAX)) {
        return Err(config::field(
            "mode",
            format!("the exact rate {m} mHz is no form of {fps} fps within 1 to {FPS_MAX}"),
        ));
    }
    Ok(Mode {
        width,
        height,
        fps,
        fps_millihz: millihz.filter(|&m| m != fps * 1000),
    })
}

/// `mode` as a browser ticket names it, or `Code::Invalid` with the field
/// `mode` outside the stream library's page bounds: the streamer would
/// refuse the page's start after the ticket held the session.
fn page_mode(mode: &Mode) -> Result<()> {
    if browser_mode_fits(mode) {
        return Ok(());
    }
    let (w, h, f) = (BROWSER_WIDTH, BROWSER_HEIGHT, BROWSER_FPS);
    Err(config::field(
        "mode",
        format!(
            "the stream page takes widths from {} to {}, heights from {} to {}, fps from {} to {}; got {}x{}@{}",
            w.start(),
            w.end(),
            h.start(),
            h.end(),
            f.start(),
            f.end(),
            mode.width,
            mode.height,
            mode.fps
        ),
    ))
}

/// The app id of `sid` as the ticket carries it: 1 to 2^31-1
/// (`apps::app_id` keeps the low 31 bits).
fn app_id_of(sid: &Sid) -> u32 {
    u32::try_from(apps::app_id(sid)).unwrap_or_default()
}

/// What a Moonlight client adds and opens for `req.sandbox`: the host's
/// name as its mDNS record carries it, the host's addresses (`addresses`
/// gives them, read only for a request that passed: the surface's, the one
/// the request arrived on first, then the LAN's; repeats dropped), the
/// head's port and the sandbox's app title. The session need not run: a
/// launch starts it. `Code::Forbidden` for a sandbox the caller may not
/// open, first; `Code::NotFound` for an unknown one.
pub fn connect(
    ctx: &Ctx,
    caller: Caller,
    req: ConnectRequest,
    addresses: impl FnOnce() -> Vec<IpAddr>,
) -> Result<ConnectInfo> {
    rights::require(ctx, &caller, &req.sandbox)?;
    let cfg = config::load(ctx)?;
    sandbox::find(&cfg, &req.sandbox)?;
    let mut listed: Vec<String> = Vec::new();
    for address in addresses() {
        let text = address.to_canonical().to_string();
        if !listed.contains(&text) {
            listed.push(text);
        }
    }
    Ok(ConnectInfo {
        name: apps::safe_name(&cfg.host.name_in_use(ctx)),
        addresses: listed,
        port: cfg.host.port_base,
        app: req.sandbox.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ip_output_parse() {
        let out = "2: eth0    inet 192.168.1.50/24 brd 192.168.1.255 scope global eth0\n\
                   3: wlan0    inet 10.0.0.7/8 scope global wlan0\n";
        assert_eq!(
            inet_addresses(out),
            [Ipv4Addr::new(192, 168, 1, 50), Ipv4Addr::new(10, 0, 0, 7)]
        );
    }
}
