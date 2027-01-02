//! A stand-in for a session's streamer: the streamer's side of the host
//! contract (`contracts/host-v3.json`) on `share/host.sock`, with no stream
//! behind it. The binary `fake-streamer --share DIR --contract N
//! [--die-after S]` runs it in the dev image; a test runs it in its own
//! process ([`serve`]) or on a thread ([`Streamer::start`]).
//!
//! It reads `session.json` in the share dir for its session and RTSP port,
//! binds `host.sock` (mode 0600) and writes `stream.json` (idle). Each
//! connection gets the contract's peer check first. `hello` must come first;
//! one with another contract than `--contract` is answered with
//! `contract_mismatch` and the connection closes. `prepare` answers with
//! the RTSP port of `session.json` and moves the stream to `starting` with
//! the request's device, `cancel` back to `idle` (one naming a device only
//! that device's stream); a `prepare` with a zero mode or channels not 2,
//! 6 or 8 answers `bad_request` before any admission, one from another
//! device while one is `starting` or `streaming` answers `in_use`, one of
//! the holder is a resume. One with `beside` joins the device that plays as
//! if that one agreed. `browser.prepare` admits as `prepare` does and
//! answers a ticket with [`BROWSER_TOKEN`] and [`BROWSER_CERT_HASH`] for
//! the browser port of `session.json` (`bad_request` without one), as a
//! launch unless it was the holder's resume.
//! `status` and `subscribe` answer with the state. `stop` is answered,
//! then the streamer removes its socket and ends.
//! `--die-after S` ends it after S seconds with status 1 and leaves the
//! socket behind, as a crashed streamer does.

mod handle;

use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use podstage_core::sys::{self, ProcRead, Procs, SystemProcs};
use podstage_proto::Sid;
use podstage_proto::host::{
    BrowserAnswer, BrowserPrepareRequest, Capabilities, DoneAnswer, ErrorAnswer, Guest,
    HelloAnswer, HostCode, MAX_LINE_BYTES, PrepareAnswer, PrepareRequest, ProbeProblem, Request,
    SOCKET, Sends, StatusAnswer, StreamPhase, StreamState, decode_request,
};
use podstage_proto::session_files::SessionFile;

use crate::lock;
use crate::net::bind;

pub use handle::Streamer;

/// The token of every browser ticket the stand-in answers: a test finds it
/// where it must not be (a log, an error).
pub const BROWSER_TOKEN: &str = "5ee7c0de5ee7c0de5ee7c0de5ee7c0de5ee7c0de5ee7c0de";
/// The certificate hash of every browser ticket the stand-in answers.
pub const BROWSER_CERT_HASH: &str =
    "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

/// How often the accept loop looks at the stop flag and the deadline.
const POLL: Duration = Duration::from_millis(10);

/// What one run of the stand-in does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// The session's share dir: `session.json` in it, `host.sock` and
    /// `stream.json` made there.
    pub share: PathBuf,
    /// The contract major it speaks.
    pub contract: u32,
    /// Ends the run after this long, socket left behind.
    pub die_after: Option<Duration>,
    /// Reads each request and closes the connection without an answer.
    /// Tests only; no flag sets it.
    pub mute: bool,
    /// The codec mask `hello` names (1, H.264, by default). Tests only.
    pub codecs: u32,
    /// `hello` names HDR. Tests only.
    pub hdr: bool,
    /// `hello` names none of `fps_millihz`, `own_guide` and `sealed`, as a
    /// streamer from before them. Tests only.
    pub older: bool,
    /// The probe's cause `hello` names (none by default). Tests only.
    pub probe: Option<ProbeProblem>,
    /// A `prepare` or `browser.prepare` is answered only once this file
    /// exists. Tests only.
    pub hold_prepare: Option<PathBuf>,
    /// A `hello` is answered only while this file exists. Tests only.
    pub hold_hello: Option<PathBuf>,
    /// Every `prepare` answers `launch_failed`, the stream left as it is.
    /// Tests only.
    pub fail_prepare: bool,
    /// Every `browser.prepare` answers that no page can join the stream.
    /// Tests only.
    pub no_page_join: bool,
    /// Every `prepare` beside the device that plays answers this. Tests only.
    pub refuse_beside: Option<HostCode>,
    /// The session addresses `hello` names (none by default). Tests only.
    pub addresses: Vec<Ipv4Addr>,
}

