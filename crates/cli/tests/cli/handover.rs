//! `web take-over` between two running services, and the question of another
//! podstage in `web requests` and `web allow`.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::process::{Child, Stdio};

use podstage_client::{Client, Transport};
use podstage_core::ops::devices::{self, Ask};
use podstage_core::run::Caller;
use podstage_proto::api::{DeviceRight, Empty, Handover, HandoverState, ROUTES};
use podstage_service::{Running, ServeOpts};
use podstage_testkit::{World, covers, wait};

use super::support::{Cli, Ran};

fn opts() -> ServeOpts {
    ServeOpts {
        tcp: Some(SocketAddr::from(([127, 0, 0, 1], 0))),
        ..ServeOpts::default()
    }
}

/// The podstage that has the devices.
struct Old {
    world: World,
    svc: Running,
}

impl Old {
    fn new(devices: &[(&str, DeviceRight)]) -> Old {
        let world = World::new();
        world.config("schema = 1\n\n[host]\nname = \"den\"\n\n[web]\nlan = true\n");
        world.run().podman();
        let ip = ["-4", "-o", "addr", "show", "scope", "global"];
        world.run().on("ip", ip).ok("");
        let ctx = world.ctx();
        for (name, right) in devices {
            let ask = Ask {
                right: Some(*right),
                sandboxes: None,
            };
            let invite = devices::invite(&ctx, Caller::Local, false, ask).unwrap();
            devices::pair(&ctx, invite.code.as_str(), name).unwrap();
        }
        let svc = podstage_service::start(world.ctx(), opts()).unwrap();
        Old { world, svc }
    }

    fn address(&self) -> String {
        self.svc.tcp_addr().unwrap().to_string()
    }

    /// The id of the request that waits here, once it does.
    fn asked(&self) -> String {
        wait::until_some("the request at the old host", || {
            let list = devices::requests(&self.world.ctx(), Caller::Local).unwrap();
            list.requests.first().map(|r| r.id.clone())
        })
    }
}

/// `web take-over` with `args`, still running.
fn take_over(cli: &Cli, args: &[&str]) -> Child {
    let all: Vec<&str> = ["web", "take-over"].iter().chain(args).copied().collect();
    cli.command(&all)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// `web take-over` with `args` on a terminal.
struct Terminal {
    child: Child,
    screen: File,
    seen: String,
}

impl Terminal {
    fn take_over(cli: &Cli, args: &[&str]) -> Terminal {
        use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
        let screen = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        grantpt(&screen).unwrap();
        unlockpt(&screen).unwrap();
        let path = ptsname(&screen, Vec::new()).unwrap();
        let no_ctty = rustix::fs::OFlags::NOCTTY.bits() as i32;
        let end = || {
            let mut open = OpenOptions::new();
            open.read(true).write(true).custom_flags(no_ctty);
            open.open(path.to_str().unwrap()).unwrap()
        };
        let all: Vec<&str> = ["web", "take-over"].iter().chain(args).copied().collect();
        let mut command = cli.command(&all);
        command.stdin(end()).stdout(end()).stderr(end());
        Terminal {
            child: command.spawn().unwrap(),
            screen: screen.into(),
            seen: String::new(),
        }
    }

    /// Reads on until `text` is on the screen, or the command ended.
    fn until(&mut self, text: &str) -> &str {
        let mut buf = [0; 1024];
        while !self.seen.contains(text) {
            // Its last end closed: EIO.
            match self.screen.read(&mut buf) {
                Ok(n) if n > 0 => self.seen += &String::from_utf8_lossy(&buf[..n]),
                _ => break,
            }
        }
        &self.seen
    }

    fn types(&mut self, text: &str) {
        self.screen.write_all(text.as_bytes()).unwrap();
    }

    /// The exit status and all it wrote.
    fn ended(mut self) -> (Option<i32>, String) {
        self.until("\0");
        (self.child.wait().unwrap().code(), self.seen)
    }
}

/// The handover the service of `cli` holds.
fn flow(cli: &Cli) -> HandoverState {
    let client = Client::new(Transport::unix(cli.ctx().paths.api_socket()));
    let read = ROUTES.iter().find(|r| r.id == "devices.handover").unwrap();
    client.call::<_, Handover>(read, &Empty {}).unwrap().state
}

/// Whether each open invite at `cli` is for a device that will manage.
fn managing(cli: &Cli) -> Vec<bool> {
    let file = cli
        .ctx()
        .paths
        .state_dir()
        .join("web/handover_invites.json");
    let text = std::fs::read_to_string(file).unwrap();
    let kept: serde_json::Value = serde_json::from_str(&text).unwrap();
    let entries = kept["entries"].as_array().unwrap();
    entries.iter().map(|e| e["right"] == "manage").collect()
}

fn interrupt(child: &Child) {
    let pid = i32::try_from(child.id()).unwrap();
    let pid = rustix::process::Pid::from_raw(pid).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::INT).unwrap();
}

