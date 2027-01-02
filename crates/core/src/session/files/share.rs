//! `session.json` in the share dir of a sandbox: what the streamer needs,
//! written once before `podman run` into a share dir emptied first.

use std::ffi::OsStr;
use std::io::{self, Write};
use std::net::Ipv4Addr;
use std::time::Duration;

use podstage_proto::session_files::paths::{APP_SHARE, SESSION};
use podstage_proto::session_files::{SessionFile, StreamPorts, limits};
use podstage_proto::{Code, Sid};

use crate::config::{Config, SandboxConfig};
use crate::error::{Error, Result};
use crate::fsx::Folder;
use crate::podman::argv::{MAP_GUEST_ADDR, SHARE_TARGET};
use crate::run::{Cmd, Ctx, Outcome};
use crate::sandbox::{surface_out, xkb_name};
use crate::sys;

use super::app::{self, App};

/// The longest a start waits for the host's keyboard layout.
const KEYBOARD_ASK: Duration = Duration::from_secs(3);

/// The page origin of the Android app: the asset origin of its WebView
/// (`WebViewAssetLoader`'s default). The browser stream admits it and
/// [`page_origins`], and refuses a page from any other origin.
pub const ANDROID_ORIGIN: &str = "https://appassets.androidplatform.net";

/// The names a browser on this host uses for it: a session admits the
/// stream page by them always, by the host's other names only while `web.lan`
/// is on.
pub const LOCAL_NAMES: [&str; 2] = ["localhost", "127.0.0.1"];

/// The origins of the stream page this host serves on `port`: https by
/// [`LOCAL_NAMES`], the machine's name (the names of the service's Host
/// guard) and its IPv4 addresses `addresses`.
pub fn page_origins(hostname: &str, addresses: &[Ipv4Addr], port: u16) -> Vec<String> {
    let name = hostname.trim().to_ascii_lowercase();
    let mut names = LOCAL_NAMES.map(str::to_owned).to_vec();
    if !name.is_empty() {
        names.push(format!("{name}.local"));
        names.push(name);
    }
    names.extend(addresses.iter().map(Ipv4Addr::to_string));
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let origin = format!("https://{name}:{port}");
        if !out.contains(&origin) {
            out.push(origin);
        }
    }
    out
}

/// [`ANDROID_ORIGIN`] and the [`page_origins`] of this host now; a change
/// of its addresses, of `web.port` or of `web.lan` counts from the next
/// session start on. The session's programs read them: the host's name and
/// networks are among them only while the page is served there.
fn browser_origins(ctx: &Ctx, cfg: &Config) -> Vec<String> {
    let mut out = vec![ANDROID_ORIGIN.to_owned()];
    if cfg.web.lan != Some(true) {
        out.extend(page_origins("", &[], cfg.web.port));
        return out;
    }
    let addresses: Vec<Ipv4Addr> = sys::interface_ipv4()
        .unwrap_or_else(|e| {
            log::warn!("the host's interface addresses do not read: {e}");
            Vec::new()
        })
        .into_iter()
        .map(|(_, address)| address)
        .collect();
    out.extend(page_origins(
        &ctx.procs.hostname(),
        &addresses,
        cfg.web.port,
    ));
    out
}

/// The stream ports of `sandbox`, Moonlight's offsets from its `port_base`:
/// RTSP +21 (TCP), video +9, control +10, audio +11 (UDP); the browser
/// stream +111 (UDP).
pub fn stream_ports(sandbox: &SandboxConfig) -> Result<StreamPorts> {
    let at = |offset: u16| {
        sandbox.port_base.checked_add(offset).ok_or_else(|| {
            Error::new(
                Code::Invalid,
                format!(
                    "port_base {} of sandbox {} leaves no room for its stream ports",
                    sandbox.port_base, sandbox.name
                ),
            )
        })
    };
    Ok(StreamPorts {
        rtsp: at(21)?,
        video: at(9)?,
        control: at(10)?,
        audio: at(11)?,
        browser: Some(at(111)?),
    })
}

