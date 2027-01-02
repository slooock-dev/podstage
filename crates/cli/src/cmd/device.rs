//! `podstage device`: the devices of this host, signed in or paired, what
//! each may do and the sandboxes it opens. `web devices`, `web revoke` and
//! `session pair` are the same actions under 0.10's names.
//!
//! A change written here reaches the head with the service's next tick. A
//! pairing is the exception: it goes through the running service, which
//! then tells the head the list it built itself. Sent past the service,
//! a list could be older than a revoke the service already pushed, and the
//! head would keep the revoked device without any sign of it.

use std::io::IsTerminal;
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::time::Duration;

use clap::{ArgGroup, Subcommand};
use podstage_client::{Client, ClientError, Transport};
use podstage_core::auth::rights::Sandboxes;
use podstage_core::config;
use podstage_core::error::{Error, Result};
use podstage_core::i18n::code_sentence;
use podstage_core::ops;
use podstage_core::podman::argv::Listen;
use podstage_core::run::Caller;
use podstage_proto::api::{DeviceRight, PendingPairing, PinRequest};
use podstage_proto::{Code, Sid};

use super::web::may;
use super::{Env, ask, run as body, sid, stamp, usage};

/// The sandboxes a new device gets.
#[derive(Default, PartialEq, clap::Args)]
pub struct Gets {
    /// A sandbox the device may open; repeat for more than one. Not needed
    /// while there is one.
    #[arg(long, value_name = "NAME", value_parser = sid)]
    pub sandbox: Vec<Sid>,
    /// Every sandbox, also one added later.
    #[arg(long, conflicts_with = "sandbox")]
    pub all_sandboxes: bool,
}

impl Gets {
    /// The choice, or the text of its refusal: a name that is no sandbox,
    /// and none named while there is not exactly one. No device gets every
    /// sandbox because nobody said which.
    pub fn chosen(self, env: &Env) -> Result<std::result::Result<Sandboxes, String>> {
        if self.all_sandboxes {
            return Ok(Ok(Sandboxes::All));
        }
        if !self.sandbox.is_empty() {
            return listed_only(env, self.sandbox);
        }
        let mut names: Vec<Sid> = config::load(&env.ctx)?
            .sandboxes
            .into_iter()
            .map(|s| s.name)
            .collect();
        Ok(match names.len() {
            0 => Err(
                "there is no sandbox yet; add one with podstage sandbox add NAME, or give all, \
                 also later ones, with --all-sandboxes"
                    .to_owned(),
            ),
            1 => Ok(Sandboxes::Only(vec![names.remove(0)])),
            _ => Err(format!(
                "which sandbox may the device open? Name it with --sandbox, or give all with \
                 --all-sandboxes:{}",
                names
                    .iter()
                    .map(|n| format!("\n  --sandbox {n}"))
                    .collect::<String>()
            )),
        })
    }
}

/// `names` as a list, or the text that names those that are no sandbox.
fn listed_only(env: &Env, names: Vec<Sid>) -> Result<std::result::Result<Sandboxes, String>> {
    let cfg = config::load(&env.ctx)?;
    let unknown: Vec<&str> = names
        .iter()
        .filter(|s| !cfg.sandboxes.iter().any(|c| c.name == **s))
        .map(Sid::as_str)
        .collect();
    if !unknown.is_empty() {
        return Ok(Err(format!("no sandbox {}", unknown.join(", "))));
    }
    Ok(Ok(Sandboxes::Only(names)))
}

/// What the pairing route may take: the core's wait for the head, and the
/// service's own work around it.
const PAIR_TIMEOUT: Duration = Duration::from_secs(ops::devices::PAIR_WAIT.as_secs() + 10);

