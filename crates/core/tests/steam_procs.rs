//! The Steam processes of the desktop and of sandbox HOMEs, on a scripted
//! `/proc` (`support/fake_procs.rs`); nothing reads this machine's
//! processes.

#[path = "support/fake_procs.rs"]
mod fake_procs;
#[path = "support/steam_fixture.rs"]
mod steam_fixture;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use fake_procs::{CONTAINER_NS, FakeProcs, Proc, ctx, ctx_raw};
use podstage_core::steam::Fact;
use podstage_core::steam::procs;
use podstage_core::sys::ProcRead;
use podstage_testkit::covers;
use steam_fixture::{Fixture, ID_A, ID_B, loginusers, user, write};

const WEB: &[u8] = b"/opt/steam/ubuntu12_64/steamwebhelper";
const DESKTOP_HOME: &[u8] = b"/srv/desktop-user";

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

fn desktop(pid: u32) -> Proc {
    Proc::new(pid, &[WEB, b"--lang=en_US"]).home(DESKTOP_HOME)
}

fn running(fx: &Fixture, procs: Vec<Proc>, homes: &[PathBuf]) -> Fact {
    procs::desktop_steam_running(&ctx(fx.paths.clone(), procs), homes)
}

fn open(fx: &Fixture, procs: Vec<Proc>, home: &Path) -> Fact {
    procs::sandbox_steam_open(&ctx(fx.paths.clone(), procs), home)
}

