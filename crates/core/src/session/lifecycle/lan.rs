//! The LAN between the sessions: a bridge in a container of its own (the
//! switch) and one NIC, `lan0`, per session on it, so games in two sessions
//! find each other by broadcast, multicast and TCP. The default route and
//! the stream stay on pasta.
//!
//! A session joins with `host.session_lan` on and more than one sandbox.
//! [`plan`] runs before `podman run`: it sees to the switch and gives the
//! sandbox its address, which the run's arguments name; without it nothing
//! about the start changes. [`join`] runs right after the run, before
//! anything is launched in the session: it makes the NIC from the host. The
//! session's container gets no capability, device or privilege for it.
//!
//! The switch is the session image without network, capabilities or a
//! writable file. The kernel removes a port with the session it leads to,
//! however that ended, and the switch ends itself once no port was left for
//! some seconds ([`SWITCH`]): no session, stop or service has to clean up.
//!
//! Every failure leaves a session that runs without the LAN; the caller
//! says so. Each command has a timeout.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::time::Duration;

use podstage_proto::{Code, Sid};
use serde::{Deserialize, Serialize};

use crate::config::{self, Config};
use crate::error::{Error, Result};
use crate::fsx;
use crate::locks::{self, FileGuard, Rank};
use crate::podman::argv::Lan;
use crate::podman::calls::{self, INSTANCE_LABEL, LAN_LABEL, Switch};
use crate::run::{Cmd, Ctx, Outcome};
use crate::sys::ProcRead;

use super::begin;

/// What a question to podman or `ip` may take.
const ASK: Duration = Duration::from_secs(5);
/// What the start of the switch may take.
const START: Duration = Duration::from_secs(20);
/// What making or taking back a NIC may take.
const WIRE: Duration = Duration::from_secs(10);
/// How long a start waits for another one at the switch.
const LOCK: Duration = Duration::from_secs(15);

/// The ranges to choose from, each a /24, the first that overlaps no route
/// of the host: pasta carries what a session sends to the host's networks,
/// and `lan0` would take that over for its own range, silently.
const RANGES: [Ipv4Addr; 6] = [
    Ipv4Addr::new(10, 77, 0, 0),
    Ipv4Addr::new(172, 29, 77, 0),
    Ipv4Addr::new(192, 168, 177, 0),
    Ipv4Addr::new(10, 213, 77, 0),
    Ipv4Addr::new(172, 22, 177, 0),
    Ipv4Addr::new(192, 168, 213, 0),
];

/// A route of fewer bits is a part of a default route, as a VPN splits it,
/// and says nothing about a network in use.
const NETWORK_BITS: u8 = 8;

/// The last numbers of an address; .1 is left out as many games and tools
/// take it for a router.
const NUMBERS: std::ops::RangeInclusive<u8> = 2..=254;

/// What the switch runs ([`switch_args`]).
const SWITCH: &str = include_str!("../../../assets/lan/switch.sh");
/// Makes a NIC ([`wire`]).
const NIC: &str = include_str!("../../../assets/lan/nic.sh");
/// Takes the host name back ([`retract`]).
const RETRACT: &str = include_str!("../../../assets/lan/retract.sh");

/// `state/lan.json`: the range of the LAN and the last number of each
/// sandbox's address. A sandbox keeps its number while it exists, so a
/// saved server address stays right. The range stays while the switch runs
/// and while no route of the host claims it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Book {
    range: Ipv4Addr,
    numbers: BTreeMap<String, u8>,
}

/// The place of the session of `sid` in the LAN, the switch running; None
/// for one that is not to join: the setting is off, or there is no second
/// sandbox. Nothing is asked or started then.
pub(super) fn plan(ctx: &Ctx, cfg: &Config, sid: &Sid) -> Option<Result<Lan>> {
    (cfg.host.session_lan && cfg.sandboxes.len() > 1).then(|| place(ctx, sid))
}

fn place(ctx: &Ctx, sid: &Sid) -> Result<Lan> {
    // Known before the run: the arguments then hold nothing of a LAN that
    // cannot come.
    calls::answer(ctx, &Cmd::new("nsenter").args(["--version"]).timeout(ASK))?;
    let _guard = lock(ctx)?;
    // Read again under the lock: the start's own config is as old as its
    // provisioning, and a sandbox created since may run by now. Its number
    // would read as free, and [`wire`] would take its NIC away.
    let cfg = config::load(ctx)?;
    let mut book = switch(ctx)?;
    let known = book.clone();
    let number = book.number(&cfg, sid)?;
    if book != known {
        book.save(ctx)?;
    }
    Ok(Lan {
        host: host_name(sid),
        address: at(book.range, number),
    })
}

/// Puts the session in `container` on the LAN at the place `lan` its run
/// named. On an error its host name no longer points there.
pub(super) fn join(ctx: &Ctx, sid: &Sid, lan: &Lan, container: &str) -> Result<()> {
    let joined = lock(ctx).and_then(|_guard| match wire(ctx, lan, container) {
        // An idle switch ends by itself, also while this start looks at it.
        Err(_) if gone(ctx) => wire(ctx, lan, container),
        other => other,
    });
    match &joined {
        Ok(()) => log::info!("{sid}: on the session LAN as {}", lan.address),
        Err(_) => {
            if let Err(e) = retract(ctx, sid, lan, container) {
                log::warn!("{sid}: its own name points to no address: {e}");
            }
        }
    }
    joined
}

