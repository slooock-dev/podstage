//! The Steam processes of the desktop and of sandbox HOMEs, on a fake
//! process table; nothing reads this machine's processes.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use podstage_core::run::Ctx;
use podstage_core::steam::Fact;
use podstage_core::steam::procs;
use podstage_testkit::{Facet, FakeProcs, ProcBuilder, covers, put};

use crate::steam_fixture::{Fixture, ID_A, ID_B, loginusers, user};

const WEB: &[u8] = b"/opt/steam/ubuntu12_64/steamwebhelper";
const DESKTOP_HOME: &[u8] = b"/srv/desktop-user";
/// A pid namespace other than the host's.
const CONTAINER_NS: u64 = 4_026_532_900;

/// Two configured sandbox HOMEs under the fixture, both existing.
fn sandboxes(fx: &Fixture) -> (PathBuf, PathBuf) {
    let (a, b) = (
        fx.root().join("homes/stream-a"),
        fx.root().join("homes/stream-b"),
    );
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    (a, b)
}

fn arg(path: &Path, tail: &str) -> Vec<u8> {
    let mut out = b"--log-file=".to_vec();
    out.extend_from_slice(path.as_os_str().as_encoded_bytes());
    out.extend_from_slice(tail.as_bytes());
    out
}

fn bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_encoded_bytes()
}

/// A process table filled by `fill`.
fn table(fill: impl FnOnce(&FakeProcs)) -> Arc<FakeProcs> {
    Arc::new(FakeProcs::of(fill))
}

/// A table of one process that runs `argv`, with what `set` adds.
fn one(
    pid: u32,
    argv: &[&[u8]],
    set: impl FnOnce(ProcBuilder<'_>) -> ProcBuilder<'_>,
) -> Arc<FakeProcs> {
    table(|t| {
        set(t.add_argv(pid, argv));
    })
}

/// The desktop's webhelper.
fn add_desktop(t: &FakeProcs, pid: u32) -> ProcBuilder<'_> {
    t.add_argv(pid, &[WEB, b"--lang=en_US"]).home(DESKTOP_HOME)
}

/// A table of the desktop's webhelper alone.
fn desktop(pid: u32) -> Arc<FakeProcs> {
    table(|t| {
        add_desktop(t, pid);
    })
}

fn none() -> Arc<FakeProcs> {
    table(|_| ())
}

/// A system context over the table `procs`.
fn ctx(fx: &Fixture, procs: &Arc<FakeProcs>) -> Ctx {
    Ctx {
        procs: procs.clone(),
        ..fx.ctx()
    }
}

fn running(fx: &Fixture, procs: &Arc<FakeProcs>, homes: &[PathBuf]) -> Fact {
    procs::desktop_steam_running(&ctx(fx, procs), homes)
}

fn open(fx: &Fixture, procs: &Arc<FakeProcs>, home: &Path) -> Fact {
    procs::sandbox_steam_open(&ctx(fx, procs), home)
}

