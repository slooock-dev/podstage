//! The reads of `session::gates` on a machine built in the test's tree:
//! the desktop Steam and its account, the folders a session writes, the
//! taken-over games, and the parts left for the lifecycle task.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use podstage_core::config;
use podstage_core::locks;
use podstage_core::run::Caller;
use podstage_core::session::{Facts, GameWrites, Kind, Listing, admission, gates, lifecycle};
use podstage_proto::api::StartAnswer::{
    AlwaysCloseDesktopSteam, ConfirmDesktopSteam, LeaveOutTakenOver,
};
use podstage_proto::{ApiError, Code, DeviceId};
use podstage_testkit::covers;

use crate::fake_procs::Proc;
use crate::scene::{Machine, live_as_read, request, sid};
use crate::steam_fixture::{ID_A, ID_B, loginusers, user, write};

const WEB: &[u8] = b"/opt/steam/ubuntu12_64/steamwebhelper";

/// The desktop's own Steam: a helper whose HOME is no sandbox's.
fn desktop() -> Vec<Proc> {
    vec![Proc::new(30, &[WEB, b"--lang=en_US"]).home(b"/srv/desktop-user")]
}

fn device() -> Caller {
    Caller::Device(DeviceId::parse("0a1b2c3d").unwrap())
}

/// A game in the desktop Steam's prefix; its folder below the host home.
const TAKEN_OVER: &str = "[[game]]\nid = \"example-game\"\nname = \"Example Game\"\n\
                          kind = \"proton\"\ntarget = \"/srv/games/example/Example.exe\"\n\
                          prefix_mode = \"desktop\"\n\
                          prefix_path = \"~/desktop/compatdata/4242\"\n";

/// A game in a prefix of its own, shared by the sandboxes.
const OWN_PREFIX: &str = "[[game]]\nid = \"demo-racer\"\nname = \"Demo Racer\"\n\
                          kind = \"proton\"\ntarget = \"/srv/games/racer/Racer.exe\"\n\
                          prefix_mode = \"shared\"\ncompat_tool = \"GE-Proton9-20\"\n";

#[test]
fn test_desktop_steam_gate_only_for_device_callers() {
    covers!("F-SES-06");
    let machine = Machine::new();
    let start = request("stream-a");
    assert_eq!(machine.check(desktop(), Caller::Local, &start), []);
    let asked = machine.check(desktop(), device(), &start);
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].code, Code::DesktopSteam);
    assert_eq!(
        asked[0].answers,
        [ConfirmDesktopSteam, AlwaysCloseDesktopSteam]
    );
    let mut confirmed = request("stream-a");
    confirmed.confirm_desktop_steam = true;
    assert_eq!(machine.check(desktop(), device(), &confirmed), []);
    // No desktop Steam: nothing to ask.
    assert_eq!(machine.check(Vec::new(), device(), &start), []);
    // The setting off: nothing closes the desktop Steam, nothing is asked;
    // the remembered answer: closed without asking.
    for setting in [
        "[host]\nclose_desktop_steam = false\n",
        "[host]\nclose_desktop_steam_remote = true\n",
    ] {
        machine.write_config(setting);
        assert_eq!(machine.check(desktop(), device(), &start), []);
    }
    // The podstage surface runs no Steam: nothing is asked.
    machine.write_config("");
    let mut podstage = request("stream-a");
    podstage.surface = Some(podstage_proto::api::Surface::Podstage);
    assert_eq!(machine.check(desktop(), device(), &podstage), []);
}

#[test]
fn test_desktop_account_is_the_strict_pick_of_the_desktop_steam_root() {
    covers!("F-SES-06");
    let machine = Machine::new();
    machine.write_config(&format!(
        "[host]\nclose_desktop_steam = false\n{TAKEN_OVER}"
    ));
    let root = machine
        .paths
        .home
        .clone()
        .unwrap()
        .join(".local/share/Steam");
    let login_file = root.join("config/loginusers.vdf");
    let desktop_logs_into = |users: &[String]| write(&login_file, &loginusers(users));
    let start = request("stream-a");
    // The desktop Steam runs with the account of stream-a.
    desktop_logs_into(&[user(ID_A, "player-desktop", true)]);
    let same = machine.check(desktop(), Caller::Local, &start);
    assert_eq!(same.len(), 1, "{same:?}");
    assert_eq!(same[0].code, Code::DesktopSteamAccount);
    assert_eq!(same[0].answers, [ConfirmDesktopSteam, LeaveOutTakenOver]);
    // Not while the desktop Steam is closed.
    assert_eq!(machine.check(Vec::new(), Caller::Local, &start), []);
    // Another account.
    desktop_logs_into(&[user(ID_B, "player-desktop", true)]);
    assert_eq!(machine.check(desktop(), Caller::Local, &start), []);
    // Two accounts, none the most recent: the desktop's account is not
    // known, which is not the same account.
    desktop_logs_into(&[
        user(ID_A, "player-desktop", false),
        user(ID_B, "player-other", false),
    ]);
    assert_eq!(machine.check(desktop(), Caller::Local, &start), []);
    // A login file that does not parse, and none at all: not known either.
    write(&login_file, b"\"users\" {");
    assert_eq!(machine.check(desktop(), Caller::Local, &start), []);
    fs::remove_file(&login_file).unwrap();
    assert_eq!(machine.check(desktop(), Caller::Local, &start), []);
}

