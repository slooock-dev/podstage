//! `podstage healthcheck`, the image's healthcheck mode (F-DOC-07): what a
//! session needs of the container, checked inside one that was started
//! with the session's flags. The doctor on the host starts no container.
//!
//! One line per check on stdout, `<status>\t<check>\t<detail>`, the status
//! `ok`, `warn`, `fail` or `info`; exit 1 when any check fails. A fact
//! that cannot be read fails its check: "not known" never passes.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::api::{SCM_AV1_MAIN8, SCM_H264, SCM_HEVC};
use podstage_proto::host::Capabilities;
use rustix::fs::{Access, access};
use rustix::io::Errno;

use crate::run::{Cmd, Ctx, Outcome};

use super::{FAILED, Inside};

/// The image's probe report (`containers/session/healthcheck.sh`): the
/// Vulkan devices, then the kcmp, nested-sandbox, audio and encoder lines.
pub const PROBE: &str = "podstage-healthcheck";

/// How long the probe report may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(60);

/// The one interface the stream host encodes with, as the encoder line
/// names it.
const ENCODER_INTERFACE: &str = "vulkan-video";

/// The GameStream codec bits of `Capabilities.codecs`, with their names.
const CODECS: &[(u32, &str)] = &[
    (SCM_H264, "H.264"),
    (SCM_HEVC, "HEVC"),
    (0x0000_0200, "HEVC Main10"),
    (SCM_AV1_MAIN8, "AV1"),
    (0x0002_0000, "AV1 Main10"),
    (0x0004_0000, "H.264 4:4:4"),
    (0x0008_0000, "HEVC 4:4:4"),
    (0x0010_0000, "HEVC Main10 4:4:4"),
    (0x0020_0000, "AV1 4:4:4"),
    (0x0040_0000, "AV1 Main10 4:4:4"),
];

/// Where the host binds each pair's host save folder in a session,
/// `<game>/<pair>` below it.
const SAVE_BINDS: &str = "run/podstage-saves";

/// A check's outcome; only `Fail` fails the healthcheck.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Fail,
    Info,
}

impl Status {
    pub fn word(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Fail => "fail",
            Status::Info => "info",
        }
    }
}

/// One Vulkan device as the report lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Device {
    index: String,
    kind: String,
    /// `none`, or codecs comma-separated.
    encode: String,
    name: String,
}

/// What the probe report said: the devices, or why there is none, and the
/// probe lines by kind (`kcmp`, `sandbox`, `audio`, `encoder`) as their two
/// further fields. Err: the report did not run, so no probe line exists.
struct Report {
    devices: Result<Vec<Device>, String>,
    probes: Result<Vec<(String, String, String)>, String>,
}

impl Report {
    /// The two fields of the probe line `kind`; Err: why there is none.
    fn probe(&self, kind: &str) -> Result<(&str, &str), String> {
        let lines = self
            .probes
            .as_ref()
            .map_err(|why| format!("not checked: {why}"))?;
        lines
            .iter()
            .find(|(k, _, _)| k == kind)
            .map(|(_, a, b)| (a.as_str(), b.as_str()))
            .ok_or_else(|| {
                format!(
                    "{PROBE} printed no {kind} line: the image is of another recipe, rebuild it"
                )
            })
    }
}

/// One line of the healthcheck.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub status: Status,
    pub name: &'static str,
    pub detail: String,
}

/// Runs every check, prints one line each and returns 0, or [`FAILED`]
/// when any check failed.
pub fn healthcheck(ctx: &Ctx, inside: &Inside) -> i32 {
    let rows = checks(ctx, inside);
    let mut out = std::io::stdout().lock();
    for row in &rows {
        let _ = writeln!(out, "{}\t{}\t{}", row.status.word(), row.name, row.detail);
    }
    if rows.iter().any(|r| r.status == Status::Fail) {
        FAILED
    } else {
        0
    }
}

