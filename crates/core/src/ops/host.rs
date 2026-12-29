//! The host's own side of Moonlight (0.11 design 6.2): the identity made
//! once, what the GPU encodes probed per image, the head container
//! started and stopped, and the device and app lists the head serves.
//! The service's companion runs these; no surface waits on them.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use podstage_proto::host::{Capabilities, HeadApp, HeadDevice, PermittedApps, StreamPhase};
use podstage_proto::session_files::{StreamFile, limits, paths as share};
use podstage_proto::{Code, Sid};

use crate::auth::{self, devices, rights::Sandboxes};
use crate::config::{self, Language};
use crate::error::{Error, Result};
use crate::fsx::{self, beneath};
use crate::podman::calls::{self, HeadRow, Stopped};
use crate::podman::{argv, cgroup, image};
use crate::run::{Cmd, Ctx, Outcome};
use crate::session::{apps, state};

/// The certificate of the identity, as the head names it
/// (`podstage-host identity`): its presence is the identity's.
const CERT_FILE: &str = "cert.pem";
/// Beside the caps file: the id of the image whose probe wrote it.
const CAPS_IMAGE_FILE: &str = "caps.image";
/// What `identity new` may take.
const IDENTITY_WAIT: Duration = Duration::from_secs(60);
/// What the GPU probe may take: it opens the GPU and every encoder.
const CAPS_WAIT: Duration = Duration::from_secs(120);
/// What `podman run -d` of the head may take.
const RUN_WAIT: Duration = Duration::from_secs(120);
/// What `podman stop` gives the head before it kills it: short enough
/// that the stop ends within the service's stop grace (5 s), or the head
/// outlives the service until its next start.
pub const HEAD_STOP_S: u32 = 3;

/// Makes the host identity once: `identity new` in a container while
/// `identity_dir/cert.pem` is missing. An identity is never replaced, its
/// certificate is what every paired device trusts. A folder that holds
/// files but no certificate is `Code::StoreInvalid` with the fix: only
/// a person may decide to drop it, every device then pairs again.
pub fn ensure_identity(ctx: &Ctx) -> Result<()> {
    let dir = ctx.paths.identity_dir();
    let cert = dir.join(CERT_FILE);
    match fs::symlink_metadata(&cert) {
        Ok(m) if m.is_file() => return Ok(()),
        Ok(_) => return Err(broken_identity(&dir)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::io("look at", &cert, &e)),
    }
    match fs::read_dir(&dir) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(broken_identity(&dir));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::io("list", &dir, &e)),
    }
    let cmd = Cmd::new("podman")
        .args(argv::identity_new(ctx)?)
        .timeout(IDENTITY_WAIT);
    ran(ctx, &cmd)?;
    if !cert.is_file() {
        return Err(Error::new(
            Code::Internal,
            format!("{} made no {}", cmd.display(), cert.display()),
        ));
    }
    Ok(())
}

fn broken_identity(dir: &Path) -> Error {
    Error::new(
        Code::StoreInvalid,
        format!(
            "the host identity {} holds no {CERT_FILE}; remove the folder to make a new one, \
             after which every Moonlight device pairs again",
            dir.display()
        ),
    )
    .with("path", dir.to_string_lossy().into_owned())
}

/// What the GPU encodes: the caps file, probed anew (`podstage-host caps`
/// in a container) when it is missing, another image wrote it, or its
/// probe found no codec. The head offers exactly these codecs; a codec a
/// session cannot encode gives Moonlight a black stream without an error,
/// so a new image probes again. A probe without a codec is kept for the
/// doctor but never reused: another program may have held the GPU's
/// memory, and a reused one would offer Moonlight no codec until the
/// image is rebuilt, silently. `Code::ImageMissing` without the session
/// image.
pub fn ensure_caps(ctx: &Ctx) -> Result<Capabilities> {
    let id = image::id(ctx, &ctx.paths.session_image())?;
    caps_of(ctx, id)
}

/// [`ensure_caps`] for the session image of id `id` (None: not built).
fn caps_of(ctx: &Ctx, id: Option<String>) -> Result<Capabilities> {
    let Some(id) = id else {
        let image = ctx.paths.session_image();
        return Err(Error::new(
            Code::ImageMissing,
            format!("the session image {image} is not built"),
        ));
    };
    let caps_file = ctx.paths.caps_file();
    let stamp = ctx.paths.host_dir().join(CAPS_IMAGE_FILE);
    let stored = probed_caps(ctx, &id).and_then(|text| serde_json::from_str(&text).ok());
    if let Some(caps) = stored.filter(|c: &Capabilities| c.codecs != 0) {
        return Ok(caps);
    }
    let cmd = Cmd::new("podman").args(argv::caps(ctx)?).timeout(CAPS_WAIT);
    let out = ran(ctx, &cmd)?;
    let line = out
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    let caps: Capabilities = serde_json::from_str(line).map_err(|e| {
        Error::new(
            Code::Internal,
            format!("{} printed no capabilities: {e}", cmd.display()),
        )
    })?;
    let text = serde_json::to_vec(&caps)
        .map_err(|e| Error::new(Code::Internal, format!("cannot encode the caps: {e}")))?;
    // The caps first: a stamp without its caps would keep an old probe.
    fsx::write_atomic(&caps_file, &text)?;
    fsx::write_atomic(&stamp, format!("{id}\n").as_bytes())?;
    if caps.codecs == 0 {
        log::warn!(
            "the GPU encodes no codec: Moonlight gets no stream; the next start probes again"
        );
    }
    Ok(caps)
}