/// One at a time decides about the switch and the addresses.
fn lock(ctx: &Ctx) -> Result<FileGuard> {
    locks::file_lock_ranked(
        &ctx.paths.lan_file().with_extension("lock"),
        LOCK,
        Rank::Leaf,
    )
}

fn gone(ctx: &Ctx) -> bool {
    matches!(calls::switch(ctx, ASK), Ok(Switch::Dead | Switch::Absent))
}

/// The running switch's book. One that does not run is started, with the
/// range chosen anew: no session is on it.
fn switch(ctx: &Ctx) -> Result<Book> {
    let mut book = Book::load(ctx);
    let state = calls::switch(ctx, ASK)?;
    if matches!(state, Switch::Running(_)) {
        return Ok(book);
    }
    let range = free_range(&routes(ctx)?, book.range).ok_or_else(|| {
        Error::new(
            Code::Internal,
            "every address range for it is a network of this host",
        )
    })?;
    if range != book.range {
        book.range = range;
        book.save(ctx)?;
    }
    let args = switch_args(ctx, state == Switch::Dead);
    let (ran, outcome) = begin::run_detached(ctx, None, &args, START);
    let name = ctx.paths.lan_container();
    done(&format!("{ran} of {name}"), START, outcome)?;
    Ok(book)
}

/// Nothing for a command that exited 0, else an error that names it as
/// `what` with its last line: its arguments hold a script.
fn done(what: &str, limit: Duration, outcome: Outcome) -> Result<()> {
    let (code, why) = match outcome {
        Outcome::Ran { status: 0, .. } => return Ok(()),
        Outcome::Ran { status, err, .. } => {
            let last = err.lines().map(str::trim).rfind(|l| !l.is_empty());
            let last = last.unwrap_or_default();
            (Code::Internal, format!("failed (exit {status}): {last}"))
        }
        Outcome::NoAnswer => (
            Code::NoAnswer,
            format!("gave no answer within {} s", limit.as_secs()),
        ),
        Outcome::NotFound => (Code::NotFound, "is not installed".to_owned()),
    };
    Err(Error::new(code, format!("{what} {why}")))
}

/// `replace` for a dead switch, which still holds the name. Without one the
/// name is free, and a container that takes it meanwhile fails the run.
fn switch_args(ctx: &Ctx, replace: bool) -> Vec<String> {
    let label = |key: &str, value: &str| format!("--label={key}={value}");
    let mut args: Vec<String> = ["run", "-d", "--rm", "--pull=never"]
        .map(str::to_owned)
        .to_vec();
    args.extend(replace.then(|| "--replace".to_owned()));
    args.extend(["--name".to_owned(), ctx.paths.lan_container()]);
    args.push(label(LAN_LABEL, "1"));
    args.push(label(INSTANCE_LABEL, &ctx.paths.instance));
    args.extend(
        [
            "--network=none",
            "--read-only",
            "--cap-drop=all",
            "--security-opt=no-new-privileges",
            "--security-opt=label=disable",
            "--entrypoint=/bin/sh",
        ]
        .map(str::to_owned),
    );
    args.push(ctx.paths.session_image());
    args.extend(["-c", SWITCH, "switch"].map(str::to_owned));
    args
}

/// Makes the NIC of `container`; a switch that ended since [`plan`] is
/// started again. A range that changed meanwhile is an error: the run named
/// the address of the earlier one.
fn wire(ctx: &Ctx, lan: &Lan, container: &str) -> Result<()> {
    let hub = match calls::switch(ctx, ASK)? {
        Switch::Running(pid) => pid,
        Switch::Dead | Switch::Absent => {
            switch(ctx)?;
            match calls::switch(ctx, ASK)? {
                Switch::Running(pid) => pid,
                _ => return Err(no_pid(&ctx.paths.lan_container())),
            }
        }
    };
    let [a, b, c, number] = lan.address.octets();
    if Book::load(ctx).range != Ipv4Addr::new(a, b, c, 0) {
        return Err(Error::new(
            Code::Internal,
            "its address range changed during the start",
        ));
    }
    let session = calls::init_pid(ctx, container).ok_or_else(|| no_pid(container))?;
    let hub_ns = container_namespace(ctx, hub)?;
    let session_ns = container_namespace(ctx, session)?;
    let cmd = Cmd::new("podman")
        .args(["unshare", "sh", "-c", NIC, "lan"])
        .args([hub.to_string(), session.to_string()])
        .args([format!("p{number}"), lan.cidr()])
        .args([hub_ns.to_string(), session_ns.to_string()])
        .timeout(WIRE);
    done("podman unshare for lan0", WIRE, ctx.run.run(&cmd))
}

fn no_pid(container: &str) -> Error {
    Error::new(
        Code::Internal,
        format!("podman names no running init process of {container}"),
    )
}