#[test]
fn test_webhelper_of_any_sandbox_is_not_desktop_steam() {
    covers!("R-SBX-13", "F-PRV-11");
    let fx = Fixture::new();
    let (a, b) = sandboxes(&fx);
    let homes = vec![a.clone(), b.clone()];
    let named_a = arg(&a, "/.local/share/Steam/logs/webhelper.txt");
    let named_b = arg(&b, "/.local/share/Steam/logs/webhelper.txt");

    assert_eq!(running(&fx, &none(), &homes), Fact::No);
    // The webhelper of either configured sandbox is not desktop Steam, not
    // only the one being started.
    assert_eq!(
        running(&fx, &one(10, &[WEB, &named_a], |p| p), &homes),
        Fact::No
    );
    assert_eq!(
        running(&fx, &one(10, &[WEB, &named_b], |p| p), &homes),
        Fact::No
    );
    // A webhelper that names no sandbox is the desktop's.
    assert_eq!(
        running(
            &fx,
            &table(|t| {
                t.add_argv(10, &[WEB, &named_a]);
                add_desktop(t, 11);
            }),
            &homes
        ),
        Fact::Yes
    );
    // A HOME that is only a prefix of the sandbox name is another folder.
    let sibling = fx.root().join("homes/stream-ab");
    let near = one(12, &[WEB, &arg(&sibling, "/x")], |p| p.home(DESKTOP_HOME));
    assert_eq!(running(&fx, &near, &homes), Fact::Yes);
    // The environment names the sandbox when the command line does not;
    // so does a HOME below it.
    let by_env = one(13, &[WEB], |p| p.home(bytes(&a)));
    assert_eq!(running(&fx, &by_env, &homes), Fact::No);
    let mut below = bytes(&a).to_vec();
    below.extend_from_slice(b"/.local/share");
    assert_eq!(
        running(&fx, &one(13, &[WEB], |p| p.home(&below)), &homes),
        Fact::No
    );
    // A relative HOME in the environment names nothing, as a relative path
    // in a command line.
    let relative = one(13, &[WEB, b"--x=homes/stream-a/y"], |p| {
        p.home(b"homes/stream-a")
    });
    assert_eq!(running(&fx, &relative, &homes), Fact::Yes);
    assert_eq!(running(&fx, &desktop(14), &[]), Fact::Yes);

    // Command lines are bytes: a name that is no UTF-8 neither hides the
    // process nor breaks the match.
    let raw = vec![0xff, 0xfe, b'/', b's'];
    assert_eq!(
        running(&fx, &one(16, &[WEB, &raw], |p| p), &homes),
        Fact::Yes
    );
    let mut raw_named = raw.clone();
    raw_named.extend_from_slice(&arg(&a, "/log"));
    assert_eq!(
        running(&fx, &one(16, &[WEB, &raw_named], |p| p), &homes),
        Fact::No
    );
}

#[test]
fn test_helper_is_found_by_its_name_not_only_by_its_command_line() {
    covers!("R-SBX-13");
    let fx = Fixture::new();
    let (a, _) = sandboxes(&fx);
    let homes = vec![a.clone()];
    // A Chromium helper rewrites its command line into one string with one
    // NUL: argument 0 is the whole line, its name stays.
    let joined = b"steamwebhelper: renderer --type=renderer --lang=en_US".to_vec();
    let renamed = one(20, &[&joined], |p| {
        p.name(b"steamwebhelper").home(DESKTOP_HOME)
    });
    assert_eq!(running(&fx, &renamed, &homes), Fact::Yes);
    // The same joined line naming a sandbox HOME followed by a blank, a
    // slash or its end belongs to the sandbox.
    for tail in [" --x", "/log", ""] {
        let mut line = b"steamwebhelper: --log-file=".to_vec();
        line.extend_from_slice(bytes(&a));
        line.extend_from_slice(tail.as_bytes());
        let p = one(21, &[&line], |p| {
            p.name(b"steamwebhelper").home(DESKTOP_HOME)
        });
        assert_eq!(running(&fx, &p, &homes), Fact::No, "{tail:?}");
        assert_eq!(open(&fx, &p, &a), Fact::Yes, "{tail:?}");
    }
    let mut line = b"steamwebhelper: ".to_vec();
    line.extend_from_slice(bytes(&a));
    line.extend_from_slice(b"x --y");
    let p = one(21, &[&line], |p| {
        p.name(b"steamwebhelper").home(DESKTOP_HOME)
    });
    assert_eq!(running(&fx, &p, &homes), Fact::Yes);
    // A shell with the word in its arguments is none; so is the client.
    let editor_and_client = table(|t| {
        t.add_argv(22, &[b"vim", b"steamwebhelper"]);
        t.add_argv(23, &[b"/opt/steam/ubuntu12_32/steam"]);
    });
    assert_eq!(running(&fx, &editor_and_client, &homes), Fact::No);
    // By argument 0 alone (a name that could not be read) also counts.
    let by_arg = one(24, &[WEB], |p| p.home(DESKTOP_HOME).unreadable(Facet::Stat));
    assert_eq!(running(&fx, &by_arg, &homes), Fact::Yes);
}