#[test]
fn test_writes_read_from_the_config() {
    covers!("F-SES-06");
    let machine = Machine::new();
    let root = machine.dir.path().canonicalize().unwrap();
    let home_a = machine.home("stream-a");
    for dir in [
        root.join("shared/data"),
        root.join("shared/ro"),
        home_a.join("sub"),
    ] {
        fs::create_dir_all(dir).unwrap();
    }
    symlink(&home_a, root.join("link")).unwrap();
    let r = root.display();
    machine.write_config_with(
        "",
        &[
            (
                "stream-a",
                &format!("extra_mounts = [\"{r}/shared/data:rw\", \"{r}/shared/ro\"]"),
            ),
            ("stream-b", &format!("extra_mounts = [\"{r}/link/sub:rw\"]")),
            (
                "stream-c",
                &format!("extra_mounts = [\"{r}/shared/ro:rw\"]"),
            ),
        ],
    );
    let facts = machine.facts("stream-a");
    let writes = |name: &str| facts.seats[&sid(name)].writes.clone().unwrap();
    // The `:rw` suffix makes a mount writable; a plain one is not written.
    let a = writes("stream-a");
    assert!(a.contains(&home_a), "{a:?}");
    assert!(a.contains(&root.join("shared/data")), "{a:?}");
    assert!(!a.contains(&root.join("shared/ro")), "{a:?}");
    // A mount through a symlink is kept as written and as resolved.
    let b = writes("stream-b");
    assert!(b.contains(&root.join("link/sub")), "{b:?}");
    assert!(b.contains(&home_a.join("sub")), "{b:?}");
    let ctx = machine.ctx(Vec::new());
    let cfg = config::load(&ctx).unwrap();
    let codes = |other: &str| -> Vec<Code> {
        let running = [live_as_read(other, &facts)];
        admission::blockers(&cfg, &sid("stream-a"), Kind::Play, &running, &facts)
            .iter()
            .map(|x| x.code)
            .collect()
    };
    // stream-b writes into the HOME of stream-a through the link.
    assert_eq!(codes("stream-b"), [Code::SharedRwPath]);
    // stream-c writes a folder stream-a mounts read-only: not this rule.
    assert_eq!(codes("stream-c"), []);
}

#[test]
fn test_taken_over_counts_the_games_the_sandbox_shows() {
    covers!("F-SES-06");
    let machine = Machine::new();
    machine.write_config_with(
        &format!("{TAKEN_OVER}{OWN_PREFIX}"),
        &[("stream-a", "hidden_games = [\"example-game\"]")],
    );
    assert!(!machine.facts("stream-a").taken_over);
    assert!(machine.facts("stream-b").taken_over);
    // A game in a prefix of its own is not taken over.
    machine.write_config(OWN_PREFIX);
    assert!(!machine.facts("stream-b").taken_over);
    // A game list that does not parse (`~` with no host home known)
    // counts none: the gate guards no data.
    let mut homeless = Machine::new();
    homeless.write_config(TAKEN_OVER);
    assert!(homeless.facts("stream-b").taken_over);
    homeless.paths.home = None;
    assert!(!homeless.facts("stream-b").taken_over);
}