/// Makes the share dir of the sandbox (mode 0700), empties it (every entry,
/// a link as a link) and writes `session.json` with `app` as its app: no
/// file of an earlier run is read as this run's.
pub(super) fn write(
    ctx: &Ctx,
    cfg: &Config,
    sandbox: &SandboxConfig,
    started: u64,
    app: App,
) -> Result<()> {
    let keyboard = keyboard(ctx, sandbox);
    let file = session_file(
        cfg,
        sandbox,
        started,
        app,
        keyboard,
        browser_origins(ctx, cfg),
    )?;
    let mut bytes = serde_json::to_vec_pretty(&file)
        .map_err(|e| Error::new(Code::Internal, format!("cannot encode {SESSION}: {e}")))?;
    bytes.push(b'\n');
    if bytes.len() as u64 > limits::SESSION_FILE_BYTES {
        return Err(Error::new(
            Code::Invalid,
            format!(
                "{SESSION} would hold {} bytes, more than {}",
                bytes.len(),
                limits::SESSION_FILE_BYTES
            ),
        ));
    }
    let share = empty(ctx, &sandbox.name)?;
    share
        .write_atomic(OsStr::new(SESSION), 0o644, |f| f.write_all(&bytes))
        .map_err(|e| {
            Error::io(
                "write",
                &ctx.paths.share_dir(&sandbox.name).join(SESSION),
                &e,
            )
        })
}

/// Makes the share dir of `sid` (mode 0700) and empties it, every entry
/// and a link as a link: no file of an earlier run is read as this run's,
/// and no socket of an earlier streamer answers for this one. Then makes
/// its app folder ([`APP_SHARE`], mode 0700), the one the app sandbox may
/// write: the sandbox binds it, and an app started without it fails.
pub(super) fn empty(ctx: &Ctx, sid: &Sid) -> Result<Folder> {
    let path = ctx.paths.share_dir(sid);
    let failed = |what: &'static str| {
        let path = path.clone();
        move |e: io::Error| Error::io(what, &path, &e)
    };
    let share = Folder::own(&ctx.paths.shares_dir())
        .and_then(|f| f.open_below(&[OsStr::new(sid.as_str())], true))
        .map_err(failed("create"))?;
    share.set_mode(0o700).map_err(failed("protect"))?;
    for name in share.names().map_err(failed("list"))? {
        share.remove_all(&name).map_err(failed("empty"))?;
    }
    share
        .mkdir(OsStr::new(APP_SHARE), 0o700)
        .map_err(failed("create"))?;
    Ok(share)
}

/// The XKB layout and variant of the session: the sandbox's own, else those
/// of this host as `localectl` tells them (the streamer cannot ask: the
/// container has no system bus). Empty where neither names one.
fn keyboard(ctx: &Ctx, sandbox: &SandboxConfig) -> (String, String) {
    let own = sandbox.keyboard_layout.trim();
    if !own.is_empty() {
        return (own.to_owned(), sandbox.keyboard_variant.trim().to_owned());
    }
    let cmd = Cmd::new("localectl").arg("status").timeout(KEYBOARD_ASK);
    let Outcome::Ran { status: 0, out, .. } = ctx.run.run(&cmd) else {
        return Default::default();
    };
    // `(unset)` and `n/a` are no names.
    let value = |key: &str| {
        out.lines()
            .filter_map(|l| l.trim().strip_prefix(key))
            .map(str::trim)
            .find(|v| !v.starts_with('(') && xkb_name(v))
            .unwrap_or_default()
            .to_owned()
    };
    (value("X11 Layout:"), value("X11 Variant:"))
}

/// `session.json` of `sandbox`: its settings as the streamer takes them.
/// The disconnect grace is at least one minute; FEC -1 and no layout leave
/// the streamer's own default; a variant goes only with its layout; the guide
/// hold is always written, 0 is off. A launch's `prepare` sends
/// its app in this one's place, and only that one carries a queued app.
fn session_file(
    cfg: &Config,
    sandbox: &SandboxConfig,
    started: u64,
    app: App,
    (layout, variant): (String, String),
    browser_origins: Vec<String>,
) -> Result<SessionFile> {
    Ok(SessionFile {
        session: sandbox.name.clone(),
        started,
        address: None,
        ports: stream_ports(sandbox)?,
        stream_timeout_s: Some(u64::from(sandbox.disconnect_grace_min.max(1)) * 60),
        fec_percentage: u8::try_from(sandbox.fec_percent).ok(),
        keyboard_variant: Some(variant).filter(|v| !layout.is_empty() && !v.is_empty()),
        keyboard_layout: Some(layout).filter(|l| !l.is_empty()),
        guide_hold_ms: Some(u64::from(cfg.host.guide_hold_ms)),
        hdr: cfg.experimental.contains("hdr"),
        surface: surface_out(sandbox.surface).into(),
        app: app::command(app, None),
        share_dir: SHARE_TARGET.to_owned(),
        map_guest_addr: Some(MAP_GUEST_ADDR.into()),
        browser_origins,
        preview_interval_s: Some(u64::from(sandbox.preview_interval_s)).filter(|s| *s > 0),
    })
}