#[test]
fn test_sandbox_home_through_a_symlink_still_matches() {
    covers!("R-SBX-13");
    let fx = Fixture::new();
    let (real, _) = sandboxes(&fx);
    let link = fx.root().join("link-to-stream-a");
    symlink(&real, &link).unwrap();
    // Configured by the link, the process names the resolved path or the
    // link: the HOME is compared as configured and as resolved once.
    let by_real = one(10, &[WEB, &arg(&real, "/x")], |p| p);
    assert_eq!(
        running(&fx, &by_real, std::slice::from_ref(&link)),
        Fact::No
    );
    let by_link = one(10, &[WEB, &arg(&link, "/x")], |p| p);
    assert_eq!(
        running(&fx, &by_link, std::slice::from_ref(&link)),
        Fact::No
    );
    let env_real = one(10, &[WEB], |p| p.home(bytes(&real)));
    assert_eq!(open(&fx, &env_real, &link), Fact::Yes);
}

#[test]
fn test_container_steam_is_neither_desktop_nor_sandbox_steam() {
    covers!("R-SBX-13", "T-SES-04");
    let fx = Fixture::new();
    let (a, _) = sandboxes(&fx);
    let homes = vec![a.clone()];
    // A session container's Steam shows in the host's /proc with the
    // container HOME.
    let by_arg_and_env = table(|t| {
        t.add_argv(20, &[WEB, b"--log-file=/home/player/.steam/log"]);
        t.add_argv(21, &[WEB]).home(b"/home/player");
    });
    assert_eq!(running(&fx, &by_arg_and_env, &homes), Fact::No);
    assert_eq!(open(&fx, &by_arg_and_env, &a), Fact::No);
    // A pid namespace of its own does not make a helper a container's: a
    // Flatpak Steam is the desktop's.
    let flatpak = table(|t| {
        add_desktop(t, 22).ns(CONTAINER_NS);
    });
    assert_eq!(running(&fx, &flatpak, &homes), Fact::Yes);
    let unreadable_ns = table(|t| {
        add_desktop(t, 23).unreadable(Facet::PidNs);
    });
    assert_eq!(running(&fx, &unreadable_ns, &homes), Fact::Yes);
}

#[test]
fn test_another_users_steam_is_neither_desktop_nor_sandbox_steam() {
    covers!("R-SBX-13");
    let fx = Fixture::new();
    let (a, _) = sandboxes(&fx);
    let homes = vec![a.clone()];
    // Another user's helper: its environment cannot be read, which must
    // not make either fact uncertain.
    let theirs = one(30, &[WEB], |p| {
        p.uid(2000)
            .unreadable(Facet::Environ)
            .unreadable(Facet::PidNs)
    });
    assert_eq!(running(&fx, &theirs, &homes), Fact::No);
    assert_eq!(open(&fx, &theirs, &a), Fact::No);
    // Our own helper with an unreadable environment stays unknown.
    let ours = one(31, &[WEB], |p| p.unreadable(Facet::Environ));
    assert_eq!(running(&fx, &ours, &homes), Fact::Unknown);
    assert_eq!(open(&fx, &ours, &a), Fact::Unknown);
    // A process whose owner cannot be read may be ours.
    let blind = one(32, &[WEB], |p| p.unreadable(Facet::Uid));
    assert_eq!(running(&fx, &blind, &homes), Fact::Unknown);
}