fn ended(child: Child) -> Ran {
    Ran::from(child.wait_with_output().unwrap())
}

#[test]
fn test_take_over_brings_the_devices_of_another_podstage() {
    covers!("F-HND-09");
    let old = Old::new(&[
        ("laptop", DeviceRight::Manage),
        ("tablet", DeviceRight::Play),
    ]);
    let cli = Cli::new();
    cli.two();
    let new = podstage_service::start(cli.ctx(), opts()).unwrap();
    let address = old.address();
    let child = take_over(&cli, &[&address, "--sandbox", "stream-a", "--yes"]);
    let id = old.asked();
    podstage_core::ops::handover::hand_over(&old.world.ctx(), &Caller::Local, &id).unwrap();
    let ran = ended(child);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.out.contains("Allow it on den"), "{ran:?}");
    assert!(ran.out.contains("Both ends show "), "{ran:?}");
    for line in [
        "  laptop  may play; it opens: stream-a\n",
        "  tablet  may play; it opens: stream-a\n",
        "manage den manage this PC too, add --manage: laptop\n",
    ] {
        assert!(ran.out.contains(line), "{line}: {ran:?}");
    }
    assert_eq!(managing(&cli), [false, false]);

    old.world.advance(std::time::Duration::from_secs(30));
    let args = [&address, "--sandbox", "stream-a", "--manage", "--yes"];
    let child = take_over(&cli, &args);
    let id = old.asked();
    podstage_core::ops::handover::hand_over(&old.world.ctx(), &Caller::Local, &id).unwrap();
    let ran = ended(child);
    assert_eq!(ran.code, 0, "{ran:?}");
    for line in [
        "  laptop  may play and manage; it opens: all\n",
        "  tablet  may play; it opens: stream-a\n",
    ] {
        assert!(ran.out.contains(line), "{line}: {ran:?}");
    }
    assert!(!ran.out.contains("add --manage"), "{ran:?}");
    assert_eq!(managing(&cli), [true, false]);
    new.stop().unwrap();
}

/// The other side may be anybody's podstage, which allows its own question.
/// Nothing is made for it before the person says that the list is theirs.
#[test]
fn test_take_over_asks_before_it_takes() {
    covers!("F-HND-09");
    let old = Old::new(&[
        ("laptop", DeviceRight::Manage),
        ("tablet", DeviceRight::Play),
    ]);
    let cli = Cli::new();
    cli.two();
    let new = podstage_service::start(cli.ctx(), opts()).unwrap();
    let address = old.address();
    let open = || podstage_core::ops::handover::open(&cli.ctx());
    let asks = || {
        let mut terminal = Terminal::take_over(&cli, &[&address, "--sandbox", "stream-a"]);
        let id = old.asked();
        podstage_core::ops::handover::hand_over(&old.world.ctx(), &Caller::Local, &id).unwrap();
        let seen = terminal.until("[y/N]").to_owned();
        let question = format!("Did you just allow this on den ({address})? [y/N]");
        assert!(seen.contains(&question), "{seen}");
        for line in ["  laptop  may play;", "  tablet  may play;"] {
            let at = seen.find(line).unwrap_or_else(|| panic!("{line}: {seen}"));
            assert!(at < seen.find(&question).unwrap(), "{seen}");
        }
        assert_eq!(open(), 0, "no code before the answer");
        terminal
    };
    // Enter alone is a no, and so is anything but a yes.
    for no in ["\n", "n\n", "what\n"] {
        let mut terminal = asks();
        terminal.types(no);
        let (code, seen) = terminal.ended();
        assert_eq!(code, Some(1), "{seen}");
        assert!(seen.contains("Nothing was taken over."), "{seen}");
        assert_eq!((open(), flow(&cli)), (0, HandoverState::None));
        old.world.advance(std::time::Duration::from_secs(30));
    }
    // Ctrl+C at the question.
    let terminal = asks();
    interrupt(&terminal.child);
    let (code, seen) = terminal.ended();
    assert_eq!(code, Some(130), "{seen}");
    assert!(seen.contains("Withdrawn."), "{seen}");
    assert_eq!((open(), flow(&cli)), (0, HandoverState::None));
    old.world.advance(std::time::Duration::from_secs(30));

    let mut terminal = asks();
    terminal.types("y\n");
    let (code, seen) = terminal.ended();
    assert_eq!(code, Some(0), "{seen}");
    assert_eq!(open(), 2);
    new.stop().unwrap();
}