impl Options {
    pub fn new(share: &Path, contract: u32) -> Options {
        Options {
            share: share.to_path_buf(),
            contract,
            die_after: None,
            mute: false,
            codecs: 1,
            hdr: false,
            older: false,
            probe: None,
            hold_prepare: None,
            hold_hello: None,
            fail_prepare: false,
            no_page_join: false,
            refuse_beside: None,
            addresses: Vec::new(),
        }
    }
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// `stop` was answered, or the caller's stop flag set; socket removed.
    Stopped,
    /// `die_after` passed; socket left behind.
    Died,
}

/// Reads `--share DIR --contract N [--die-after S]`.
pub fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut share = None;
    let mut contract = None;
    let mut die_after = None;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--share" => share = Some(PathBuf::from(value()?)),
            "--contract" => {
                let v = value()?;
                contract = Some(
                    v.parse()
                        .map_err(|_| format!("--contract {v}: no number"))?,
                );
            }
            "--die-after" => {
                let v = value()?;
                let s: u64 = v
                    .parse()
                    .map_err(|_| format!("--die-after {v}: no seconds"))?;
                die_after = Some(Duration::from_secs(s));
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(Options {
        die_after,
        ..Options::new(
            &share.ok_or("--share is missing")?,
            contract.ok_or("--contract is missing")?,
        )
    })
}

/// What every connection shares.
struct Shared {
    opts: Options,
    session: Sid,
    rtsp: u16,
    browser: Option<u16>,
    stream: Mutex<StreamState>,
    log: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    /// The peer pid of each connection, as the kernel names it here.
    peers: Arc<Mutex<Vec<u32>>>,
    /// Every `prepare` as it arrived.
    prepares: Arc<Mutex<Vec<PrepareRequest>>>,
    browsers: Arc<Mutex<Vec<BrowserPrepareRequest>>>,
    cancels: Arc<Mutex<Vec<Option<String>>>>,
}

/// What a run records for its caller.
#[derive(Clone, Default)]
pub struct Records {
    /// Each request's type, in arrival order.
    pub log: Arc<Mutex<Vec<String>>>,
    /// Each connection's peer pid.
    pub peers: Arc<Mutex<Vec<u32>>>,
    /// Each `prepare` request.
    pub prepares: Arc<Mutex<Vec<PrepareRequest>>>,
    /// Each `browser.prepare` request.
    pub browsers: Arc<Mutex<Vec<BrowserPrepareRequest>>>,
    /// The device each `cancel` named.
    pub cancels: Arc<Mutex<Vec<Option<String>>>>,
    /// This run bound `host.sock` and wrote `stream.json`: a connection to
    /// the path reaches it from now on.
    pub bound: Arc<AtomicBool>,
}