#[test]
fn test_unreadable_process_is_unknown_not_no() {
    covers!("R-SBX-13");
    let fx = Fixture::new();
    let (a, _) = sandboxes(&fx);
    let homes = vec![a.clone()];

    // A process that is gone, in any field, was never there.
    let gone_in_parts = table(|t| {
        t.add_argv(31, &[WEB]).gone(Facet::Cmdline);
        t.add_argv(32, &[WEB]).gone(Facet::Environ);
        t.add_argv(33, &[WEB]).gone(Facet::Uid);
        t.add_argv(34, &[WEB]).gone(Facet::Stat);
    });
    assert_eq!(running(&fx, &gone_in_parts, &homes), Fact::No);
    // A command line that cannot be read could be a webhelper's.
    let blind = one(31, &[], |p| p.unreadable(Facet::Cmdline));
    assert_eq!(running(&fx, &blind, &homes), Fact::Unknown);
    assert_eq!(open(&fx, &blind, &a), Fact::Unknown);
    // A webhelper without a readable environment and without a sandbox on
    // its command line may be a sandbox's or the desktop's.
    let unreadable_env = one(32, &[WEB], |p| p.unreadable(Facet::Environ));
    assert_eq!(running(&fx, &unreadable_env, &homes), Fact::Unknown);
    // With the sandbox on its command line the environment is not needed.
    let named = one(35, &[WEB, &arg(&a, "/x")], |p| p.unreadable(Facet::Environ));
    assert_eq!(open(&fx, &named, &a), Fact::Yes);
    assert_eq!(running(&fx, &named, &homes), Fact::No);
    // A sure answer beats an unsure one.
    let blind_and_desktop = table(|t| {
        t.add_argv(31, &[]).unreadable(Facet::Cmdline);
        add_desktop(t, 30);
    });
    assert_eq!(running(&fx, &blind_and_desktop, &homes), Fact::Yes);
    // A listing that fails is not an empty one.
    let c = ctx(&fx, &table(|t| t.fail_listing(true)));
    assert_eq!(procs::desktop_steam_running(&c, &homes), Fact::Unknown);
    assert_eq!(procs::sandbox_steam_open(&c, &a), Fact::Unknown);
    assert_eq!(procs::desktop_account(&c, &homes), None);
}

#[test]
fn test_sandbox_steam_open() {
    covers!("R-SBX-13");
    let fx = Fixture::new();
    let (a, b) = sandboxes(&fx);
    let of_a = one(40, &[WEB, &arg(&a, "/x")], |p| p);
    assert_eq!(open(&fx, &none(), &a), Fact::No);
    assert_eq!(open(&fx, &of_a, &a), Fact::Yes);
    // Another sandbox's or the desktop's Steam does not hold this HOME.
    assert_eq!(open(&fx, &of_a, &b), Fact::No);
    assert_eq!(open(&fx, &desktop(41), &a), Fact::No);
    // The Steam client of the HOME counts as well as its webhelper.
    let client = one(42, &[b"/opt/steam/ubuntu12_32/steam"], |p| {
        p.home(bytes(&a))
    });
    assert_eq!(open(&fx, &client, &a), Fact::Yes);
    // A HOME that is a prefix of the other's name is a different HOME.
    let sibling = fx.root().join("homes/stream-ab");
    let of_sibling = one(43, &[WEB, &arg(&sibling, "/x")], |p| p.home(DESKTOP_HOME));
    assert_eq!(open(&fx, &of_sibling, &a), Fact::No);
    // A HOME that cannot be told from other folders is no answer.
    for odd in ["", "/", "//", "relative/home"] {
        assert_eq!(
            open(&fx, &desktop(44), Path::new(odd)),
            Fact::Unknown,
            "{odd:?}"
        );
    }
    // And a configured one like it never hides the desktop's Steam.
    let odd = vec![PathBuf::from("/"), PathBuf::new(), PathBuf::from("rel")];
    assert_eq!(running(&fx, &desktop(45), &odd), Fact::Yes);
}