#[test]
fn test_webhelper_of_any_sandbox_is_not_desktop_steam() {
    covers!("R-SBX-13", "F-PRV-11");
    let fx = Fixture::new();
    let (a, b) = sandboxes(&fx);
    let homes = vec![a.clone(), b.clone()];
    let named_a = arg(&a, "/.local/share/Steam/logs/webhelper.txt");
    let named_b = arg(&b, "/.local/share/Steam/logs/webhelper.txt");

    assert_eq!(running(&fx, vec![], &homes), Fact::No);
    // The webhelper of either configured sandbox is not desktop Steam, not
    // only the one being started.
    assert_eq!(
        running(&fx, vec![Proc::new(10, &[WEB, &named_a])], &homes),
        Fact::No
    );
    assert_eq!(
        running(&fx, vec![Proc::new(10, &[WEB, &named_b])], &homes),
        Fact::No
    );
    // A webhelper that names no sandbox is the desktop's.
    assert_eq!(
        running(
            &fx,
            vec![Proc::new(10, &[WEB, &named_a]), desktop(11)],
            &homes
        ),
        Fact::Yes
    );
    // A HOME that is only a prefix of the sandbox name is another folder.
    let sibling = fx.root().join("homes/stream-ab");
    let near = Proc::new(12, &[WEB, &arg(&sibling, "/x")]).home(DESKTOP_HOME);
    assert_eq!(running(&fx, vec![near], &homes), Fact::Yes);
    // The environment names the sandbox when the command line does not;
    // so does a HOME below it.
    let by_env = Proc::new(13, &[WEB]).home(bytes(&a));
    assert_eq!(running(&fx, vec![by_env], &homes), Fact::No);
    let mut below = bytes(&a).to_vec();
    below.extend_from_slice(b"/.local/share");
    assert_eq!(
        running(&fx, vec![Proc::new(13, &[WEB]).home(&below)], &homes),
        Fact::No
    );
    // A relative HOME in the environment names nothing, as a relative path
    // in a command line.
    let relative = Proc::new(13, &[WEB, b"--x=homes/stream-a/y"]).home(b"homes/stream-a");
    assert_eq!(running(&fx, vec![relative], &homes), Fact::Yes);
    assert_eq!(running(&fx, vec![desktop(14)], &[]), Fact::Yes);

    // Command lines are bytes: a name that is no UTF-8 neither hides the
    // process nor breaks the match.
    let raw = vec![0xff, 0xfe, b'/', b's'];
    assert_eq!(
        running(&fx, vec![Proc::new(16, &[WEB, &raw])], &homes),
        Fact::Yes
    );
    let mut raw_named = raw.clone();
    raw_named.extend_from_slice(&arg(&a, "/log"));
    assert_eq!(
        running(&fx, vec![Proc::new(16, &[WEB, &raw_named])], &homes),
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
    let renamed = Proc::new(20, &[&joined])
        .name(b"steamwebhelper")
        .home(DESKTOP_HOME);
    assert_eq!(running(&fx, vec![renamed], &homes), Fact::Yes);
    // The same joined line naming a sandbox HOME followed by a blank, a
    // slash or its end belongs to the sandbox.
    for tail in [" --x", "/log", ""] {
        let mut line = b"steamwebhelper: --log-file=".to_vec();
        line.extend_from_slice(bytes(&a));
        line.extend_from_slice(tail.as_bytes());
        let p = Proc::new(21, &[&line])
            .name(b"steamwebhelper")
            .home(DESKTOP_HOME);
        assert_eq!(running(&fx, vec![p.clone()], &homes), Fact::No, "{tail:?}");
        assert_eq!(open(&fx, vec![p], &a), Fact::Yes, "{tail:?}");
    }
    let mut line = b"steamwebhelper: ".to_vec();
    line.extend_from_slice(bytes(&a));
    line.extend_from_slice(b"x --y");
    let p = Proc::new(21, &[&line])
        .name(b"steamwebhelper")
        .home(DESKTOP_HOME);
    assert_eq!(running(&fx, vec![p], &homes), Fact::Yes);
    // A shell with the word in its arguments is none; so is the client.
    let editor = Proc::new(22, &[b"vim", b"steamwebhelper"]);
    let client = Proc::new(23, &[b"/opt/steam/ubuntu12_32/steam"]);
    assert_eq!(running(&fx, vec![editor, client], &homes), Fact::No);
    // By argument 0 alone (a name that could not be read) also counts.
    let by_arg = Proc::new(24, &[WEB]).home(DESKTOP_HOME);
    let by_arg = Proc {
        name: ProcRead::Unknown,
        ..by_arg
    };
    assert_eq!(running(&fx, vec![by_arg], &homes), Fact::Yes);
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
    let by_real = Proc::new(10, &[WEB, &arg(&real, "/x")]);
    assert_eq!(
        running(&fx, vec![by_real], std::slice::from_ref(&link)),
        Fact::No
    );
    let by_link = Proc::new(10, &[WEB, &arg(&link, "/x")]);
    assert_eq!(
        running(&fx, vec![by_link], std::slice::from_ref(&link)),
        Fact::No
    );
    let env_real = Proc::new(10, &[WEB]).home(bytes(&real));
    assert_eq!(open(&fx, vec![env_real], &link), Fact::Yes);
}

#[test]
fn test_container_steam_is_neither_desktop_nor_sandbox_steam() {
    covers!("R-SBX-13", "T-SES-04");
    let fx = Fixture::new();
    let (a, _) = sandboxes(&fx);
    let homes = vec![a.clone()];
    // A session container's Steam shows in the host's /proc with the
    // container HOME.
    let by_arg = Proc::new(20, &[WEB, b"--log-file=/home/player/.steam/log"]);
    let by_env = Proc::new(21, &[WEB]).home(b"/home/player");
    assert_eq!(
        running(&fx, vec![by_arg.clone(), by_env.clone()], &homes),
        Fact::No
    );
    assert_eq!(open(&fx, vec![by_arg, by_env], &a), Fact::No);
    // A pid namespace of its own does not make a helper a container's: a
    // Flatpak Steam is the desktop's.
    let flatpak = desktop(22).ns(ProcRead::Found(CONTAINER_NS));
    assert_eq!(running(&fx, vec![flatpak], &homes), Fact::Yes);
    let unreadable_ns = desktop(23).ns(ProcRead::Unknown);
    assert_eq!(running(&fx, vec![unreadable_ns], &homes), Fact::Yes);
}

#[test]
fn test_another_users_steam_is_neither_desktop_nor_sandbox_steam() {
    covers!("R-SBX-13");
    let fx = Fixture::new();
    let (a, _) = sandboxes(&fx);
    let homes = vec![a.clone()];
    // Another user's helper: its environment cannot be read, which must
    // not make either fact uncertain.
    let theirs = Proc::new(30, &[WEB])
        .uid(ProcRead::Found(2000))
        .environ(ProcRead::Unknown)
        .ns(ProcRead::Unknown);
    assert_eq!(running(&fx, vec![theirs.clone()], &homes), Fact::No);
    assert_eq!(open(&fx, vec![theirs], &a), Fact::No);
    // Our own helper with an unreadable environment stays unknown.
    let ours = Proc::new(31, &[WEB]).environ(ProcRead::Unknown);
    assert_eq!(running(&fx, vec![ours.clone()], &homes), Fact::Unknown);
    assert_eq!(open(&fx, vec![ours], &a), Fact::Unknown);
    // A process whose owner cannot be read may be ours.
    let blind = Proc::new(32, &[WEB]).uid(ProcRead::Unknown);
    assert_eq!(running(&fx, vec![blind], &homes), Fact::Unknown);
}

#[test]
fn test_unreadable_process_is_unknown_not_no() {
    covers!("R-SBX-13");
    let fx = Fixture::new();
    let (a, _) = sandboxes(&fx);
    let homes = vec![a.clone()];

    // A process that is gone, in any field, was never there.
    let gone = Proc::new(31, &[WEB]).cmdline(ProcRead::Gone);
    let no_env = Proc::new(32, &[WEB]).environ(ProcRead::Gone);
    let no_uid = Proc::new(33, &[WEB]).uid(ProcRead::Gone);
    let no_name = Proc::new(34, &[WEB]).name(b"x");
    let no_name = Proc {
        name: ProcRead::Gone,
        ..no_name
    };
    assert_eq!(
        running(&fx, vec![gone, no_env, no_uid, no_name], &homes),
        Fact::No
    );
    // A command line that cannot be read could be a webhelper's.
    let blind = Proc::new(31, &[]).cmdline(ProcRead::Unknown);
    assert_eq!(running(&fx, vec![blind.clone()], &homes), Fact::Unknown);
    assert_eq!(open(&fx, vec![blind.clone()], &a), Fact::Unknown);
    // A webhelper without a readable environment and without a sandbox on
    // its command line may be a sandbox's or the desktop's.
    let unreadable_env = Proc::new(32, &[WEB]).environ(ProcRead::Unknown);
    assert_eq!(running(&fx, vec![unreadable_env], &homes), Fact::Unknown);
    // With the sandbox on its command line the environment is not needed.
    let named = Proc::new(35, &[WEB, &arg(&a, "/x")]).environ(ProcRead::Unknown);
    assert_eq!(open(&fx, vec![named.clone()], &a), Fact::Yes);
    assert_eq!(running(&fx, vec![named], &homes), Fact::No);
    // A sure answer beats an unsure one.
    assert_eq!(running(&fx, vec![blind, desktop(30)], &homes), Fact::Yes);
    // A listing that fails is not an empty one.
    let c = ctx_raw(
        fx.paths.clone(),
        FakeProcs {
            procs: vec![],
            listing_fails: true,
        },
    );
    assert_eq!(procs::desktop_steam_running(&c, &homes), Fact::Unknown);
    assert_eq!(procs::sandbox_steam_open(&c, &a), Fact::Unknown);
    assert_eq!(procs::desktop_account(&c, &homes), None);
}

#[test]
fn test_sandbox_steam_open() {
    covers!("R-SBX-13");
    let fx = Fixture::new();
    let (a, b) = sandboxes(&fx);
    let of_a = Proc::new(40, &[WEB, &arg(&a, "/x")]);
    assert_eq!(open(&fx, vec![], &a), Fact::No);
    assert_eq!(open(&fx, vec![of_a.clone()], &a), Fact::Yes);
    // Another sandbox's or the desktop's Steam does not hold this HOME.
    assert_eq!(open(&fx, vec![of_a], &b), Fact::No);
    assert_eq!(open(&fx, vec![desktop(41)], &a), Fact::No);
    // The Steam client of the HOME counts as well as its webhelper.
    let client = Proc::new(42, &[b"/opt/steam/ubuntu12_32/steam"]).home(bytes(&a));
    assert_eq!(open(&fx, vec![client], &a), Fact::Yes);
    // A HOME that is a prefix of the other's name is a different HOME.
    let sibling = fx.root().join("homes/stream-ab");
    let of_sibling = Proc::new(43, &[WEB, &arg(&sibling, "/x")]).home(DESKTOP_HOME);
    assert_eq!(open(&fx, vec![of_sibling], &a), Fact::No);
    // A HOME that cannot be told from other folders is no answer.
    for odd in ["", "/", "//", "relative/home"] {
        assert_eq!(
            open(&fx, vec![desktop(44)], Path::new(odd)),
            Fact::Unknown,
            "{odd:?}"
        );
    }
    // And a configured one like it never hides the desktop's Steam.
    let odd = vec![PathBuf::from("/"), PathBuf::new(), PathBuf::from("rel")];
    assert_eq!(running(&fx, vec![desktop(45)], &odd), Fact::Yes);
}

#[test]
fn test_desktop_account() {
    covers!("R-SBX-13", "F-PRV-11");
    let fx = Fixture::new();
    let (a, _) = sandboxes(&fx);
    let homes = vec![a];
    let steam = fx.steam();
    write(
        &steam.join("config/loginusers.vdf"),
        &loginusers(&[
            user(ID_A, "alice_example", false),
            user(ID_B, "bob_example", true),
        ]),
    );
    let c = ctx(fx.paths.clone(), vec![]);
    // Desktop Steam does not run: no account to name.
    assert_eq!(procs::desktop_account(&c, &homes), None);
    // It runs: its most recent account.
    let c = ctx(fx.paths.clone(), vec![desktop(50)]);
    let got = procs::desktop_account(&c, &homes).unwrap();
    assert_eq!(got.name, "bob_example");
    // Two accounts and none most recent: no guess.
    write(
        &steam.join("config/loginusers.vdf"),
        &loginusers(&[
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
    let multi = Proc::new(60, &[WEB, &arg(&spaced, "/logs/web.txt")]).home(DESKTOP_HOME);
    assert_eq!(running(&fx, vec![multi.clone()], &homes), Fact::No);
    assert_eq!(open(&fx, vec![multi], &spaced), Fact::Yes);
    // Joined into one string: paths are told apart by blanks as well.
    let mut line = b"steamwebhelper --log-file=".to_vec();
    line.extend_from_slice(&arg(&spaced, "/logs/web.txt")[11..]);
    line.extend_from_slice(b" --lang=en_US");
    let joined = Proc::new(61, &[&line])
        .name(b"steamwebhelper")
        .home(DESKTOP_HOME);
    assert_eq!(running(&fx, vec![joined.clone()], &homes), Fact::No);
    assert_eq!(open(&fx, vec![joined], &spaced), Fact::Yes);
    // The same line names no sandbox when none is configured: the helper
    // is found by its name, so the answers above are not vacuous.
    assert_eq!(
        running(
            &fx,
            vec![
                Proc::new(63, &[&line])
                    .name(b"steamwebhelper")
                    .home(DESKTOP_HOME)
            ],
            &[]
        ),
        Fact::Yes
    );
    // A HOME that ends before the blank is not the longer one.
    let prefix = vec![fx.root().join("homes/stream")];
    let multi = Proc::new(62, &[WEB, &arg(&spaced, "/x")]).home(DESKTOP_HOME);
    assert_eq!(running(&fx, vec![multi], &prefix), Fact::Yes);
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
    let p = Proc::new(70, &[WEB, &list]).home(DESKTOP_HOME);
    assert_eq!(running(&fx, vec![p], &homes), Fact::No);
    // Not after a blank in a NUL-separated argument.
    let mut blank = b"x ".to_vec();
    blank.extend_from_slice(bytes(&a));
    let p = Proc::new(71, &[WEB, &blank]).home(DESKTOP_HOME);
    assert_eq!(running(&fx, vec![p], &homes), Fact::Yes);
    let _ = b;
}

#[test]
fn test_another_users_readable_desktop_lookalike_reads_no() {
    covers!("R-SBX-13");
    let fx = Fixture::new();
    let (a, _) = sandboxes(&fx);
    let homes = vec![a.clone()];
    let theirs = desktop(80).uid(ProcRead::Found(2000));
    assert_eq!(running(&fx, vec![theirs], &homes), Fact::No);
    assert_eq!(running(&fx, vec![desktop(80)], &homes), Fact::Yes);
}