/// The arguments of `device`.
#[derive(clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the devices with their kind, right, last use and sandboxes.
    List,
    /// Pair the Moonlight that shows this PIN; without a PIN, list the
    /// waiting requests.
    Pair {
        pin: Option<String>,
        /// The waiting request the PIN is for; asked for on a terminal
        /// when one waits.
        #[arg(long, value_name = "ID")]
        request: Option<String>,
        #[command(flatten)]
        gets: Gets,
    },
    /// Sign a device out and forget its pairing.
    Remove {
        /// Id or name from `podstage device list`.
        name: String,
    },
    /// Set which sandboxes a device may open.
    #[command(group(ArgGroup::new("which").required(true).args(["all", "sandbox"])))]
    Allow {
        /// Id or name from `podstage device list`.
        name: String,
        /// Every sandbox, also one added later.
        #[arg(long)]
        all: bool,
        /// Only these sandboxes; repeat for more than one.
        #[arg(long, value_name = "SANDBOX", value_parser = sid)]
        sandbox: Vec<Sid>,
    },
    /// Set whether a signed-in device only plays or manages podstage as
    /// well.
    Right {
        /// Id or name from `podstage device list`.
        name: String,
        right: Right,
    },
}

/// What a signed-in device may do.
#[derive(Clone, Copy, clap::ValueEnum)]
enum Right {
    Play,
    Manage,
}

pub fn run(env: &Env, args: Args) -> ExitCode {
    body(|| match args.command {
        Command::List => list(env),
        Command::Pair { pin, request, gets } => pair(env, pin.as_deref(), request.as_deref(), gets),
        Command::Remove { name } => {
            ops::devices::revoke(&env.ctx, Caller::Local, &name)?;
            println!("Removed '{name}'.");
            Ok(ExitCode::SUCCESS)
        }
        Command::Allow { name, all, sandbox } => allow(env, &name, all, sandbox),
        Command::Right { name, right } => {
            let right = match right {
                Right::Play => DeviceRight::Play,
                Right::Manage => DeviceRight::Manage,
            };
            let device = ops::devices::set_right(&env.ctx, &name, right)?;
            println!("'{}' {}.", device.name, may(device.right));
            Ok(ExitCode::SUCCESS)
        }
    })
}