#[test]
fn test_desktop_account() {
    covers!("R-SBX-13", "F-PRV-11");
    let fx = Fixture::new();
    let (a, _) = sandboxes(&fx);
    let homes = vec![a];
    let steam = fx.steam();
    put(
        steam.join("config/loginusers.vdf"),
        loginusers(&[
            user(ID_A, "alice_example", false),
            user(ID_B, "bob_example", true),
        ]),
    );
    let c = ctx(&fx, &none());
    // Desktop Steam does not run: no account to name.
    assert_eq!(procs::desktop_account(&c, &homes), None);
    // It runs: its most recent account.
    let c = ctx(&fx, &desktop(50));
    let got = procs::desktop_account(&c, &homes).unwrap();
    assert_eq!(got.name, "bob_example");
    // Two accounts and none most recent: no guess.
    put(
        steam.join("config/loginusers.vdf"),
        loginusers(&[
            user(ID_A, "alice_example", false),
            user(ID_B, "bob_example", false),
        ]),
    );
    assert_eq!(procs::desktop_account(&c, &homes), None);
}

#[test]
fn test_home_with_a_blank_matches_in_both_command_line_forms() {
    covers!("R-SBX-13");
    let fx = Fixture::new();
    let spaced = fx.root().join("homes/stream c");
    fs::create_dir_all(&spaced).unwrap();
    let homes = vec![spaced.clone()];
    // NUL-separated: the blank belongs to the path.
    let multi = one(60, &[WEB, &arg(&spaced, "/logs/web.txt")], |p| {
        p.home(DESKTOP_HOME)
    });
    assert_eq!(running(&fx, &multi, &homes), Fact::No);
    assert_eq!(open(&fx, &multi, &spaced), Fact::Yes);
    // Joined into one string: paths are told apart by blanks as well.
    let mut line = b"steamwebhelper --log-file=".to_vec();
    line.extend_from_slice(&arg(&spaced, "/logs/web.txt")[11..]);
    line.extend_from_slice(b" --lang=en_US");
    let joined = one(61, &[&line], |p| {
        p.name(b"steamwebhelper").home(DESKTOP_HOME)
    });
    assert_eq!(running(&fx, &joined, &homes), Fact::No);
    assert_eq!(open(&fx, &joined, &spaced), Fact::Yes);
    // The same line names no sandbox when none is configured: the helper
    // is found by its name, so the answers above are not vacuous.
    let unconfigured = one(63, &[&line], |p| {
        p.name(b"steamwebhelper").home(DESKTOP_HOME)
    });
    assert_eq!(running(&fx, &unconfigured, &[]), Fact::Yes);
    // A HOME that ends before the blank is not the longer one.
    let prefix = vec![fx.root().join("homes/stream")];
    let multi = one(62, &[WEB, &arg(&spaced, "/x")], |p| p.home(DESKTOP_HOME));
    assert_eq!(running(&fx, &multi, &prefix), Fact::Yes);
}

#[test]
fn test_pieces_are_split_at_equals_and_colon_only() {
    covers!("R-SBX-13");
    let fx = Fixture::new();
    let (a, b) = sandboxes(&fx);
    let homes = vec![a.clone()];
    let mut list = b"--search-path=/usr/share:".to_vec();
    list.extend_from_slice(bytes(&a));
    list.extend_from_slice(b"/data:/opt");
    let p = one(70, &[WEB, &list], |p| p.home(DESKTOP_HOME));
    assert_eq!(running(&fx, &p, &homes), Fact::No);
    // Not after a blank in a NUL-separated argument.
    let mut blank = b"x ".to_vec();
    blank.extend_from_slice(bytes(&a));
    let p = one(71, &[WEB, &blank], |p| p.home(DESKTOP_HOME));
    assert_eq!(running(&fx, &p, &homes), Fact::Yes);
    let _ = b;
}

#[test]
fn test_another_users_readable_desktop_lookalike_reads_no() {
    covers!("R-SBX-13");
    let fx = Fixture::new();
    let (a, _) = sandboxes(&fx);
    let homes = vec![a.clone()];
    let theirs = table(|t| {
        add_desktop(t, 80).uid(2000);
    });
    assert_eq!(running(&fx, &theirs, &homes), Fact::No);
    assert_eq!(running(&fx, &desktop(80), &homes), Fact::Yes);
}
