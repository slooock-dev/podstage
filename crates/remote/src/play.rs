//! The stream client child: where `podstage-play` is, the ticket file it
//! reads and the lines it writes. It runs in front of the client, so its
//! window takes the focus in Gaming Mode (R-CLT-05); stopping it ends its
//! whole process group.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use podstage_core::fsx;
use podstage_core::run::{Cmd, Outcome, Runner};
use podstage_proto::api::{NativeTicket, Surface};
use podstage_proto::host::Over;
use podstage_sdlui::controller::Controller;
use podstage_sdlui::steam_button::Choice;
use serde_json::Value;

use crate::state::Pointer;
use crate::stream::{Codec, StreamSettings};

pub const BINARY: &str = "podstage-play";
/// `podstage-play`'s exit when a cipher the ticket promises did not come
/// through the handshake: nothing was streamed.
pub const UNSEALED: i32 = 5;
/// Its exit when the session is HDR and this device does not show it.
pub const NO_HDR: i32 = 6;
/// The longest `podstage-play --decoders` may take: it looks up FFmpeg's
/// decoders and opens no window.
const DECODERS_TIMEOUT: Duration = Duration::from_secs(10);
/// The same for `--hdr`, which opens the GPU and a window that never shows.
const HDR_TIMEOUT: Duration = Duration::from_secs(20);

/// `podstage-play` beside the client's own binary, else the first one in
/// `path` (the value of `PATH`).
pub fn find(exe_dir: Option<&Path>, path: Option<&OsStr>) -> Option<PathBuf> {
    let runs = |p: &Path| {
        fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    let listed = path.map(|p| std::env::split_paths(p).collect::<Vec<_>>());
    exe_dir
        .map(Path::to_path_buf)
        .into_iter()
        .chain(listed.into_iter().flatten())
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(BINARY))
        .find(|p| runs(p))
}

/// The lines of `podstage-play` the client follows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    Connected,
    /// Frames per second shown and the decode time of the last second, ms.
    Stats {
        fps: f64,
        decode_ms: f64,
    },
    /// Why the host ends the stream, for one beside another device's.
    Over(Over),
}

/// How one stream ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// `ended user`: the overlay's Disconnect or the window closed.
    Disconnected,
    /// The overlay's End session.
    EndSession,
    /// `ended host`: the session ended.
    Host,
    /// Stopped by the client.
    Stopped,
    /// An error: the exit code and podstage-play's English detail.
    Failed { exit: i32, detail: String },
}

/// How this device's mouse and pads go into the stream.
#[derive(Debug, Clone, Copy)]
pub struct Hands {
    pub pointer: Pointer,
    /// The buttons that open Steam, if any.
    pub steam: Option<Choice>,
    pub controller: Controller,
}

/// What one run of the stream client needs.
#[derive(Clone)]
pub struct Player {
    pub binary: Option<PathBuf>,
    pub runner: Arc<dyn Runner>,
    /// Where the ticket file goes.
    pub runtime: PathBuf,
    /// The language of the stream's texts, handed on as `PS_LANG`; none:
    /// `podstage-play` takes the device's.
    pub lang: Option<String>,
    /// Ticket files written so far, shared by the clones.
    tickets: Arc<AtomicU64>,
    /// Another device plays what this one streams.
    beside: bool,
}

/// Removes the ticket files a client that no longer runs left in `runtime`
/// (one killed before it could): they hold session keys. A file of a running
/// client stays.
pub fn sweep(runtime: &Path) {
    let Ok(entries) = fs::read_dir(runtime) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let pid = name
            .to_str()
            .and_then(|n| n.strip_prefix("ticket-")?.strip_suffix(".json"))
            .and_then(|n| n.split('-').next()?.parse::<u32>().ok());
        let Some(pid) = pid else { continue };
        let runs = pid != std::process::id() && Path::new(&format!("/proc/{pid}")).exists();
        if !runs && let Err(e) = fs::remove_file(entry.path()) {
            log::warn!("a left ticket file stays: {e}");
        }
    }
}

/// Removes the ticket on every way out: it holds the session keys, and
/// `podstage-play` removes it only when it got as far as reading it.
struct TicketFile(PathBuf);

impl Drop for TicketFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl Player {
    pub fn new(binary: Option<PathBuf>, runner: Arc<dyn Runner>, runtime: PathBuf) -> Player {
        Player {
            binary,
            runner,
            runtime,
            lang: None,
            tickets: Arc::default(),
            beside: false,
        }
    }

    /// The same for a stream beside the device that plays.
    pub fn beside(self) -> Player {
        Player {
            beside: true,
            ..self
        }
    }

    /// The ticket as a file, mode 0600 in a 0700 folder.
    fn ticket_file(&self, ticket: &NativeTicket) -> Result<TicketFile, String> {
        let n = self.tickets.fetch_add(1, Ordering::Relaxed);
        let path = self
            .runtime
            .join(format!("ticket-{}-{n}.json", std::process::id()));
        fs::create_dir_all(&self.runtime)
            .and_then(|()| fs::set_permissions(&self.runtime, fs::Permissions::from_mode(0o700)))
            .map_err(|e| format!("cannot make the ticket folder: {e}"))?;
        let bytes =
            serde_json::to_vec(ticket).map_err(|e| format!("cannot write the ticket: {e}"))?;
        fsx::write_private(&path, &bytes).map_err(|e| format!("cannot write the ticket: {e}"))?;
        Ok(TicketFile(path))
    }

