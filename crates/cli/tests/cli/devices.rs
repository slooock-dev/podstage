//! `device list|right|allow|remove` and the rights of a device let in by an
//! invite or an allow.

use podstage_core::auth::rights::Grant;
use podstage_core::auth::{devices, invite, requests};
use podstage_proto::api::DeviceRight;
use podstage_testkit::covers;

use super::support::{CERT, Cli};

/// A Moonlight device and a signed-in one in the register.
fn two_devices(cli: &Cli) {
    let ctx = cli.ctx();
    devices::add_moonlight(&ctx, "steamdeck", CERT).unwrap();
    let invite = invite::create(&ctx, None, Grant::of(DeviceRight::Play)).unwrap();
    invite::redeem(&ctx, invite.code.as_str(), "tablet").unwrap();
}

/// The row of `device list` for `name`, split into its columns.
pub(super) fn row(list: &str, name: &str) -> Vec<String> {
    list.lines()
        .map(|l| l.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
        .find(|c| c.first().is_some_and(|n| n == name))
        .unwrap_or_else(|| panic!("no row for {name} in {list}"))
}

#[test]
fn test_device_list_names_kind_last_seen_and_sandboxes() {
    covers!("F-DEV-11");
    let cli = Cli::new();
    cli.two();
    assert_eq!(cli.ok(&["device", "list"]).out, "No devices signed in.\n");
    two_devices(&cli);
    let list = cli.ok(&["device", "list"]).out;
    let head: Vec<&str> = list.lines().next().unwrap().split_whitespace().collect();
    assert_eq!(
        head,
        ["NAME", "KIND", "MAY", "LAST-SEEN", "SANDBOXES"],
        "{list}"
    );
    assert_eq!(
        row(&list, "steamdeck"),
        ["steamdeck", "moonlight", "play", "-", "all"]
    );
    assert_eq!(row(&list, "tablet")[1], "web");
}

/// The CLI is the local caller: it lets a device manage, and only when told.
#[test]
fn test_a_new_device_plays_unless_told_to_manage() {
    covers!("F-DEV-13", "F-DEV-15", "F-CLI-12");
    let cli = Cli::new();
    cli.config(
        "schema = 1\n\n[web]\naccess_requests = true\n\n\
         [[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n",
    );
    let ctx = cli.ctx();
    let right = |name: &str| row(&cli.ok(&["device", "list"]).out, name)[2].clone();
    for (n, (args, may, wants)) in [
        // The only sandbox is taken.
        (
            vec!["web", "invite"],
            "may play; it opens: stream-a.",
            "play",
        ),
        (
            vec!["web", "invite", "--manage"],
            "may play and manage; it opens: all.",
            "manage",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let out = cli.ok(&args).out;
        assert!(
            out.contains(&format!("The new device {may}\n")),
            "{args:?}: {out}"
        );
        let code = out.split_whitespace().nth(2).unwrap();
        let name = format!("tablet{n}");
        invite::redeem(&ctx, code, &name).unwrap();
        assert_eq!(right(&name), wants, "{args:?}");
    }
    for (n, (more, wants)) in [(None, "play"), (Some("--manage"), "manage")]
        .into_iter()
        .enumerate()
    {
        let name = format!("phone{n}");
        let ticket = requests::ask(&ctx, &name, &format!("192.0.2.1{n}")).unwrap();
        let mut args = vec!["web", "allow", ticket.id.as_str()];
        args.extend(more);
        cli.ok(&args);
        requests::poll(&ctx, &ticket.id, ticket.poll.as_str()).unwrap();
        assert_eq!(right(&name), wants, "{args:?}");
    }
}

/// With several sandboxes a new device gets none unsaid: the command names
/// them and does nothing.
#[test]
fn test_a_new_device_gets_the_sandboxes_named() {
    covers!("F-DEV-18", "F-CLI-12");
    let cli = Cli::new();
    cli.config(
        "schema = 1\n\n[web]\naccess_requests = true\n\n\
         [[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\n\
         [[sandbox]]\nname = \"stream-b\"\nport_base = 48289\n",
    );
    let ctx = cli.ctx();
    let ticket = requests::ask(&ctx, "phone", "192.0.2.10").unwrap();
    let allow = ["web", "allow", ticket.id.as_str()];
    for args in [&["web", "invite"][..], &allow] {
        let ran = cli.run(args);
        assert_eq!(ran.code, 2, "{ran:?}");
        for part in [
            "--sandbox stream-a",
            "--sandbox stream-b",
            "--all-sandboxes",
        ] {
            assert!(ran.err.contains(part), "{part}: {ran:?}");
        }
        // A list beside manage would limit nothing.
        let both = cli.run(&[args, &["--manage", "--sandbox", "stream-a"]].concat());
        assert_eq!(both.code, 2, "{both:?}");
        let unknown = cli.run(&[args, &["--sandbox", "stream-c"]].concat());
        assert_eq!(unknown.code, 2, "{unknown:?}");
    }
    assert_eq!(requests::pending(&ctx).len(), 1);
    let opens = |name: &str| row(&cli.ok(&["device", "list"]).out, name)[4].clone();

    let two = ["--sandbox", "stream-a", "--sandbox", "stream-b"];
    let out = cli.ok(&[&["web", "invite"], &two[..]].concat()).out;
    assert!(out.contains("it opens: stream-a,stream-b.\n"), "{out}");
    invite::redeem(&ctx, out.split_whitespace().nth(2).unwrap(), "tablet").unwrap();
    assert_eq!(opens("tablet"), "stream-a,stream-b");
    let out = cli
        .ok(&[&allow, &["--sandbox", "stream-b"][..]].concat())
        .out;
    assert!(out.ends_with(": may play; it opens: stream-b.\n"), "{out}");
    requests::poll(&ctx, &ticket.id, ticket.poll.as_str()).unwrap();
    assert_eq!(opens("phone"), "stream-b");
}

#[test]
fn test_device_right_lets_a_device_manage_and_takes_it_back() {
    covers!("F-DEV-13", "F-DEV-15");
    let cli = Cli::new();
    cli.two();
    two_devices(&cli);
    let right = |name: &str| row(&cli.ok(&["device", "list"]).out, name)[2].clone();
    let out = cli.ok(&["device", "right", "tablet", "manage"]).out;
    assert_eq!(out, "'tablet' may play and manage.\n");
    assert_eq!(right("tablet"), "manage");
    let out = cli.ok(&["device", "right", "tablet", "play"]).out;
    assert_eq!(out, "'tablet' may play.\n");
    assert_eq!(right("tablet"), "play");
    // A Moonlight has no way to manage.
    let no = cli.run(&["device", "right", "steamdeck", "manage"]);
    assert_eq!(no.code, 1, "{no:?}");
    assert_eq!(right("steamdeck"), "play");
    let no = cli.run(&["device", "right", "tablet", "all"]);
    assert_eq!(no.code, 2, "{no:?}");
}

#[test]
fn test_device_allow_sets_all_or_a_list() {
    covers!("F-DEV-11");
    let cli = Cli::new();
    cli.two();
    two_devices(&cli);
    cli.ok(&["device", "allow", "steamdeck", "--sandbox", "stream-b"]);
    let list = cli.ok(&["device", "list"]).out;
    assert_eq!(row(&list, "steamdeck")[4], "stream-b", "{list}");
    // One value per flag, repeated; the flags and the name in either order.
    for args in [
        &[
            "steamdeck",
            "--sandbox",
            "stream-a",
            "--sandbox",
            "stream-b",
        ][..],
        &[
            "--sandbox",
            "stream-a",
            "--sandbox",
            "stream-b",
            "steamdeck",
        ],
    ] {
        cli.ok(&["device", "allow", "steamdeck", "--all"]);
        cli.ok(&[&["device", "allow"], args].concat());
        let list = cli.ok(&["device", "list"]).out;
        assert_eq!(row(&list, "steamdeck")[4], "stream-a,stream-b", "{args:?}");
    }
    cli.ok(&["device", "allow", "--sandbox", "stream-b", "steamdeck"]);
    let list = cli.ok(&["device", "list"]).out;
    assert_eq!(row(&list, "steamdeck")[4], "stream-b", "{list}");
    let help = cli.ok(&["device", "allow", "--help"]).out;
    assert!(
        help.contains("<--all|--sandbox <SANDBOX>> <NAME>"),
        "{help}"
    );
    cli.ok(&["device", "allow", "steamdeck", "--all"]);
    assert_eq!(row(&cli.ok(&["device", "list"]).out, "steamdeck")[4], "all");
    let unknown = cli.run(&["device", "allow", "podstage", "--all"]);
    assert_eq!(unknown.code, 1, "{unknown:?}");
    assert!(unknown.err.contains("not_found"), "{unknown:?}");
    for args in [
        &["device", "allow", "steamdeck"][..],
        &[
            "device",
            "allow",
            "steamdeck",
            "--all",
            "--sandbox",
            "stream-a",
        ],
    ] {
        assert_eq!(cli.run(args).code, 2, "{args:?}");
    }
}

#[test]
fn test_device_allow_unknown_sandbox_exits_2() {
    covers!("F-DEV-11");
    let cli = Cli::new();
    cli.two();
    two_devices(&cli);
    let ran = cli.run(&[
        "device",
        "allow",
        "steamdeck",
        "--sandbox",
        "stream-a",
        "--sandbox",
        "stream-c",
    ]);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(ran.err.contains("stream-c"), "{ran:?}");
    // Nothing was written.
    assert_eq!(row(&cli.ok(&["device", "list"]).out, "steamdeck")[4], "all");
}

#[test]
fn test_device_remove_and_web_revoke_are_one_action() {
    covers!("F-DEV-11", "F-CLI-12");
    let cli = Cli::new();
    two_devices(&cli);
    let ran = cli.ok(&["device", "remove", "steamdeck"]);
    assert!(ran.out.contains("steamdeck"), "{ran:?}");
    cli.ok(&["web", "revoke", "tablet"]);
    assert_eq!(cli.ok(&["web", "devices"]).out, "No devices signed in.\n");
    let gone = cli.run(&["device", "remove", "steamdeck"]);
    assert_eq!(gone.code, 1, "{gone:?}");
    assert!(gone.err.contains("not_found"), "{gone:?}");
}

#[test]
fn test_web_allow_is_refused_while_requests_are_off() {
    covers!("F-CLI-13", "T-CLI-08");
    let cli = Cli::new();
    assert_eq!(
        cli.ok(&["web", "requests"]).out,
        "No device is asking for access.\n"
    );
    let missing = cli.run(&["web", "deny", "0000"]);
    assert_eq!(missing.code, 1, "{missing:?}");
    cli.config("schema = 1\n\n[web]\naccess_requests = false\n");
    let refused = cli.run(&["web", "allow", "0000", "--all-sandboxes"]);
    assert_eq!(refused.code, 1, "{refused:?}");
    assert!(refused.err.contains("requests_off"), "{refused:?}");
}