/// Nobody there to say yes: nothing is asked of the other side either. A
/// script says it with `--yes` and names the PC, as the search finds whatever
/// announces itself.
#[test]
fn test_take_over_without_a_terminal_needs_yes_and_an_address() {
    covers!("F-HND-09");
    let old = Old::new(&[("laptop", DeviceRight::Manage)]);
    let cli = Cli::new();
    cli.two();
    let new = podstage_service::start(cli.ctx(), opts()).unwrap();
    for (args, says) in [
        (vec![old.address()], "--yes"),
        (vec!["--yes".to_owned()], "name its address"),
    ] {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let ran = ended(take_over(&cli, &args));
        assert_eq!(ran.code, 2, "{ran:?}");
        assert!(ran.err.contains(says), "{ran:?}");
        assert_eq!(flow(&cli), HandoverState::None);
    }
    let asked = devices::requests(&old.world.ctx(), Caller::Local).unwrap();
    assert!(asked.requests.is_empty());
    new.stop().unwrap();
}

#[test]
fn test_take_over_says_why_it_ends() {
    covers!("F-HND-09");
    let cli = Cli::new();
    cli.two();
    let old = Old::new(&[]);
    let address = old.address();
    let ran = cli.run(&["web", "take-over", &address, "--yes"]);
    assert_eq!(ran.code, 1);
    assert!(ran.err.contains("not running"), "{ran:?}");
    let ran = cli.run(&["web", "take-over", &address, "--sandbox", "no-such"]);
    assert_eq!(ran.code, 2, "{ran:?}");

    let new = podstage_service::start(cli.ctx(), opts()).unwrap();
    // No avahi and nobody on the network: it asks for the address.
    let (code, seen) = Terminal::take_over(&cli, &[]).ended();
    assert_eq!(code, Some(2));
    assert!(seen.contains("web take-over ADDRESS"), "{seen}");

    let child = take_over(&cli, &[&address, "--yes"]);
    let id = old.asked();
    devices::deny(&old.world.ctx(), Caller::Local, &id).unwrap();
    let ran = ended(child);
    assert_eq!(ran.code, 1);
    assert!(ran.err.contains("den denied it"), "{ran:?}");
    assert_eq!(podstage_core::ops::handover::open(&cli.ctx()), 0);
    new.stop().unwrap();
}

/// Ctrl+C takes the request back at the other host.
#[test]
fn test_an_interrupted_take_over_withdraws_its_request() {
    covers!("F-HND-09");
    let cli = Cli::new();
    cli.two();
    let old = Old::new(&[]);
    let new = podstage_service::start(cli.ctx(), opts()).unwrap();
    let child = take_over(&cli, &[&old.address(), "--yes"]);
    old.asked();
    interrupt(&child);
    let ran = ended(child);
    assert_eq!(ran.code, 130, "{ran:?}");
    assert!(ran.out.contains("Withdrawn."), "{ran:?}");
    let left = devices::requests(&old.world.ctx(), Caller::Local).unwrap();
    assert!(left.requests.is_empty());
    new.stop().unwrap();
}

#[test]
fn test_web_allow_hands_the_devices_over_and_grants_nothing() {
    covers!("F-HND-02", "F-HND-09");
    let cli = Cli::new();
    cli.config(
        "schema = 1\n\n[web]\naccess_requests = true\n\n\
         [[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n",
    );
    let ctx = cli.ctx();
    let ticket = podstage_core::ops::handover::ask(&ctx, "desk", "192.0.2.60").unwrap();
    let list = cli.ok(&["web", "requests"]).out;
    assert!(list.contains("another podstage"), "{list}");
    assert!(list.contains(&format!("check {}", ticket.check)), "{list}");
    let ran = cli.run(&["web", "allow", &ticket.id, "--manage"]);
    assert_eq!(ran.code, 2, "{ran:?}");
    let ran = cli.ok(&["web", "allow", &ticket.id]);
    assert!(ran.out.contains("names of the devices"), "{ran:?}");
    let picked = devices::poll(&ctx, &ticket.id, ticket.poll.as_str()).unwrap();
    assert!(
        matches!(
            picked,
            podstage_core::auth::requests::AccessState::HandedOver { .. }
        ),
        "{picked:?}"
    );
    assert_eq!(cli.ok(&["web", "devices"]).out, "No devices signed in.\n");
}