#[test]
fn test_unread_game_facts_refuse_the_check_and_the_admission() {
    covers!("F-SES-06", "R-SES-05");
    let machine = Machine::new();
    let start = request("stream-a");
    // `check` reads neither the games held nor the game mounts.
    machine.expect_check();
    let ctx = machine.ctx(Vec::new());
    let blockers = gates::check(&ctx, Caller::Local, &start).unwrap();
    machine.fake.finish();
    assert_eq!(blockers.len(), 1, "{blockers:?}");
    assert_eq!(blockers[0].code, Code::NoAnswer);
    assert_eq!(blockers[0].detail.matches("were not read").count(), 2);
    // The admission refuses the same facts.
    machine.expect_image();
    let cfg = config::load(&ctx).unwrap();
    let a = sid("stream-a");
    let facts = gates::facts(&ctx, &cfg, &a, &start, Caller::Local).unwrap();
    machine.fake.finish();
    let login = admission::blockers(&cfg, &a, Kind::Login, &[], &facts);
    let codes: Vec<Code> = login.iter().map(|b| b.code).collect();
    assert_eq!(codes, [Code::NoAnswer], "a login has game mounts too");
    let _lock = locks::sandbox(&ctx, &a, locks::SESSION_WAIT).unwrap();
    let refused = gates::admit(
        &ctx,
        &cfg,
        &a,
        Kind::Play,
        facts,
        || Ok((Vec::new(), Listing::Answered { foreign: false })),
        || -> podstage_core::error::Result<()> { panic!("reserved on unread facts") },
    )
    .unwrap_err();
    let api = ApiError::from(refused);
    assert_eq!(api.code, Code::Blocked);
    let codes: Vec<Code> = api.blockers.unwrap().iter().map(|b| b.code).collect();
    assert_eq!(codes, [Code::NoAnswer]);
}

#[test]
fn test_game_writes_are_the_own_mounts_and_the_lock_guarded_prefixes() {
    covers!("F-SES-06");
    let machine = Machine::new();
    let root = machine.dir.path().canonicalize().unwrap();
    let own = root.join("srv/x");
    fs::create_dir_all(&own).unwrap();
    let ctx = machine.ctx(Vec::new());
    let filled = |name: &str| {
        let mut facts = machine.facts(name);
        let cfg = config::load(&ctx).unwrap();
        lifecycle::fill(&ctx, &cfg, &[], &[], &mut facts);
        facts
    };
    let games = |facts: &Facts, name: &str| match &facts.seats[&sid(name)].games {
        GameWrites::Read(games) => games.clone(),
        GameWrites::NotRead => panic!("the games of {name} were not read"),
    };
    // A desktop and a shared prefix: their folders are written under the
    // prefix lock; the lock folder is bound read-only and never counted.
    machine.write_config(&format!("{TAKEN_OVER}{OWN_PREFIX}"));
    let facts = filled("stream-a");
    let a = games(&facts, "stream-a");
    assert_eq!(a.mounts, Vec::<PathBuf>::new());
    let desktop = machine
        .paths
        .home
        .clone()
        .unwrap()
        .join("desktop/compatdata/4242");
    let shared = ctx.paths.games_dir().join("demo-racer");
    assert!(a.prefixes.contains(&desktop), "{a:?}");
    assert!(a.prefixes.contains(&shared), "{a:?}");
    let locks = ctx.paths.locks_dir();
    assert!(!a.prefixes.iter().any(|p| p.starts_with(&locks)), "{a:?}");
    assert_eq!(games(&facts, "stream-b"), a);
    // Two sandboxes showing the same prefix games: the locks decide.
    let cfg = config::load(&ctx).unwrap();
    let running = [live_as_read("stream-b", &facts)];
    let blockers = admission::blockers(&cfg, &sid("stream-a"), Kind::Play, &running, &facts);
    assert!(blockers.is_empty(), "{blockers:?}");
    // The entry's own `:rw` mount is written by the session, plainly.
    let tool = format!(
        "[[game]]\nid = \"example-tool\"\nname = \"Example Tool\"\nkind = \"native\"\n\
         target = \"/srv/games/tool/run.sh\"\nprefix_mode = \"none\"\n\
         mounts = [\"{}:rw\"]\n",
        own.display()
    );
    machine.write_config(&format!("{TAKEN_OVER}{OWN_PREFIX}{tool}"));
    let facts = filled("stream-a");
    let a = games(&facts, "stream-a");
    // As configured and as resolved: one folder here.
    assert!(a.mounts.contains(&own), "{a:?}");
    assert!(a.mounts.iter().all(|p| p == &own), "{a:?}");
    // Two sandboxes showing that mount write one folder.
    let cfg = config::load(&ctx).unwrap();
    let running = [live_as_read("stream-b", &facts)];
    let codes: Vec<Code> =
        admission::blockers(&cfg, &sid("stream-a"), Kind::Play, &running, &facts)
            .iter()
            .map(|b| b.code)
            .collect();
    assert_eq!(codes, [Code::SharedRwPath]);
}
