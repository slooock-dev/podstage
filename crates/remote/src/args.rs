//! The arguments, the invite download's file name and the start mode
//! (F-CLT-01, F-CLT-02, F-CLT-03). Plain Rust: `--help` and `--version` need no
//! display.

use podstage_client::normalize_host;

use crate::state::ClientState;

pub const USAGE: &str = "usage: podstage-remote [--host HOST] [--code CODE] [--version]

The podstage client: start a host's sandboxes and stream them.
  --host HOST  host address to sign in at
  --code CODE  invite code from podstage web invite
  --version    print the version and exit";

/// What the command line asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Run { host: String, code: String },
    Help,
    Version,
}

/// The arguments after the program name; `Err` is the text of a usage error.
pub fn parse(args: &[String]) -> Result<Command, String> {
    let (mut host, mut code) = (String::new(), String::new());
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let (name, attached) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_owned())),
            _ => (arg.as_str(), None),
        };
        match name {
            "-h" | "--help" => return Ok(Command::Help),
            "--version" => return Ok(Command::Version),
            "--host" | "--code" => {
                let value = attached
                    .or_else(|| it.next().cloned())
                    .ok_or_else(|| format!("{name} needs a value"))?;
                if name == "--host" {
                    host = value;
                } else {
                    code = value;
                }
            }
            _ => return Err(format!("unknown argument {arg:?}")),
        }
    }
    Ok(Command::Run { host, code })
}

/// `(host:port, code)` from the file name of an invite download,
/// `podstage-client_<host>_<port>_<CODE>.AppImage`, with the suffix a
/// browser adds to a second download (` (1)`, `(1)`, `-1`). The code part
/// is the invite alphabet only.
pub fn prefill_from_name(path: &str) -> Option<(String, String)> {
    let name = path.rsplit('/').next()?;
    let stem = name
        .strip_prefix("podstage-client_")?
        .strip_suffix(".AppImage")?;
    let mut parts = stem.splitn(3, '_');
    let (host, port, tail) = (parts.next()?, parts.next()?, parts.next()?);
    let code = tail.get(..6)?;
    let suffix = tail.get(6..)?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let suffix_ok = suffix.is_empty() || {
        let s = suffix.strip_prefix([' ', '_', '-']).unwrap_or(suffix);
        let s = s.strip_prefix('(').unwrap_or(s);
        digits(s.strip_suffix(')').unwrap_or(s))
    };
    let host_ok = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    let port_ok = digits(port) && port.parse::<u16>().is_ok_and(|p| p != 0);
    let code_ok = code
        .chars()
        .all(|c| "ABCDEFGHJKMNPQRSTUVWXYZ23456789".contains(c));
    (host_ok && port_ok && code_ok && suffix_ok)
        .then(|| (format!("{host}:{port}"), code.to_owned()))
}

/// The host and code a start is prefilled with: the arguments, else the
/// file name `appimage`. Nothing for a host `state` is signed in to: the
/// downloaded file keeps its name, and every later start of it would offer a
/// spent code.
pub fn prefill(state: &ClientState, host: &str, code: &str, appimage: &str) -> (String, String) {
    if !host.is_empty() || !code.is_empty() {
        return (host.to_owned(), code.to_owned());
    }
    let Some((host, code)) = prefill_from_name(appimage) else {
        return (String::new(), String::new());
    };
    if !state.token.is_empty() && normalize_host(&host).ok().as_deref() == Some(&state.host) {
        return (String::new(), String::new());
    }
    (host, code)
}

/// The first screen of a start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartMode {
    Tiles,
    SignIn,
    /// The first-run assistant (F-CLT-03): place, sign in, Steam shortcut.
    Assistant,
    /// A start through `launch.sh` or in Gaming Mode with something
    /// missing: a screen naming it, never a step that would close Steam.
    Missing(Vec<Missing>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// No host or token is saved.
    SignIn,
    /// No `podstage-play` beside the client or in `PATH`.
    Player,
}

/// A start through the Steam shortcut's `launch.sh`, which exports
/// `PODSTAGE_LAUNCHER`; any value but an empty one counts.
pub fn by_launcher(value: Option<&str>) -> bool {
    value.is_some_and(|v| !v.is_empty())
}

/// What a start knows beside the saved state.
#[derive(Debug, Clone, Copy, Default)]
pub struct Start {
    /// Host or code given.
    pub prefilled: bool,
    /// Started through `launch.sh` or in Gaming Mode.
    pub by_steam: bool,
    /// `podstage-play` is there.
    pub has_player: bool,
    /// Client and `launch.sh` are in the data folder.
    pub placed: bool,
    pub steamos: bool,
}

/// A prefilled start opens the assistant. A start through Steam never
/// does: the shortcut exists, and its step would close the Steam that
/// started this client; what is missing shows instead. A manual start of a
/// set-up client off SteamOS opens the tiles (the caller places the
/// client again: a newer download replaces it). Every other manual start
/// (a downloaded AppImage opened by hand, the Deck's Desktop Mode) opens
/// the assistant.
pub fn start_mode(state: &ClientState, start: &Start) -> StartMode {
    if start.prefilled {
        return StartMode::Assistant;
    }
    let signed_in = !state.host.is_empty() && !state.token.is_empty();
    if start.by_steam {
        let missing: Vec<Missing> = [
            (!signed_in).then_some(Missing::SignIn),
            (!start.has_player).then_some(Missing::Player),
        ]
        .into_iter()
        .flatten()
        .collect();
        if missing.is_empty() {
            return StartMode::Tiles;
        }
        return StartMode::Missing(missing);
    }
    if signed_in && start.has_player && start.placed && !start.steamos {
        StartMode::Tiles
    } else {
        StartMode::Assistant
    }
}