/// The checks in their order: Vulkan, video encode, stream encoder, kcmp,
/// nested sandbox, sound daemons, uinput, uhid, cuse, ntsync, libraries,
/// save binds, share dir.
pub fn checks(ctx: &Ctx, inside: &Inside) -> Vec<Check> {
    let mut rows: Vec<(Status, &'static str, String)> = Vec::new();
    let report = report(ctx);
    rows.push(match &report.devices {
        Ok(list) => (Status::Ok, "vulkan", describe(list)),
        Err(why) => (Status::Fail, "vulkan", why.clone()),
    });
    rows.push(match &report.devices {
        Ok(list) => encode(list),
        Err(_) => (
            Status::Fail,
            "video encode",
            "not checked: no Vulkan device list".to_owned(),
        ),
    });
    rows.push(stream_encoder(report.probe("encoder")));
    rows.push(verdict("kcmp", report.probe("kcmp")));
    rows.push(verdict("nested sandbox", report.probe("sandbox")));
    rows.push(verdict("sound daemons", report.probe("audio")));
    rows.push(node(
        inside,
        "uinput",
        "/dev/uinput",
        Status::Warn,
        "Steam Input in the stream cannot create virtual controllers",
    ));
    rows.push(node(
        inside,
        "uhid",
        "/dev/uhid",
        Status::Fail,
        "the stream gets no gamepads",
    ));
    rows.push(node(
        inside,
        "cuse",
        "/dev/cuse",
        Status::Warn,
        "Steam Input in the stream cannot create virtual controllers",
    ));
    rows.push(match device_access(&inside.root.join("dev/ntsync")) {
        Ok(()) => (Status::Info, "ntsync", "/dev/ntsync accessible".to_owned()),
        Err(why) => (
            Status::Info,
            "ntsync",
            format!("/dev/ntsync {why}, Wine uses its own sync"),
        ),
    });
    rows.push(libraries(&inside.libraries));
    rows.push(save_binds(&inside.root.join(SAVE_BINDS)));
    rows.push(match folder_access(&inside.share, true) {
        Ok(()) => (
            Status::Ok,
            "share dir",
            format!("{} writable", inside.share.display()),
        ),
        Err(why) => (
            Status::Fail,
            "share dir",
            format!("{}: {why}", inside.share.display()),
        ),
    });
    rows.into_iter()
        .map(|(status, name, detail)| Check {
            status,
            name,
            detail,
        })
        .collect()
}

/// The image's probe report: its devices and its probe lines.
fn report(ctx: &Ctx) -> Report {
    let cmd = Cmd::new(PROBE).timeout(PROBE_TIMEOUT);
    let (status, out) = match ctx.run.run(&cmd) {
        Outcome::Ran { status, out, .. } => (status, out),
        Outcome::NotFound => {
            let why = format!("{PROBE} is not installed: not the session image");
            return Report {
                devices: Err(why.clone()),
                probes: Err(why),
            };
        }
        Outcome::NoAnswer => {
            let why = format!(
                "{PROBE} gave no answer within {} s",
                PROBE_TIMEOUT.as_secs()
            );
            return Report {
                devices: Err(why.clone()),
                probes: Err(why),
            };
        }
    };
    read(status, &out)
}

/// The report [`PROBE`] printed as `out` before it exited with `status`.
fn read(status: i32, out: &str) -> Report {
    let mut devices = Vec::new();
    let mut error = None;
    let mut probes = Vec::new();
    for line in out.lines() {
        // At most five fields: the name may hold tabs.
        let fields: Vec<&str> = line.splitn(5, '\t').collect();
        match fields.as_slice() {
            ["error", text] => error = Some(text.trim().to_owned()),
            ["device", index, kind, encode, name] => devices.push(Device {
                index: (*index).to_owned(),
                kind: (*kind).to_owned(),
                encode: (*encode).to_owned(),
                name: name.trim().to_owned(),
            }),
            ["device", index, kind, encode] => devices.push(Device {
                index: (*index).to_owned(),
                kind: (*kind).to_owned(),
                encode: (*encode).to_owned(),
                name: String::new(),
            }),
            [
                kind @ ("kcmp" | "sandbox" | "audio" | "encoder"),
                first,
                rest @ ..,
            ] => {
                // The text keeps its tabs.
                probes.push(((*kind).to_owned(), (*first).to_owned(), rest.join("\t")));
            }
            _ => {}
        }
    }
    let devices = if let Some(text) = error {
        Err(text)
    } else if status != 0 {
        Err(format!("{PROBE} exited with {status}"))
    } else if devices.is_empty() {
        Err(format!("{PROBE} listed no device"))
    } else {
        Ok(devices)
    };
    Report {
        devices,
        probes: Ok(probes),
    }
}

/// Whether the probe report of a container without a GPU says that the
/// image is whole: a Vulkan device (the software one), no failed probe and
/// a stream host that runs. What it encodes is not read: without a GPU
/// that is nothing.
pub(crate) fn offline(status: i32, out: &str) -> Result<(), String> {
    let report = read(status, out);
    report.devices.as_ref().map_err(Clone::clone)?;
    for kind in ["kcmp", "sandbox", "audio"] {
        let (status, _, text) = verdict("", report.probe(kind));
        if status == Status::Fail {
            return Err(format!("{kind}: {text}"));
        }
    }
    match report.probe("encoder")? {
        (ENCODER_INTERFACE, _) => Ok(()),
        (_, text) => Err(format!("encoder: {text}")),
    }
}

/// A probe line that carries its own verdict: its status word and text.
/// An unknown word fails, naming it.
fn verdict(
    check: &'static str,
    line: Result<(&str, &str), String>,
) -> (Status, &'static str, String) {
    let (word, text) = match line {
        Ok(fields) => fields,
        Err(why) => return (Status::Fail, check, why),
    };
    let status = match word {
        "ok" => Status::Ok,
        "warn" => Status::Warn,
        "fail" => Status::Fail,
        "info" => Status::Info,
        other => {
            return (
                Status::Fail,
                check,
                format!("unknown status {other}: {text}"),
            );
        }
    };
    (status, check, text.to_owned())
}

/// The `stream encoder` row for the capabilities `caps` (the JSON the
/// image's encoder line carries, as `podstage-host caps` prints it): the
/// doctor's row from the probe the host stored, worded as the image's.
pub fn encoder_row(caps: &str) -> (Status, String) {
    let (status, _, detail) = stream_encoder(Ok((ENCODER_INTERFACE, caps.trim())));
    (status, detail)
}

/// The stream host's own encode probe: what the head offers Moonlight. No
/// codec fails, as does an unreadable line: a codec offered but not encoded
/// ends the stream after Moonlight chose it.
fn stream_encoder(line: Result<(&str, &str), String>) -> (Status, &'static str, String) {
    const CHECK: &str = "stream encoder";
    let (interface, text) = match line {
        Ok(fields) => fields,
        Err(why) => return (Status::Fail, CHECK, why),
    };
    if interface == "error" {
        return (Status::Fail, CHECK, text.to_owned());
    }
    if interface != ENCODER_INTERFACE {
        return (
            Status::Fail,
            CHECK,
            format!("unknown encoder interface {interface}: {text}"),
        );
    }
    let caps: Capabilities = match serde_json::from_str(text) {
        Ok(caps) => caps,
        Err(e) => {
            return (
                Status::Fail,
                CHECK,
                format!("unreadable capabilities ({e}): {text}"),
            );
        }
    };
    if caps.codecs == 0 {
        return (
            Status::Fail,
            CHECK,
            "Vulkan Video: the stream host encodes no codec on this GPU".to_owned(),
        );
    }
    let mut names: Vec<String> = CODECS
        .iter()
        .filter(|(bit, _)| caps.codecs & bit != 0)
        .map(|(_, name)| (*name).to_owned())
        .collect();
    let known = CODECS.iter().fold(0, |all, (bit, _)| all | bit);
    if caps.codecs & !known != 0 {
        names.push(format!("0x{:08x}", caps.codecs & !known));
    }
    let hdr = if caps.hdr { "; HDR" } else { "" };
    (
        Status::Ok,
        CHECK,
        format!("Vulkan Video: {}{hdr}", names.join(", ")),
    )
}

fn describe(devices: &[Device]) -> String {
    let each: Vec<String> = devices
        .iter()
        .map(|d| {
            format!("{} {} {}", d.index, d.kind, d.name)
                .trim_end()
                .to_owned()
        })
        .collect();
    format!("{} device(s): {}", devices.len(), each.join(", "))
}

/// Vulkan Video encode: the streamer encodes with it, a device without it
/// cannot stream.
fn encode(devices: &[Device]) -> (Status, &'static str, String) {
    let encoding: Vec<String> = devices
        .iter()
        .filter(|d| !d.encode.is_empty() && d.encode != "none")
        .map(|d| format!("device {}: {}", d.index, d.encode))
        .collect();
    if encoding.is_empty() {
        (
            Status::Fail,
            "video encode",
            "no device encodes with Vulkan Video".to_owned(),
        )
    } else {
        (Status::Ok, "video encode", encoding.join(", "))
    }
}

/// A device node the session opens read-write: `missing` at `severity`
/// with what breaks, `ok` when accessible.
fn node(
    inside: &Inside,
    check: &'static str,
    path: &str,
    severity: Status,
    breaks: &str,
) -> (Status, &'static str, String) {
    let at = inside.root.join(path.trim_start_matches('/'));
    match device_access(&at) {
        Ok(()) => (Status::Ok, check, format!("{path} accessible")),
        Err(why) => (severity, check, format!("{path} {why}, {breaks}")),
    }
}

/// Whether this process may read and write `path`; Err: why not, in words.
fn device_access(path: &Path) -> Result<(), String> {
    access(path, Access::READ_OK | Access::WRITE_OK).map_err(|e| match e {
        Errno::NOENT => "missing".to_owned(),
        Errno::ACCESS | Errno::PERM | Errno::ROFS => "not accessible".to_owned(),
        other => format!("cannot be checked ({other})"),
    })
}

/// A folder this process can list, and write into when `write`.
fn folder_access(dir: &Path, write: bool) -> Result<(), String> {
    let meta = fs::metadata(dir).map_err(|e| e.to_string())?;
    if !meta.is_dir() {
        return Err("not a folder".to_owned());
    }
    let mut want = Access::READ_OK | Access::EXEC_OK;
    if write {
        want |= Access::WRITE_OK;
    }
    access(dir, want).map_err(|e| e.to_string())?;
    fs::read_dir(dir).map(drop).map_err(|e| e.to_string())
}

/// The libraries the host bound (`STEAM_COMPAT_MOUNTS`): each must list.
/// An overlay that did not mount, or a plain bind of a folder the host
/// lost, shows here, not as a game that finds no files.
fn libraries(list: &[PathBuf]) -> (Status, &'static str, String) {
    if list.is_empty() {
        return (Status::Info, "libraries", "none bound".to_owned());
    }
    let broken: Vec<String> = list
        .iter()
        .filter_map(|lib| {
            folder_access(lib, false)
                .err()
                .map(|why| format!("{}: {why}", lib.display()))
        })
        .collect();
    if broken.is_empty() {
        (
            Status::Ok,
            "libraries",
            format!("{} bound and readable", list.len()),
        )
    } else {
        (Status::Fail, "libraries", broken.join("; "))
    }
}

/// The host save folders bound for the engine, `<game>/<pair>` below
/// `root`: each must be a folder the engine can read and write.
fn save_binds(root: &Path) -> (Status, &'static str, String) {
    let games = match fs::read_dir(root) {
        Ok(dir) => dir,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return (Status::Info, "save binds", "none bound".to_owned());
        }
        Err(e) => {
            return (
                Status::Fail,
                "save binds",
                format!("{}: {e}", root.display()),
            );
        }
    };
    let mut count = 0;
    let mut broken = Vec::new();
    for game in games {
        let pairs = match game.and_then(|g| fs::read_dir(g.path())) {
            Ok(pairs) => pairs,
            Err(e) => {
                broken.push(format!("{}: {e}", root.display()));
                continue;
            }
        };
        for pair in pairs {
            match pair {
                Ok(pair) => {
                    count += 1;
                    if let Err(why) = folder_access(&pair.path(), true) {
                        broken.push(format!("{}: {why}", pair.path().display()));
                    }
                }
                Err(e) => broken.push(format!("{}: {e}", root.display())),
            }
        }
    }
    if !broken.is_empty() {
        (Status::Fail, "save binds", broken.join("; "))
    } else if count == 0 {
        (Status::Info, "save binds", "none bound".to_owned())
    } else {
        (
            Status::Ok,
            "save binds",
            format!("{count} bound, readable and writable"),
        )
    }
}