fn list(env: &Env) -> Result<ExitCode> {
    let found = ops::devices::list(&env.ctx, Caller::Local)?;
    if found.devices.is_empty() {
        println!("No devices signed in.");
        return Ok(ExitCode::SUCCESS);
    }
    let width = found
        .devices
        .iter()
        .map(|d| d.name.chars().count())
        .max()
        .unwrap_or(0)
        .max("NAME".len());
    println!(
        "{:width$}  {:9}  {:6}  {:20}  SANDBOXES",
        "NAME", "KIND", "MAY", "LAST-SEEN"
    );
    for d in found.devices {
        let seen = d.last_seen.map_or_else(|| "-".to_owned(), stamp);
        println!(
            "{:width$}  {:9}  {:6}  {seen:20}  {}",
            d.name,
            d.kind.as_str(),
            d.right.as_str(),
            sandboxes(&d.sandboxes)
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// What a device opens, for a line of output.
pub fn sandboxes(s: &Sandboxes) -> String {
    match s.listed() {
        None => "all".to_owned(),
        Some(list) if list.is_empty() => "none".to_owned(),
        Some(list) => list.iter().map(Sid::as_str).collect::<Vec<_>>().join(","),
    }
}

fn allow(env: &Env, name: &str, all: bool, sandbox: Vec<Sid>) -> Result<ExitCode> {
    let wanted = if all {
        Sandboxes::All
    } else {
        match listed_only(env, sandbox)? {
            Ok(only) => only,
            Err(text) => return Ok(usage(&text)),
        }
    };
    let device = ops::devices::set_sandboxes(&env.ctx, name, wanted)?;
    println!("'{}' opens: {}.", device.name, sandboxes(&device.sandboxes));
    Ok(ExitCode::SUCCESS)
}

/// Pairs through the service while its socket answers, else in this
/// process, where a head without a service is the only one to take the PIN.
/// The PIN goes with one waiting request, see [`pick`]; without a PIN the
/// waiting requests are listed. The device opens what `gets` chooses, asked
/// for before the PIN goes out. An error after the PIN went out is final: a
/// second try would hand the PIN out twice.
pub fn pair(env: &Env, pin: Option<&str>, request: Option<&str>, gets: Gets) -> Result<ExitCode> {
    if let Some(pin) = pin {
        ops::devices::check_pin(pin).map_err(worded)?;
    }
    let socket = env.ctx.paths.api_socket();
    let client = UnixStream::connect(&socket)
        .is_ok()
        .then(|| Client::new(Transport::unix(socket)).with_timeout(PAIR_TIMEOUT));
    let waiting = match &client {
        Some(client) => client.devices_pending().map_err(refused),
        None => ops::devices::pending(&env.ctx, Caller::Local),
    }
    .map_err(worded)?
    .pending;
    let Some(pin) = pin else {
        if waiting.is_empty() {
            println!("No device waits for a PIN.");
            if moonlight_closed(env) {
                println!("{MOONLIGHT_CLOSED}");
            }
        } else {
            println!("Waiting for a PIN:{}", listed(&waiting));
        }
        return Ok(ExitCode::SUCCESS);
    };
    let opens = match gets.chosen(env)? {
        Ok(opens) => opens,
        Err(text) if !waiting.is_empty() => return Ok(usage(&text)),
        // Nobody to give one to: the refusal below says so.
        Err(_) => Sandboxes::Only(Vec::new()),
    };
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let chosen = match pick(request, &waiting, terminal, ask) {
        Pick::Send(chosen) => chosen,
        Pick::Gone => return Err(worded(Error::new(Code::NoPending, ""))),
        Pick::NoneWaits => {
            return Err(Error::new(
                Code::NoPending,
                "no device waits for a PIN; start the pairing in Moonlight",
            ));
        }
        Pick::Unnamed => {
            return Ok(usage(&format!(
                "name the request the PIN is for:{}",
                listed(&waiting)
            )));
        }
        Pick::Declined => {
            println!("Nothing was sent.");
            return Ok(ExitCode::FAILURE);
        }
    };
    let (name, opens) = match &client {
        Some(client) => {
            let paired = client.devices_pair(&PinRequest {
                request: chosen.request.clone(),
                pin: pin.to_owned(),
                sandboxes: Some(opens.listed()),
            });
            let paired = paired.map_err(|e| worded(refused(e)))?;
            (paired.name, Sandboxes::from_listed(paired.sandboxes))
        }
        None => {
            let request = &chosen.request;
            let paired =
                ops::devices::pair_moonlight(&env.ctx, Caller::Local, request, pin, Some(opens))
                    .map_err(worded)?;
            (paired.name, paired.sandboxes)
        }
    };
    println!("Paired '{name}'; it opens: {}.", sandboxes(&opens));
    Ok(ExitCode::SUCCESS)
}

/// What a Moonlight needs before it finds the host ([`moonlight_closed`]).
pub(super) const MOONLIGHT_CLOSED: &str = "Moonlight cannot reach podstage: access from the \
     network is off. Switch it on first: podstage web enable";

/// Whether the head's ports are closed, by the config: `serve --bind` can
/// say otherwise for one run.
pub(super) fn moonlight_closed(env: &Env) -> bool {
    let lan = config::load(&env.ctx).is_ok_and(|cfg| cfg.web.lan == Some(true));
    ops::host::listen(&env.ctx, lan).is_ok_and(|on| on == Listen::Closed)
}

/// What a PIN goes to.
#[derive(Debug, PartialEq)]
enum Pick<'a> {
    Send(&'a PendingPairing),
    /// The named request waits no more.
    Gone,
    NoneWaits,
    /// `--request` is missing and nobody can confirm.
    Unnamed,
    Declined,
}

/// The request `--request` names, or, on a terminal with exactly one
/// waiting, that one once the person confirmed its address. Never one
/// unseen: the only waiting request may be another device's. Prints the
/// request the PIN goes to.
fn pick<'a>(
    request: Option<&str>,
    waiting: &'a [PendingPairing],
    terminal: bool,
    ask: impl FnOnce(&str) -> String,
) -> Pick<'a> {
    let (chosen, confirm) = match (request, waiting) {
        (Some(id), list) => match list.iter().find(|p| p.request == id) {
            Some(chosen) => (chosen, false),
            None => return Pick::Gone,
        },
        (None, []) => return Pick::NoneWaits,
        (None, [only]) if terminal => (only, true),
        (None, _) => return Pick::Unnamed,
    };
    println!("Pairing {}.", described(chosen));
    if confirm
        && !matches!(
            ask("Is this your device's address? [y/N] ").as_str(),
            "y" | "Y"
        )
    {
        return Pick::Declined;
    }
    Pick::Send(chosen)
}

/// The address first: the name is the client's choice and may look like
/// one.
fn described(p: &PendingPairing) -> String {
    if p.name.is_empty() {
        format!("{} (no name)", p.address)
    } else {
        format!("{} (name: {:?})", p.address, p.name)
    }
}

fn listed(waiting: &[PendingPairing]) -> String {
    waiting
        .iter()
        .map(|p| format!("\n  {}  --request {}", described(p), p.request))
        .collect()
}

fn refused(e: ClientError) -> Error {
    match e {
        ClientError::Api(e) => Error::new(e.code, e.detail),
        ClientError::Down(why) => Error::new(Code::NoAnswer, why),
        ClientError::Protocol(why) => Error::new(Code::Internal, why),
        // Of a pinned host; this one is reached over the socket.
        e @ (ClientError::OtherCert(_) | ClientError::NoTls(_)) => {
            Error::new(Code::NoAnswer, e.to_string())
        }
    }
}

/// The catalog's sentence of the code in place of the detail. `invalid`
/// keeps its own, which names the field that is wrong, and
/// `image_missing`, which here names the head's contract.
fn worded(mut e: Error) -> Error {
    if !matches!(e.code, Code::Invalid | Code::ImageMissing)
        && let Some(sentence) = code_sentence("en", e.code)
    {
        e.detail = sentence;
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waits(request: &str) -> PendingPairing {
        PendingPairing {
            request: request.to_owned(),
            name: "tablet".to_owned(),
            address: "192.168.1.50".to_owned(),
            since: 1,
        }
    }

    #[test]
    fn test_one_waiting_request_is_confirmed_on_a_terminal_only() {
        podstage_testkit::covers!("F-DEV-11");
        let one = [waits("r1")];
        let pick_one = |terminal, answer: &str| {
            let mut asked = false;
            let got = pick(None, &one, terminal, |_| {
                asked = true;
                answer.to_owned()
            });
            (got, asked)
        };
        assert_eq!(pick_one(true, "y"), (Pick::Send(&one[0]), true));
        assert_eq!(pick_one(true, ""), (Pick::Declined, true));
        assert_eq!(pick_one(true, "n"), (Pick::Declined, true));
        assert_eq!(pick_one(false, "y"), (Pick::Unnamed, false));
    }

    #[test]
    fn test_several_waiting_requests_are_never_asked_about() {
        podstage_testkit::covers!("F-DEV-11");
        let two = [waits("r1"), waits("r2")];
        let never = |_: &str| -> String { unreachable!("asked") };
        assert_eq!(pick(None, &two, true, never), Pick::Unnamed);
        assert_eq!(pick(Some("r2"), &two, true, never), Pick::Send(&two[1]));
        assert_eq!(pick(Some("r9"), &two, true, never), Pick::Gone);
        assert_eq!(pick(None, &[], true, never), Pick::NoneWaits);
    }
}
