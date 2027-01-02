//! `podstage web take-over`: takes the signed-in devices of another podstage
//! over, through the running service, which holds the handover in memory and
//! which the devices reach afterwards. The way for a host without a screen
//! and for one the search does not find.
//!
//! The search finds whatever announces itself, and a stranger's podstage
//! allows its own request with a list it made up. So the person says that the
//! list is theirs before any invite is made for it.

use std::io::IsTerminal;
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use podstage_client::{Client, ClientError, Transport};
use podstage_core::auth::rights::Sandboxes;
use podstage_core::config;
use podstage_core::error::{Error, Result};
use podstage_proto::Code;
use podstage_proto::api::{
    DeviceRight, Empty, HandedDevice, Handover, HandoverHost, HandoverHosts, HandoverPick,
    HandoverStart, HandoverState, HandoverTake, ROUTES, Route,
};

use super::device::{Gets, sandboxes};
use super::web::may;
use super::{Env, ask, usage};

/// A search and the calls to the other host take their time.
const WAIT: Duration = Duration::from_secs(30);
/// Between two reads of the other host's answer.
const POLL: Duration = Duration::from_secs(1);

const NO_SERVICE: &str = "podstage is not running on this PC; start its service first";

/// What a device that only plays opens here: the choice, the only sandbox,
/// or none.
fn chosen(env: &Env, gets: Gets) -> Result<std::result::Result<Sandboxes, String>> {
    let said = gets.all_sandboxes || !gets.sandbox.is_empty();
    if !said && config::load(&env.ctx)?.sandboxes.len() != 1 {
        return Ok(Ok(Sandboxes::Only(Vec::new())));
    }
    gets.chosen(env)
}

pub fn run(
    env: &Env,
    address: Option<String>,
    yes: bool,
    manage: bool,
    gets: Gets,
) -> Result<ExitCode> {
    let opens = match chosen(env, gets)? {
        Ok(opens) => opens,
        Err(text) => return Ok(usage(&text)),
    };
    if yes && address.is_none() {
        return Ok(usage(
            "--yes asks nothing, and the search finds any podstage on the network; \
             name its address: podstage web take-over ADDRESS --yes",
        ));
    }
    if !yes && !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        return Ok(usage(
            "this asks before it takes the devices; without a terminal add --yes",
        ));
    }
    let client = Client::new(Transport::unix(env.ctx.paths.api_socket())).with_timeout(WAIT);
    let address = match address {
        Some(address) => address,
        None => match found(&client)? {
            Ok(address) => address,
            Err(text) => return Ok(usage(&text)),
        },
    };
    // From here on a signal takes the request back.
    env.interrupt.defer();
    let flow = begun(&client, &address)?;
    let address = flow.address.clone().unwrap_or(address);
    let host = flow.host.clone().unwrap_or_else(|| address.clone());
    if let Some(check) = flow.check {
        println!("Allow it on {host} ({address}): in the tray or on the Devices page there.");
        println!("Both ends show {check}.");
    }
    let withdrawn = |signal: i32| -> Result<ExitCode> {
        let _: Empty = call(&client, "devices.handover_cancel", &Empty {}, &host)?;
        println!("Withdrawn.");
        Ok(ExitCode::from(u8::try_from(128 + signal).unwrap_or(1)))
    };
    let listed = loop {
        let flow: Handover = call(&client, "devices.handover", &Empty {}, &host)?;
        if let Some(signal) = env.interrupt.caught() {
            return withdrawn(signal);
        }
        match flow.state {
            HandoverState::Waiting => std::thread::sleep(POLL),
            HandoverState::Listed => break flow.devices.unwrap_or_default(),
            HandoverState::Denied => {
                return Err(Error::new(Code::Forbidden, format!("{host} denied it")));
            }
            _ => {
                return Err(Error::new(
                    Code::NotFound,
                    format!("the request on {host} expired; ask again"),
                ));
            }
        }
    };
    if listed.is_empty() {
        let _: Empty = call(&client, "devices.handover_cancel", &Empty {}, &host)?;
        println!("{host} has no devices to take over.");
        return Ok(ExitCode::SUCCESS);
    }
    println!("Devices of {host} ({address}), and what each may do here:");
    for d in &listed {
        let (right, opens) = if manage && d.right.manages() {
            (DeviceRight::Manage, &Sandboxes::All)
        } else {
            (DeviceRight::Play, &opens)
        };
        println!(
            "  {}  {}; it opens: {}",
            d.name,
            may(right),
            sandboxes(opens)
        );
    }
    let there: Vec<&str> = listed
        .iter()
        .filter(|d| !manage && d.right.manages())
        .map(|d| d.name.as_str())
        .collect();
    if !there.is_empty() {
        println!(
            "To let those that manage {host} manage this PC too, add --manage: {}",
            there.join(", ")
        );
    }
    if !yes {
        let question = format!("Did you just allow this on {host} ({address})? [y/N] ");
        match answered(env, question) {
            Answered::Yes => {}
            Answered::No => {
                let _: Empty = call(&client, "devices.handover_cancel", &Empty {}, &host)?;
                println!("Nothing was taken over.");
                return Ok(ExitCode::FAILURE);
            }
            Answered::Signal(signal) => {
                println!();
                return withdrawn(signal);
            }
        }
    }
    let take = HandoverTake {
        devices: listed.iter().map(|d| pick(d, manage, &opens)).collect(),
    };
    let _: Empty = call(&client, "devices.handover_take", &take, &host)?;
    println!("Taken over. Each signs in here by itself while {host} is on.");
    println!("Browsers and Moonlight sign in anew: podstage web invite, podstage device pair");
    Ok(ExitCode::SUCCESS)
}

