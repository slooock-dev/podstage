//! The non-Steam games check, second part: the findings of the sandbox's
//! account and `/home` link, the call bound, and what the games keep.

use std::fs;

use podstage_core::run::Outcome;
use podstage_proto::api::CheckStatus::{Info, Ok, Warn};
use podstage_testkit::covers;

use crate::fake_procs::Proc;
use crate::games::{
    EXISTS, INSPECT, appid, assert_has, assert_lacks, entry, logins, plain, row, sandbox_home,
    set_procs, taken, write_config,
};
use crate::world::{World, ran};

/// A take-over whose sandbox is logged into the desktop Steam's account.
fn same_account(w: &World, extra: &str) {
    write_config(w, "", &taken(w, extra));
    let account = 76_561_197_960_265_730;
    w.home_file(
        ".local/share/Steam/steamapps/libraryfolders.vdf",
        "\"libraryfolders\"\n{\n}\n",
    );
    w.home_file(".local/share/Steam/config/loginusers.vdf", &logins(account));
    let sandbox = sandbox_home(w).join(".local/share/Steam/config");
    fs::create_dir_all(&sandbox).unwrap();
    fs::write(sandbox.join("loginusers.vdf"), logins(account)).unwrap();
}

const PS: &str =
    "podman ps -a --filter name=^podstage-session- --filter name=^podstage-runtime$ --format json";

/// A listing with the running session of `stream-a`, its init at `pid`.
fn session_running(w: &World, pid: u32) {
    w.sim.on(
        PS,
        ran(
            0,
            &format!(
                "[{{\"Id\":\"abc\",\"Names\":[\"podstage-stream-a\"],\"State\":\"running\",\
                 \"Pid\":{pid},\"Labels\":{{\"io.podstage.session\":\"stream-a\"}}}}]"
            ),
        ),
    );
}

#[test]
fn test_a_shared_account_with_the_setting_off_is_reported_without_a_running_steam() {
    covers!("F-DOC-09");
    let w = World::new();
    same_account(&w, "host_lock = \"racer-desktop\"\n");
    // With the setting on and no session, nothing is wrong.
    assert_eq!(row(&w).status, Ok, "{}", row(&w).detail);
    w.config(|c| c.host.close_desktop_steam = false);
    let got = row(&w);
    assert_eq!(got.status, Warn);
    assert_has(
        &got,
        "stream-a: close_desktop_steam is off and host and sandbox use the same Steam account; \
         taken-over games are refused at session start",
    );
}

#[test]
fn test_a_desktop_steam_beside_a_running_session_is_reported() {
    covers!("F-DOC-09");
    let mut w = World::new();
    same_account(&w, "host_lock = \"racer-desktop\"\n");
    set_procs(&mut w, vec![Proc::new(4242, &[b"/opt/steamwebhelper"])]);
    w.sim.on(PS, ran(0, "[]"));
    assert_lacks(&row(&w), "desktop Steam runs");
    session_running(&w, 900);
    let got = row(&w);
    assert_eq!(got.status, Warn);
    assert_has(
        &got,
        "stream-a: desktop Steam runs with the sandbox's account; desktop game starts die until \
         it restarts",
    );
    // A silent podman is no "no session".
    w.sim.on(PS, Outcome::NoAnswer);
    let got = row(&w);
    assert!(got.detail.starts_with("could not look"), "{}", got.detail);
}