/// Runs the stand-in until `stop` is answered, `stop` is set or
/// `die_after` passes, keeping its [`Records`] in `records`. An error for
/// a share dir without a readable `session.json` or a socket that cannot
/// be bound.
pub fn serve(opts: &Options, stop: &Arc<AtomicBool>, records: &Records) -> Result<End, String> {
    let session_path = opts.share.join("session.json");
    let text = fs::read_to_string(&session_path)
        .map_err(|e| format!("cannot read {}: {e}", session_path.display()))?;
    let file: SessionFile = serde_json::from_str(&text)
        .map_err(|e| format!("{} does not read: {e}", session_path.display()))?;
    let path = opts.share.join(SOCKET);
    let listener = bind(&path)?;
    let bound = inode(&path);
    let shared = Arc::new(Shared {
        opts: opts.clone(),
        session: file.session,
        rtsp: file.ports.rtsp,
        browser: file.ports.browser,
        stream: Mutex::new(state(StreamPhase::Idle)),
        log: records.log.clone(),
        stop: stop.clone(),
        peers: records.peers.clone(),
        prepares: records.prepares.clone(),
        browsers: records.browsers.clone(),
        cancels: records.cancels.clone(),
    });
    write_stream(&shared)?;
    records.bound.store(true, Ordering::SeqCst);
    let deadline = opts.die_after.map(|d| Instant::now() + d);
    loop {
        if stop.load(Ordering::SeqCst) {
            // Only its own socket: the next session's streamer may have
            // bound the same path since. Removed, that one would listen
            // on no path and every hello to it would wait in vain.
            if bound.is_some() && inode(&path) == bound {
                let _ = fs::remove_file(&path);
            }
            return Ok(End::Stopped);
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Ok(End::Died);
        }
        match listener.accept() {
            Ok((conn, _)) => {
                let shared = shared.clone();
                thread::spawn(move || connection(conn, &shared));
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(POLL),
            Err(e) => return Err(format!("accept on {}: {e}", path.display())),
        }
    }
}

/// The device and inode of `path` itself, None when it does not stat.
fn inode(path: &Path) -> Option<(u64, u64)> {
    fs::symlink_metadata(path).ok().map(|m| (m.dev(), m.ino()))
}

/// The contract's peer check: pid 0 (a peer outside this pid namespace) or
/// a peer in this pid namespace. Anything else, or a link that cannot be
/// read, is refused.
fn admitted(conn: &UnixStream, shared: &Shared) -> bool {
    let Ok(pid) = sys::peer_pid(conn.as_fd()) else {
        return false;
    };
    lock(&shared.peers).push(pid);
    if pid == 0 {
        return true;
    }
    let procs = SystemProcs::new();
    matches!(
        (procs.pid_ns(pid), procs.pid_ns(std::process::id())),
        (ProcRead::Found(theirs), ProcRead::Found(mine)) if theirs == mine
    )
}

fn connection(conn: UnixStream, shared: &Shared) {
    if !admitted(&conn, shared) || conn.set_nonblocking(false).is_err() {
        return;
    }
    let Ok(read_half) = conn.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(read_half);
    let mut writer = conn;
    let mut greeted = false;
    loop {
        let mut buf = Vec::new();
        let limit = u64::try_from(MAX_LINE_BYTES).unwrap_or(u64::MAX) + 2;
        match (&mut reader).take(limit).read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if buf.last() == Some(&b'\n') {
            buf.pop();
        }
        let line = String::from_utf8_lossy(&buf);
        let request = match decode_request(&line) {
            Ok(r) => r,
            Err(refusal) => {
                let closes = refusal.closes();
                send(&mut writer, serde_json::to_vec(&refusal.into_answer()));
                if closes {
                    return;
                }
                continue;
            }
        };
        lock(&shared.log).push(request.message().as_str().to_owned());
        if shared.opts.mute {
            return;
        }
        let id = request.id();
        if !greeted && !matches!(request, Request::Hello(_)) {
            let text = "hello is the first request on a connection";
            send(
                &mut writer,
                serde_json::to_vec(&ErrorAnswer::new(id, HostCode::BadRequest, text)),
            );
            return;
        }
        match request {
            Request::Hello(hello) => {
                if hello.contract != shared.opts.contract {
                    let mut e = ErrorAnswer::new(
                        id,
                        HostCode::ContractMismatch,
                        format!(
                            "the streamer speaks host contract {}, the caller {}",
                            shared.opts.contract, hello.contract
                        ),
                    );
                    e.contract = Some(shared.opts.contract);
                    send(&mut writer, serde_json::to_vec(&e));
                    return;
                }
                held(shared, shared.opts.hold_hello.as_deref());
                greeted = true;
                let answer = HelloAnswer {
                    id,
                    ok: true,
                    contract: shared.opts.contract,
                    build: "fake-streamer".to_owned(),
                    session: shared.session.clone(),
                    capabilities: Capabilities {
                        codecs: shared.opts.codecs,
                        hdr: shared.opts.hdr,
                        pyrowave: false,
                        fps_millihz: !shared.opts.older,
                        own_guide: !shared.opts.older,
                        sealed: !shared.opts.older,
                        beside: !shared.opts.older,
                    },
                    addresses: shared.opts.addresses.clone(),
                    probe: shared.opts.probe.clone(),
                };
                send(&mut writer, serde_json::to_vec(&answer));
            }
            Request::Prepare(prepare) => {
                lock(&shared.prepares).push(prepare.clone());
                held(shared, shared.opts.hold_prepare.as_deref());
                let (mode, channels) = (&prepare.mode, prepare.audio.channels);
                if mode.width == 0
                    || mode.height == 0
                    || mode.fps == 0
                    || ![2, 6, 8].contains(&channels)
                {
                    let text = "mode or audio.channels out of range";
                    let e = ErrorAnswer::new(id, HostCode::BadRequest, text);
                    send(&mut writer, serde_json::to_vec(&e));
                    continue;
                }
                if shared.opts.fail_prepare {
                    let text = "the launch failed";
                    send(
                        &mut writer,
                        serde_json::to_vec(&ErrorAnswer::new(id, HostCode::LaunchFailed, text)),
                    );
                    continue;
                }
                let admitted = match &prepare.beside {
                    Some(beside) => join(shared, &prepare, beside.sends).map(|()| true),
                    None => launch(shared, &prepare),
                };
                let answer = match admitted {
                    Ok(resumed) => {
                        serde_json::to_vec(&PrepareAnswer::new(id, shared.rtsp, resumed))
                    }
                    Err(code) => {
                        serde_json::to_vec(&ErrorAnswer::new(id, code, "refused by the fake"))
                    }
                };
                send(&mut writer, answer);
            }
            Request::BrowserPrepare(browser) => {
                lock(&shared.browsers).push(browser.clone());
                held(shared, shared.opts.hold_prepare.as_deref());
                send(&mut writer, browser_ticket(shared, &browser));
            }
            Request::Cancel(cancel) => {
                let (holder, beside) = {
                    let now = lock(&shared.stream);
                    (now.device.clone(), now.beside.clone())
                };
                if beside.is_some() && cancel.device == beside.map(|b| b.device) {
                    lock(&shared.stream).beside = None;
                    written(shared);
                } else if cancel.device.is_none() || cancel.device == holder {
                    set_phase(shared, StreamPhase::Idle, None, None);
                }
                lock(&shared.cancels).push(cancel.device);
                send(&mut writer, serde_json::to_vec(&DoneAnswer::new(id)));
            }
            Request::Status(_) | Request::Subscribe(_) => {
                let now = lock(&shared.stream).clone();
                send(&mut writer, serde_json::to_vec(&StatusAnswer::new(id, now)));
            }
            Request::Stop(_) => {
                send(&mut writer, serde_json::to_vec(&DoneAnswer::new(id)));
                shared.stop.store(true, Ordering::SeqCst);
                return;
            }
        }
    }
}

/// Waits until `gate` exists (no gate: no wait) or the run stops.
fn held(shared: &Shared, gate: Option<&Path>) {
    if let Some(gate) = gate {
        while !gate.exists() && !shared.stop.load(Ordering::SeqCst) {
            thread::sleep(POLL);
        }
    }
}

/// [`admit`] for a `prepare`: `other_range` for a stream of the other
/// dynamic range.
fn launch(shared: &Shared, req: &PrepareRequest) -> Result<bool, HostCode> {
    let hdr = {
        let now = lock(&shared.stream);
        (now.state != StreamPhase::Idle).then_some(now.hdr)
    };
    let free = admits(shared, &req.device);
    if free && hdr.is_some_and(|hdr| hdr != req.hdr) {
        return Err(HostCode::OtherRange);
    }
    let resumed = admit(shared, req.app_id, &req.device).ok_or(HostCode::InUse)?;
    {
        let mut now = lock(&shared.stream);
        (now.lets_in, now.hdr) = (req.lets_in, req.hdr);
    }
    written(shared);
    Ok(resumed)
}

/// Whether nobody but `device` holds a stream that starts or runs.
fn admits(shared: &Shared, device: &Option<String>) -> bool {
    let now = lock(&shared.stream);
    let holds = matches!(
        now.state.known(),
        Some(StreamPhase::Starting | StreamPhase::Streaming)
    );
    !holds || now.device == *device
}

/// The admission of a `prepare` or `browser.prepare` of `app_id` from
/// `device`: None while another holder (a device, or a local start
/// without one, as the real streamer judges) holds a stream that starts
/// or runs, else the stream moved to `starting` for `device` and whether
/// that was a resume.
fn admit(shared: &Shared, app_id: i32, device: &Option<String>) -> Option<bool> {
    admits(shared, device)
        .then(|| set_phase(shared, StreamPhase::Starting, Some(app_id), device.clone()))
}

/// The admission of a `prepare` of `device` beside the one that plays, as
/// if that one agreed: `in_use` without one that takes the question, and
/// with a device there already.
fn join(shared: &Shared, req: &PrepareRequest, sends: Sends) -> Result<(), HostCode> {
    if let Some(code) = shared.opts.refuse_beside {
        return Err(code);
    }
    let mut now = lock(&shared.stream);
    let device = req.device.clone().ok_or(HostCode::BadRequest)?;
    if !now.lets_in || now.beside.is_some() || now.device.as_deref() == Some(device.as_str()) {
        return Err(HostCode::InUse);
    }
    if now.hdr != req.hdr {
        return Err(HostCode::OtherRange);
    }
    now.beside = Some(Guest {
        device,
        sends: sends.into(),
    });
    drop(now);
    written(shared);
    Ok(())
}

/// The answer to `browser.prepare`: `bad_request` without a browser port,
/// `in_use` as [`launch`] judges, else the fixed ticket.
fn browser_ticket(shared: &Shared, req: &BrowserPrepareRequest) -> serde_json::Result<Vec<u8>> {
    let Some(port) = shared.browser else {
        let text = "this session has no browser stream";
        return serde_json::to_vec(&ErrorAnswer::new(req.id, HostCode::BadRequest, text));
    };
    if shared.opts.no_page_join {
        let text = podstage_proto::host::PAGE_JOIN_REFUSED;
        return serde_json::to_vec(&ErrorAnswer::new(req.id, HostCode::InUse, text));
    }
    let Some(resumed) = admit(shared, req.app_id, &req.device) else {
        let text = "another device streams this session";
        return serde_json::to_vec(&ErrorAnswer::new(req.id, HostCode::InUse, text));
    };
    let at = SocketAddr::new(req.host.to_canonical(), port);
    serde_json::to_vec(&BrowserAnswer::new(
        req.id,
        format!("https://{at}/stream?token={BROWSER_TOKEN}"),
        BROWSER_CERT_HASH.to_owned(),
        BROWSER_TOKEN.to_owned(),
        !resumed,
    ))
}

/// Moves the stream to `phase` for `device`; true when it was `starting`
/// already (a resume). `stream.json` follows.
fn set_phase(
    shared: &Shared,
    phase: StreamPhase,
    app_id: Option<i32>,
    device: Option<String>,
) -> bool {
    let resumed = {
        let mut now = lock(&shared.stream);
        let was = now.state == StreamPhase::Starting;
        *now = state(phase);
        now.app_id = app_id;
        now.device = device;
        was && phase == StreamPhase::Starting
    };
    written(shared);
    resumed
}

/// [`write_stream`], a failure told.
fn written(shared: &Shared) {
    if let Err(e) = write_stream(shared) {
        eprintln!("fake-streamer: {e}");
    }
}

fn state(phase: StreamPhase) -> StreamState {
    StreamState {
        state: phase.into(),
        device: None,
        app_id: None,
        since: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        mode: None,
        codec: None,
        lets_in: false,
        hdr: false,
        beside: None,
    }
}

/// `stream.json`, written whole through a temporary file.
fn write_stream(shared: &Shared) -> Result<(), String> {
    let now = lock(&shared.stream).clone();
    let path = shared.opts.share.join("stream.json");
    let tmp = shared.opts.share.join(".stream.json.tmp");
    let text = serde_json::to_vec(&now).map_err(|e| format!("encode stream.json: {e}"))?;
    fs::write(&tmp, text)
        .and_then(|()| fs::rename(&tmp, &path))
        .map_err(|e| format!("write {}: {e}", path.display()))
}

/// Sends one encoded answer as a line; a failed write ends nothing here,
/// the next read sees the closed connection.
fn send(writer: &mut UnixStream, encoded: serde_json::Result<Vec<u8>>) {
    if let Ok(mut line) = encoded {
        line.push(b'\n');
        let _ = writer.write_all(&line);
    }
}
