//! `session.json` in the share dir of a sandbox: what the streamer needs,
//! written once before `podman run` into a share dir emptied first.

use std::ffi::OsStr;
use std::io::{self, Write};

use podstage_proto::host::Mode;
use podstage_proto::session_files::paths::{APP_SHARE, SESSION};
use podstage_proto::session_files::{SessionFile, StreamPorts, limits};
use podstage_proto::{Code, Sid};

use crate::config::{Config, SandboxConfig};
use crate::error::{Error, Result};
use crate::fsx::Folder;
use crate::podman::argv::{MAP_GUEST_ADDR, SHARE_TARGET};
use crate::run::Ctx;
use crate::sandbox::{dimensions, surface_out};

use super::app::{self, App, FALLBACK_MODE};

/// The page origin the browser stream admits: the asset origin of the
/// Android app's WebView (`WebViewAssetLoader`'s default). A page from any
/// other origin is refused.
pub const ANDROID_ORIGIN: &str = "https://appassets.androidplatform.net";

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
    let file = session_file(cfg, sandbox, started, app)?;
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

/// `session.json` of `sandbox`: its settings as the streamer takes them.
/// The disconnect grace is at least one minute; FEC -1 and an empty layout
/// leave the streamer's own default; a variant goes only with its layout;
/// the guide hold is always written, 0 is off. The app runs at the
/// sandbox's resolution ([`FALLBACK_MODE`] while it asks): a launch's
/// `prepare` sends the app at the client's mode in its place, and only
/// that one carries a queued app.
fn session_file(
    cfg: &Config,
    sandbox: &SandboxConfig,
    started: u64,
    app: App,
) -> Result<SessionFile> {
    let layout = sandbox.keyboard_layout.trim();
    let variant = sandbox.keyboard_variant.trim();
    let hdr = cfg.experimental.contains("hdr");
    let mode = dimensions(&sandbox.resolution).map_or(FALLBACK_MODE, |(width, height, fps)| Mode {
        width,
        height,
        fps,
    });
    Ok(SessionFile {
        session: sandbox.name.clone(),
        started,
        address: None,
        ports: stream_ports(sandbox)?,
        stream_timeout_s: Some(u64::from(sandbox.disconnect_grace_min.max(1)) * 60),
        fec_percentage: u8::try_from(sandbox.fec_percent).ok(),
        keyboard_layout: (!layout.is_empty()).then(|| layout.to_owned()),
        keyboard_variant: (!layout.is_empty() && !variant.is_empty()).then(|| variant.to_owned()),
        guide_hold_ms: Some(u64::from(cfg.host.guide_hold_ms)),
        hdr,
        surface: surface_out(sandbox.surface).into(),
        app: app::command(
            app,
            &mode,
            hdr,
            cfg.host.perf_metrics,
            sandbox.preview_interval_s,
            None,
        ),
        share_dir: SHARE_TARGET.to_owned(),
        map_guest_addr: Some(MAP_GUEST_ADDR.into()),
        browser_origins: vec![ANDROID_ORIGIN.to_owned()],
    })
}