/// The caps file's text when the probe of the image `id` wrote it (the
/// stamp beside it names `id`), as [`ensure_caps`] reuses it; None while
/// no probe of that image ran. The doctor's encoder row reads it: the
/// probe is the image's own `encoder` line, and the doctor starts no
/// container.
pub fn probed_caps(ctx: &Ctx, id: &str) -> Option<String> {
    let stamp = ctx.paths.host_dir().join(CAPS_IMAGE_FILE);
    if !fs::read_to_string(stamp).is_ok_and(|s| s.trim() == id) {
        return None;
    }
    fs::read_to_string(ctx.paths.caps_file()).ok()
}

/// The entries of `devices.set` for `paired` ([`devices::moonlight`]):
/// each with its certificate as one PEM block ([`auth::canonical_pem`])
/// and the ids of `listed` it may open. A device whose certificate does
/// not read is left out with a warn line: sent, the head would refuse the
/// whole list.
fn served(
    paired: Vec<(devices::Device, String, String)>,
    listed: &[(Sid, i32)],
) -> Vec<HeadDevice> {
    let mut served = Vec::new();
    for (device, pem, sha) in paired {
        let Some(cert) = auth::canonical_pem(&pem) else {
            log::warn!(
                "device {} has a certificate that does not read: not served",
                device.id
            );
            continue;
        };
        let apps = match &device.sandboxes {
            Sandboxes::All => PermittedApps::All,
            Sandboxes::Only(open) => PermittedApps::Only(
                listed
                    .iter()
                    .filter(|(sid, _)| open.contains(sid))
                    .map(|(_, id)| *id)
                    .collect(),
            ),
        };
        served.push(HeadDevice {
            id: device.id,
            name: device.name,
            cert_sha256: sha,
            cert,
            apps,
        });
    }
    served
}

/// The `devices.set` list the register `paired` would give.
pub fn head_devices(
    ctx: &Ctx,
    paired: Vec<(devices::Device, String, String)>,
) -> Result<Vec<HeadDevice>> {
    let cfg = config::load(ctx)?;
    let listed = apps::listed(cfg.sandboxes.iter().map(|s| &s.name));
    Ok(served(paired, &listed))
}

/// What the head serves: every Moonlight device of the register (as
/// [`head_devices`] lists it), and one app per sandbox (`running` while
/// its session state names a container, `streaming` the device its
/// `stream.json` names while a stream is starting, runs or waits in its
/// grace).
pub fn payload(ctx: &Ctx) -> Result<(Vec<HeadDevice>, Vec<HeadApp>)> {
    let cfg = config::load(ctx)?;
    let listed = apps::listed(cfg.sandboxes.iter().map(|s| &s.name));
    let devices = served(devices::moonlight(ctx)?, &listed);
    let apps = listed
        .iter()
        .map(|(sid, app_id)| HeadApp {
            app_id: *app_id,
            title: sid.to_string(),
            // A state that does not read is a session too.
            running: state::load(ctx, sid)
                .map_or(true, |r| r.is_some_and(|r| r.container.is_some())),
            streaming: stream(ctx, sid).and_then(streamer_of),
        })
        .collect();
    Ok((devices, apps))
}

/// `stream.json` of `sid`'s session; None when it is missing, too long or
/// does not read.
pub fn stream(ctx: &Ctx, sid: &Sid) -> Option<StreamFile> {
    // The session writes the share dir: a link planted at the name would
    // read another session's stream, a fifo would block the state for good.
    let bytes = beneath::read(
        &ctx.paths.share_dir(sid),
        Path::new(share::STREAM),
        limits::STREAM_FILE_BYTES,
    )
    .ok()??;
    serde_json::from_slice(&bytes).ok()
}

/// The Moonlight device a stream state holds: its `cert_sha256` while the
/// stream starts, runs or waits in its grace, as 64 hex digits. The head
/// learns this one only; a podstage client's stream is no head's.
pub fn streamer_of(state: StreamFile) -> Option<String> {
    holder_of(state).filter(|d| is_cert(d))
}