enum Answered {
    Yes,
    No,
    Signal(i32),
}

/// The answer to `question`, a no unless it is a yes. A signal ends the wait:
/// the read of the terminal goes on over it and stays behind in its thread.
fn answered(env: &Env, question: String) -> Answered {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(ask(&question));
    });
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(answer) if matches!(answer.as_str(), "y" | "Y") => return Answered::Yes,
            Ok(_) | Err(RecvTimeoutError::Disconnected) => return Answered::No,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if let Some(signal) = env.interrupt.caught() {
            return Answered::Signal(signal);
        }
    }
}

fn pick(d: &HandedDevice, manage: bool, opens: &Sandboxes) -> HandoverPick {
    let manages = manage && d.right.manages();
    HandoverPick {
        id: d.id.clone(),
        right: manages.then_some(DeviceRight::Manage),
        sandboxes: (!manages).then(|| opens.listed()),
    }
}

/// The address of the one podstage the search finds, or the text that says
/// what to name instead.
fn found(client: &Client) -> Result<std::result::Result<String, String>> {
    println!("Searching the network ...");
    let HandoverHosts { mut hosts } = call(client, "devices.handover_hosts", &Empty {}, "")?;
    Ok(match hosts.len() {
        0 => {
            Err("no other podstage found; name its address: podstage web take-over ADDRESS".into())
        }
        1 => Ok(hosts.remove(0).address),
        _ => {
            let line = |h: &HandoverHost| {
                format!("\n  podstage web take-over {}  # {}", h.address, h.name)
            };
            let lines: String = hosts.iter().map(line).collect();
            Err(format!("which podstage?{lines}"))
        }
    })
}

/// The handover with the host at `address`: the one that runs there already,
/// as after a command that was killed, else a new one.
fn begun(client: &Client, address: &str) -> Result<Handover> {
    let runs: Handover = call(client, "devices.handover", &Empty {}, address)?;
    let there = [address.to_owned(), format!("{address}:{}", default_port())];
    let same = runs.address.as_ref().is_some_and(|a| there.contains(a));
    if same && matches!(runs.state, HandoverState::Waiting | HandoverState::Listed) {
        return Ok(runs);
    }
    let ask = HandoverStart {
        address: address.to_owned(),
    };
    call(client, "devices.handover_start", &ask, address)
}

fn default_port() -> u16 {
    config::WebConfig::default().port
}

fn call<Q: serde::Serialize, A: serde::de::DeserializeOwned>(
    client: &Client,
    id: &str,
    ask: &Q,
    host: &str,
) -> Result<A> {
    let route: &Route = ROUTES
        .iter()
        .find(|r| r.id == id)
        .ok_or_else(|| Error::new(Code::Internal, format!("no route {id}")))?;
    client.call(route, ask).map_err(|e| said(e, host))
}

/// The refusal in words that name the other host.
fn said(e: ClientError, host: &str) -> Error {
    let ClientError::Api(e) = e else {
        return Error::new(Code::NoAnswer, NO_SERVICE);
    };
    let text = match e.code {
        Code::HostTooOld => format!("podstage on {host} is too old for this"),
        Code::NoAnswer => format!("{host} does not answer"),
        Code::RequestsOff => {
            format!("{host} takes no access requests; its Setup page switches them on")
        }
        Code::RequestPending => {
            format!("another device waits for an answer on {host}; try again in a few minutes")
        }
        Code::TooMany => "wait a few minutes, then ask again".to_owned(),
        Code::Busy => "another takeover of devices is running".to_owned(),
        Code::NotFound => format!("the list of {host} is gone; ask again"),
        Code::InvitesUsed => format!(
            "{host} did not confirm it, but an invite of this takeover is used already; look for \
             it in podstage web devices, then ask again for the missing ones"
        ),
        _ => e.detail,
    };
    Error::new(e.code, text)
}