/// The pid namespace of the container init `pid`, as podman named it. One
/// that reads as this process's own is no container's: the pid went to
/// another program meanwhile.
fn container_namespace(ctx: &Ctx, pid: u32) -> Result<u64> {
    let here = ctx.procs.pid_ns(std::process::id());
    match (ctx.procs.pid_ns(pid), here) {
        (ProcRead::Found(of), ProcRead::Found(here)) if of != here => Ok(of),
        _ => Err(Error::new(
            Code::Internal,
            format!("process {pid} is not known to be a container's"),
        )),
    }
}

fn retract(ctx: &Ctx, sid: &Sid, lan: &Lan, container: &str) -> Result<()> {
    // As the user namespace's root: /etc/hosts is podman's.
    let cmd = Cmd::new("podman")
        .args(["exec", "-u", "0", "--", container])
        .args(["sh", "-c", RETRACT, "lan"])
        .args([lan.address.to_string(), ctx.paths.container_name(sid)])
        .args([&lan.host])
        .timeout(WIRE);
    done("podman exec for /etc/hosts", WIRE, ctx.run.run(&cmd))
}

/// The host name of a session on the LAN: `ps-<sandbox>`, so that no
/// sandbox takes the name of `localhost` or of a machine the session
/// reaches. No underscore, and at most the 63 characters of a label.
fn host_name(sid: &Sid) -> String {
    let mut name = format!("ps-{sid}").replace('_', "-");
    name.truncate(63);
    name.trim_end_matches('-').to_owned()
}

fn at(range: Ipv4Addr, number: u8) -> Ipv4Addr {
    let [a, b, c, _] = range.octets();
    Ipv4Addr::new(a, b, c, number)
}

impl Default for Book {
    fn default() -> Book {
        Book {
            range: RANGES[0],
            numbers: BTreeMap::new(),
        }
    }
}

impl Book {
    /// A file that does not read counts as none: the addresses are given
    /// anew, which costs a saved server address.
    fn load(ctx: &Ctx) -> Book {
        match fsx::read_json_strict::<Book>(&ctx.paths.lan_file()) {
            Ok(Some(book)) if RANGES.contains(&book.range) => book,
            Ok(_) => Book::default(),
            Err(e) => {
                log::warn!("the addresses of the session LAN are given anew: {e}");
                Book::default()
            }
        }
    }

    fn save(&self, ctx: &Ctx) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| Error::new(Code::Internal, format!("cannot write the addresses: {e}")))?;
        fsx::write_atomic(&ctx.paths.lan_file(), &bytes)
    }

    /// The number of `sid`: the one it has, else the lowest free one. The
    /// numbers of sandboxes that are gone are free.
    fn number(&mut self, cfg: &Config, sid: &Sid) -> Result<u8> {
        self.numbers.retain(|name, number| {
            NUMBERS.contains(number) && cfg.sandboxes.iter().any(|s| s.name.as_str() == name)
        });
        if let Some(number) = self.numbers.get(sid.as_str()) {
            return Ok(*number);
        }
        let taken: Vec<u8> = self.numbers.values().copied().collect();
        let number = NUMBERS
            .clone()
            .find(|n| !taken.contains(n))
            .ok_or_else(|| Error::new(Code::Internal, "it has no address left"))?;
        self.numbers.insert(sid.to_string(), number);
        Ok(number)
    }
}

/// `kept` while no route claims it, else the first free one of [`RANGES`].
fn free_range(routes: &[(Ipv4Addr, u8)], kept: Ipv4Addr) -> Option<Ipv4Addr> {
    let free = |range: &Ipv4Addr| !routes.iter().any(|(net, bits)| meets(*range, *net, *bits));
    std::iter::once(kept).chain(RANGES).find(free)
}

/// Whether the /24 `range` and the route `net`/`bits` share an address.
fn meets(range: Ipv4Addr, net: Ipv4Addr, bits: u8) -> bool {
    let shift = 32 - u32::from(bits.min(Lan::PREFIX));
    bits >= NETWORK_BITS && range.to_bits() >> shift == net.to_bits() >> shift
}

/// The IPv4 routes of this host in every table: a VPN keeps its own table.
fn routes(ctx: &Ctx) -> Result<Vec<(Ipv4Addr, u8)>> {
    #[derive(Deserialize)]
    struct Row {
        #[serde(default)]
        dst: String,
    }
    let cmd = Cmd::new("ip")
        .args(["-4", "-j", "route", "show", "table", "all"])
        .timeout(ASK);
    let rows: Vec<Row> = calls::decode_list(&cmd, &calls::answer(ctx, &cmd)?)?;
    Ok(rows.iter().filter_map(|r| network(&r.dst)).collect())
}

/// `a.b.c.d/n`, or `a.b.c.d` for one address; None for `default`.
fn network(dst: &str) -> Option<(Ipv4Addr, u8)> {
    let (net, bits) = dst.split_once('/').unwrap_or((dst, "32"));
    Some((net.parse().ok()?, bits.parse().ok().filter(|b| *b <= 32)?))
}