#[test]
fn test_the_check_stays_within_its_call_bound_with_games() {
    covers!("F-DOC-09", "F-DOC-01");
    let mut w = World::new();
    same_account(&w, "host_lock = \"racer-desktop\"\n");
    let mut config = fs::read_to_string(w.ctx.paths.config_file()).unwrap();
    w.home_file("Games/demo/quest.exe", "");
    config.push_str(&entry("sample-quest", "umu", "~/Games/demo/quest.exe", ""));
    fs::write(w.ctx.paths.config_file(), config).unwrap();
    w.sim.on(EXISTS, ran(0, ""));
    w.sim.on(INSPECT, ran(0, r#"[{"Config":{"Labels":{}}}]"#));
    session_running(&w, 900);
    // A desktop Steam and a process the game's host_lock matches.
    set_procs(
        &mut w,
        vec![
            Proc::new(4242, &[b"/opt/steamwebhelper"]),
            Proc::new(4243, &[b"/opt/racer-desktop"]),
        ],
    );
    w.sim.clear();
    let got = row(&w);
    assert_has(&got, "running on the desktop (pid 4243)");
    assert_has(&got, "desktop game starts die");
    assert_has(&got, "no umu-run");
    let calls: Vec<String> = w.sim.calls().iter().map(|c| c.display()).collect();
    assert!(
        calls.len() <= podstage_core::doctor::CHECK_CALLS_MAX,
        "{calls:?}"
    );
    assert_eq!(calls.iter().filter(|c| *c == PS).count(), 1, "{calls:?}");
    // The init pid comes from the listing: an inspect per session would
    // pass the bound.
    assert!(
        !calls
            .iter()
            .any(|c| c.starts_with("podman container inspect")),
        "{calls:?}"
    );
}

#[test]
fn test_backups_are_noted_with_their_stored_size() {
    covers!("F-DOC-09");
    let w = World::new();
    // Also of a game that is no longer listed, and with no game at all.
    let outside = w.root().join("keep/prefix.replaced-20260102T030405Z");
    let inside = w.home().join("never");
    w.data_file(
        "games/sample-quest/backups.json",
        &format!(
            r#"[{{"path":{outside:?},"sandbox":"stream-a","why":"replaced","size":2048,
                 "measured":"2026-01-02T03:04:05+00:00"}},
                {{"path":{inside:?},"sandbox":"","why":"copied source"}}]"#
        ),
    );
    let got = row(&w);
    assert_eq!(got.status, Info, "{}", got.detail);
    assert_has(&got, "0 ready; sample-quest: backup ");
    assert_has(
        &got,
        "keep/prefix.replaced-20260102T030405Z (2.0 KB, measured 2026-01-02, replaced, stream-a)",
    );
    assert_has(
        &got,
        "sample-quest: backup ~/never (size not measured, copied source)",
    );

    w.data_file("games/sample-quest/backups.json", "{");
    let got = row(&w);
    assert!(got.detail.starts_with("could not look"), "{}", got.detail);
}

#[test]
fn test_orphan_prefixes_are_noted() {
    covers!("F-DOC-09");
    let w = World::new();
    let prefix = w.ctx.paths.data_dir.join("games/sample-quest/prefix");
    fs::create_dir_all(prefix.join("pfx")).unwrap();
    write_config(&w, "", &plain(&w, ""));
    let got = row(&w);
    assert_eq!(got.status, Info, "{}", got.detail);
    assert_has(&got, "orphan prefix ");
    assert_has(&got, "games/sample-quest/prefix (no game sample-quest)");

    // A folder a backup lists is that backup.
    w.data_file(
        "games/sample-quest/backups.json",
        &format!(r#"[{{"path":{prefix:?},"sandbox":"","why":"replaced"}}]"#),
    );
    let got = row(&w);
    assert_lacks(&got, "orphan prefix");
    assert_has(&got, "sample-quest: backup ");
}

#[test]
fn test_a_sandboxs_unused_parallel_prefix_is_noted() {
    covers!("F-DOC-09");
    let w = World::new();
    let shared = "prefix_mode = \"shared\"\ncompat_tool = \"proton_experimental\"\n";
    write_config(&w, "", &plain(&w, shared));
    assert_eq!(row(&w).status, Ok, "{}", row(&w).detail);
    let own = sandbox_home(&w).join(format!(
        ".local/share/Steam/steamapps/compatdata/{}",
        appid(&w)
    ));
    // Steam makes an empty folder for every game it lists.
    fs::create_dir_all(&own).unwrap();
    assert_lacks(&row(&w), "parallel prefix");
    fs::create_dir_all(own.join("pfx")).unwrap();
    assert_has(
        &row(&w),
        "stream-a/demo-racer: unused parallel prefix <sandbox home>",
    );
    write_config(&w, "hidden_games = [\"demo-racer\"]\n", &plain(&w, shared));
    assert_has(
        &row(&w),
        "stream-a/demo-racer: prefix <sandbox home> kept while the game is hidden",
    );
}

#[test]
fn test_the_home_link_problem_of_a_user_named_like_the_sandbox_user() {
    covers!("F-DOC-09");
    let mut w = World::new();
    let prefix = w.root().join("prefixes/demo");
    fs::create_dir_all(prefix.join("pfx")).unwrap();
    w.root_file("games/racer.exe", "");
    let extra = format!(
        "prefix_mode = \"desktop\"\nprefix_path = {prefix:?}\nhost_lock = \"racer-desktop\"\n"
    );
    let target = w.root().join("games/racer.exe");
    write_config(
        &w,
        "",
        &entry("demo-racer", "proton", target.to_str().unwrap(), &extra),
    );
    // /home links to /var/home on this host, and the user is the sandbox's.
    fs::create_dir_all(w.host.path("/var/home/player")).unwrap();
    std::os::unix::fs::symlink("var/home", w.host.path("/home")).unwrap();
    w.ctx.paths.home = Some("/home/player".into());
    let got = row(&w);
    assert_eq!(got.status, Warn, "{}", got.detail);
    assert_has(
        &got,
        "stream-a: host user 'player' shares the sandbox home path, /home spellings are not served",
    );
}