/// The client a stream state holds while the stream starts, runs or waits
/// in its grace, as the streamer wrote it: a Moonlight device's
/// `cert_sha256` or a podstage client's device id.
pub fn holder_of(state: StreamFile) -> Option<String> {
    let holds = matches!(
        state.state.known(),
        Some(StreamPhase::Starting | StreamPhase::Streaming | StreamPhase::Grace)
    );
    state.device.filter(|_| holds)
}

/// A certificate's SHA-256 as the head names a Moonlight device.
pub fn is_cert(device: &str) -> bool {
    device.len() == 64 && device.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A head [`start_head`] started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    pub container: String,
    /// The id of the session image it runs, as looked up for its caps.
    pub image: String,
}

/// Starts the head (`podman run -d`) after [`ensure_identity`] and
/// [`ensure_caps`]; a head container of this instance left from an
/// earlier run is stopped first. The session image is looked up anew
/// through `image`, which then holds what the head runs.
/// `Code::ImageMissing` without the session image, before anything runs:
/// the supervisor waits for the image on that code.
pub fn start_head(ctx: &Ctx, image: &image::Cache) -> Result<Started> {
    image.forget();
    let Some(id) = image.get(ctx)?.map(|f| f.id) else {
        return Err(Error::new(
            Code::ImageMissing,
            "the session image is not built; run `podstage runtime build` or the doctor's fix",
        ));
    };
    ensure_identity(ctx)?;
    caps_of(ctx, Some(id.clone()))?;
    let cfg = config::load(ctx)?;
    let parent = cgroup::manager(ctx).as_deref() == Some(cgroup::SYSTEMD);
    let argv = argv::head(ctx, &cfg, parent)?;
    stop_head(ctx)?;
    // `--rm` removes a head that ran; one whose start failed stays and
    // holds the name, which refuses every later run.
    if let Some(row) = calls::head(ctx)?.filter(|r| !r.live()) {
        calls::remove(ctx, &row.id)?;
    }
    let cmd = Cmd::new("podman").args(argv).timeout(RUN_WAIT);
    let out = ran(ctx, &cmd)?;
    Ok(Started {
        container: out.trim().to_owned(),
        image: id,
    })
}

/// Stops this instance's head container when one lives; `--rm` removes
/// it. True when one was stopped.
pub fn stop_head(ctx: &Ctx) -> Result<bool> {
    let Some(row) = calls::head(ctx)?.filter(HeadRow::live) else {
        return Ok(false);
    };
    match calls::stop(ctx, &row.id, HEAD_STOP_S) {
        Stopped::Done => Ok(true),
        Stopped::Absent => Ok(false),
        Stopped::NoAnswer => Err(Error::new(
            Code::NoAnswer,
            format!("podman did not stop the head {} in time", row.id),
        )),
        Stopped::Failed(outcome) => Err(calls::stop_failure(&row.id, HEAD_STOP_S, outcome)),
    }
}

/// Whether a head of the image `ran` runs another image than the session
/// image is now (`now`, None: not built): after a rebuild the companion
/// starts it anew, or it keeps offering the old image's codecs. A missing
/// image changes nothing.
pub fn head_outdated(ran: &str, now: Option<&image::Facts>) -> bool {
    now.is_some_and(|f| !same_image(&f.id, ran))
}

/// Two image ids name one image: equal, or one a prefix (12 or more
/// characters) of the other.
fn same_image(a: &str, b: &str) -> bool {
    let prefix = |short: &str, of: &str| short.len() >= 12 && of.starts_with(short);
    a == b || prefix(a, b) || prefix(b, a)
}

/// The host's language: the config's, or `env` (the environment's) when
/// it says `auto` or cannot be read.
pub fn language(ctx: &Ctx, env: &str) -> String {
    match config::load(ctx).map(|c| c.app.language) {
        Ok(Language::En) => "en".to_owned(),
        Ok(Language::De) => "de".to_owned(),
        _ => env.to_owned(),
    }
}

/// The stdout of `cmd` when it exited 0; else `Code::NoAnswer` for a
/// timeout, `Code::NotFound` without podman, `Code::Internal` with the
/// last lines.
fn ran(ctx: &Ctx, cmd: &Cmd) -> Result<String> {
    match ctx.run.run(cmd) {
        Outcome::Ran { status: 0, out, .. } => Ok(out),
        Outcome::Ran {
            status, out, err, ..
        } => {
            let lines: Vec<&str> = out.lines().chain(err.lines()).collect();
            let tail = lines[lines.len().saturating_sub(12)..].join("\n");
            Err(Error::new(
                Code::Internal,
                format!("{} failed (exit {status}):\n{tail}", cmd.display()),
            ))
        }
        Outcome::NoAnswer => Err(Error::new(
            Code::NoAnswer,
            format!("{} gave no answer within {:?}", cmd.display(), cmd.timeout),
        )),
        Outcome::NotFound => Err(Error::new(Code::NotFound, "podman is not installed")),
    }
}