    /// The codecs `podstage-play` decodes, from its `decoders` line; empty
    /// when it names none (not installed, or a version without the option).
    pub fn decoders(&self) -> Vec<Codec> {
        self.codecs("decoders", DECODERS_TIMEOUT)
    }

    /// The codecs this device shows in HDR, from its `hdr` line; empty the
    /// same way.
    pub fn hdr(&self) -> Vec<Codec> {
        self.codecs("hdr", HDR_TIMEOUT)
    }

    /// The codecs in the one line of `podstage-play --{question}`.
    fn codecs(&self, question: &str, timeout: Duration) -> Vec<Codec> {
        let Some(binary) = &self.binary else {
            return Vec::new();
        };
        let cmd = Cmd::new(binary)
            .arg(format!("--{question}"))
            .timeout(timeout);
        let Outcome::Ran { status: 0, out, .. } = self.runner.run(&cmd) else {
            return Vec::new();
        };
        let line = out
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find(|v| v["event"] == question);
        let names = line.as_ref().and_then(|v| v["codecs"].as_array());
        names
            .into_iter()
            .flatten()
            .filter_map(|n| Codec::of_name(n.as_str()?))
            .collect()
    }

    /// Streams `ticket` with `stream`'s arguments until the stream ends or
    /// `stop` turns true. `surface`: what the session shows, where known;
    /// with the pointer mode it says who gets a Steam Deck's right trackpad.
    pub fn play(
        &self,
        ticket: &NativeTicket,
        hands: Hands,
        surface: Option<Surface>,
        stream: &StreamSettings,
        stop: &AtomicBool,
        on_event: &mut dyn FnMut(Event),
    ) -> End {
        let failed = |exit, detail: String| End::Failed { exit, detail };
        let Some(binary) = &self.binary else {
            return failed(-1, format!("{BINARY} is not installed"));
        };
        // Stopped before it began: no ticket is written.
        if stop.load(Ordering::Acquire) {
            return End::Stopped;
        }
        let file = match self.ticket_file(ticket) {
            Ok(file) => file,
            Err(e) => return failed(-1, e),
        };
        let mut args: Vec<OsString> = vec!["--ticket".into(), file.0.clone().into()];
        if let Some(name @ (Surface::Bigpicture | Surface::Podstage)) = surface {
            args.extend(["--surface".into(), name.as_str().into()]);
        }
        args.push("--fullscreen".into());
        if self.beside {
            args.push("--beside".into());
        }
        args.extend(stream.play_args().into_iter().map(OsString::from));
        match hands.pointer {
            Pointer::Automatic => args.push("--auto-mouse".into()),
            Pointer::Games => {}
            Pointer::Desktop => args.push("--absolute-mouse".into()),
        }
        if let Some(steam) = hands.steam {
            args.extend(["--steam-button".into(), steam.to_string().into()]);
        }
        if !hands.controller.is_automatic() {
            args.extend(["--controller".into(), hands.controller.name().into()]);
        }
        let mut cmd = Cmd::new(binary).args(args);
        if let Some(lang) = &self.lang {
            cmd = cmd.env("PS_LANG", lang);
        }
        let mut ended: Option<(String, String)> = None;
        let mut end_session = false;
        let outcome = self.runner.run_foreground(&cmd, stop, &mut |line| {
            let Ok(v) = serde_json::from_slice::<Value>(line) else {
                return;
            };
            let text = |key: &str| v[key].as_str().unwrap_or_default().to_owned();
            match v["event"].as_str() {
                Some("connected") => on_event(Event::Connected),
                Some("stats") => on_event(Event::Stats {
                    fps: v["fps"].as_f64().unwrap_or(0.0),
                    decode_ms: v["decode_ms"].as_f64().unwrap_or(0.0),
                }),
                Some("over") => {
                    // A reason of a later version is none this one can name.
                    if let Ok(why) = serde_json::from_value(v["why"].clone()) {
                        on_event(Event::Over(why));
                    }
                }
                Some("menu") => end_session = v["choice"] == "end_session",
                Some("ended") => ended = Some((text("reason"), text("detail"))),
                _ => {}
            }
        });
        if stop.load(Ordering::Acquire) {
            return End::Stopped;
        }
        let status = match outcome {
            Outcome::Ran { status, .. } => status,
            Outcome::NotFound => return failed(-1, format!("{BINARY} is not installed")),
            Outcome::NoAnswer => return failed(-1, format!("{BINARY} gave no answer")),
        };
        match ended {
            Some((reason, _)) if reason == "user" && end_session => End::EndSession,
            Some((reason, _)) if reason == "user" => End::Disconnected,
            Some((reason, _)) if reason == "host" => End::Host,
            Some((_, detail)) => failed(status, detail),
            None => failed(
                status,
                format!("{BINARY} ended without saying why (exit {status})"),
            ),
        }
    }
}
