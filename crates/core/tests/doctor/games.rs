//! The non-Steam games check: one test per finding, each through the real
//! check, over a temp tree, a scripted runner and a scripted `/proc`.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use podstage_core::config;
use podstage_core::doctor::Row;
use podstage_core::games::model::{self, Roots};
use podstage_core::run::Outcome;
use podstage_proto::api::CheckStatus::{Info, Ok, Warn};
use podstage_testkit::{Chmod, FakeProcs, covers};

use super::world::{World, ran, snapshot};

pub(crate) const EXISTS: &str = "podman image exists localhost/podstage-session:latest";
pub(crate) const INSPECT: &str =
    "podman image inspect --format json localhost/podstage-session:latest";
const APPID_TOOL: &str = "GE-Proton9-20";

/// One sandbox `stream-a` with `sandbox` lines and the `games` tables.
pub(crate) fn write_config(w: &World, sandbox: &str, games: &str) {
    let text = format!(
        "schema = 1\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n{sandbox}{games}"
    );
    fs::create_dir_all(&w.ctx.paths.config_dir).unwrap();
    fs::write(w.ctx.paths.config_file(), text).unwrap();
}

/// A game table of `kind`; `extra` adds keys (and sub tables after them).
pub(crate) fn entry(id: &str, kind: &str, target: &str, extra: &str) -> String {
    let mode = match kind {
        _ if extra.contains("prefix_mode") => "",
        "native" => "prefix_mode = \"none\"\n",
        _ => "prefix_mode = \"parallel\"\n",
    };
    format!(
        "[[game]]\nid = \"{id}\"\nname = \"Demo Racer\"\nkind = \"{kind}\"\n\
         target = {target:?}\n{mode}{extra}"
    )
}

/// A proton game whose target exists, with its own prefix.
pub(crate) fn plain(w: &World, extra: &str) -> String {
    w.home_file("Games/demo/racer.exe", "");
    entry("demo-racer", "proton", "~/Games/demo/racer.exe", extra)
}

/// A take-over of a desktop prefix with `pfx/`.
pub(crate) fn taken(w: &World, extra: &str) -> String {
    fs::create_dir_all(w.home().join("prefixes/demo/pfx")).unwrap();
    plain(
        w,
        &format!("prefix_mode = \"desktop\"\nprefix_path = \"~/prefixes/demo\"\n{extra}"),
    )
}

pub(crate) fn row(w: &World) -> Row {
    w.row("non-steam-games")
}

pub(crate) fn sandbox_home(w: &World) -> PathBuf {
    let cfg = config::load(&w.ctx).unwrap();
    cfg.home_dir(&w.ctx.paths, &cfg.sandboxes[0]).unwrap()
}

pub(crate) fn appid(w: &World) -> u32 {
    let cfg = config::load(&w.ctx).unwrap();
    model::all(&cfg, &Roots::resolve(&w.ctx.paths)).unwrap()[0].appid()
}

pub(crate) fn assert_has(row: &Row, text: &str) {
    assert!(row.detail.contains(text), "{}", row.detail);
}

pub(crate) fn assert_lacks(row: &Row, text: &str) {
    assert!(!row.detail.contains(text), "{}", row.detail);
}

/// The processes of the host: one per argv, pid `4242` on.
pub(crate) fn set_procs(w: &mut World, argvs: &[&[u8]]) {
    let procs = FakeProcs::new();
    for (pid, argv) in (4242..).zip(argvs) {
        procs.add_argv(pid, &[*argv]);
    }
    w.ctx.procs = Arc::new(procs);
}

pub(crate) fn logins(account: u64) -> String {
    format!(
        "\"users\"\n{{\n\"{account}\"\n{{\n\"AccountName\" \"demo\"\n\"MostRecent\" \"1\"\n}}\n}}\n"
    )
}

#[test]
fn test_non_steam_games_report_missing_targets() {
    covers!("F-DOC-09");
    let w = World::new();
    let row0 = row(&w);
    assert_eq!((row0.status, row0.detail.as_str()), (Ok, "none configured"));

    let extra = "compat_tool = \"proton_experimental\"\n";
    write_config(
        &w,
        "",
        &entry("demo-racer", "proton", "~/Games/demo/racer.exe", extra),
    );
    let got = row(&w);
    assert_eq!(got.status, Warn);
    assert_has(
        &got,
        "stream-a/demo-racer: target missing (~/Games/demo/racer.exe)",
    );
    assert!(got.fix.is_none());

    w.home_file("Games/demo/racer.exe", "");
    let got = row(&w);
    assert_eq!((got.status, got.detail.as_str()), (Ok, "1 ready"));

    // A target in the session's own system is not looked for on the host.
    write_config(
        &w,
        "",
        &entry("demo-racer", "native", "/usr/bin/true-not-here", ""),
    );
    assert_eq!(row(&w).status, Ok);
}

#[test]
fn test_games_without_a_home_are_checked_or_not_counted_as_ready() {
    covers!("F-DOC-09");
    let mut w = World::new();
    let target = w.root().join("games/racer.exe");
    let game = |t: &str| {
        entry(
            "demo-racer",
            "proton",
            t,
            "compat_tool = \"proton_experimental\"\n",
        )
    };
    write_config(&w, "", &game(target.to_str().unwrap()));
    w.ctx.paths.home = None;
    // An absolute target is looked at even without a home.
    let got = row(&w);
    assert_eq!(got.status, Warn, "{}", got.detail);
    w.root_file("games/racer.exe", "");
    assert_eq!(row(&w).detail, "1 ready");
    // A `~` target cannot be worked out: not looked at, not ready.
    write_config(&w, "", &game("~/Games/racer.exe"));
    let got = row(&w);
    assert_eq!(got.status, Warn);
    assert!(got.detail.starts_with("could not look"), "{}", got.detail);
}

#[test]
fn test_a_left_out_game_is_named_with_its_reason() {
    covers!("F-DOC-09");
    let w = World::new();
    w.home_file("Games/demo/racer.exe", "");
    let games = format!(
        "{}{}",
        plain(&w, ""),
        entry("sample-quest", "proton", "~/Games/demo/racer.exe", "")
    );
    write_config(&w, "", &games);
    let got = row(&w);
    assert_eq!(got.status, Warn);
    assert_has(
        &got,
        "stream-a/sample-quest: left out, same Steam shortcut as demo-racer",
    );

    // Hidden in the sandbox: nothing of it is reported there.
    write_config(&w, "hidden_games = [\"sample-quest\"]\n", &games);
    assert_eq!(row(&w).status, Ok);
}

#[test]
fn test_a_umu_game_on_a_missing_desktop_prefix_is_named() {
    covers!("F-DOC-09");
    let w = World::new();
    w.home_file("Games/demo/quest.exe", "");
    let games = entry(
        "sample-quest",
        "umu",
        "~/Games/demo/quest.exe",
        "prefix_mode = \"desktop\"\nprefix_path = \"~/Prefixes/quest\"\n",
    );
    write_config(&w, "", &games);
    let got = row(&w);
    assert_eq!(got.status, Warn);
    assert_has(
        &got,
        "stream-a/sample-quest: left out, prefix missing: the desktop prefix folder is not there",
    );
    fs::create_dir_all(w.home().join("Prefixes/quest")).unwrap();
    assert_lacks(&row(&w), "left out");
}

#[test]
fn test_a_missing_folder_is_reported_without_the_target_folder() {
    covers!("F-DOC-09");
    let w = World::new();
    let gone = w.home().join("Extra/demo");
    write_config(&w, "", &plain(&w, "mounts = [\"~/Extra/demo\"]\n"));
    let got = row(&w);
    assert_has(&got, "stream-a/demo-racer: folder missing (~/Extra/demo)");
    fs::create_dir_all(gone).unwrap();
    assert_eq!(row(&w).status, Ok);

    // A missing target says so once, not as a missing folder too.
    write_config(
        &w,
        "",
        &entry("demo-racer", "proton", "~/Nowhere/racer.exe", ""),
    );
    let got = row(&w);
    assert_has(&got, "target missing");
    assert_lacks(&got, "folder missing");
}

#[test]
fn test_a_compat_tool_the_sandbox_lacks_is_reported() {
    covers!("F-DOC-09");
    let w = World::new();
    write_config(
        &w,
        "",
        &plain(&w, &format!("compat_tool = \"{APPID_TOOL}\"\n")),
    );
    let got = row(&w);
    assert_eq!(got.status, Warn);
    assert_has(
        &got,
        "stream-a/demo-racer: compat tool GE-Proton9-20 is not in the sandbox",
    );
    fs::create_dir_all(
        sandbox_home(&w)
            .join(".local/share/Steam/compatibilitytools.d")
            .join(APPID_TOOL),
    )
    .unwrap();
    assert_eq!(row(&w).status, Ok);
}

#[test]
fn test_missing_umu_run_is_read_from_the_image() {
    covers!("F-DOC-09");
    let w = World::new();
    write_config(
        &w,
        "",
        &entry("demo-racer", "umu", "~/Games/demo/racer.exe", ""),
    );
    w.home_file("Games/demo/racer.exe", "");
    w.sim.on(EXISTS, ran(0, ""));
    w.sim.on(INSPECT, ran(0, r#"[{"Config":{"Labels":{}}}]"#));
    let got = row(&w);
    assert_has(
        &got,
        "stream-a/demo-racer: the session image has no umu-run",
    );
    w.sim.on(
        INSPECT,
        ran(
            0,
            r#"[{"Config":{"Labels":{"podstage.umu-version":"1.4.4"}}}]"#,
        ),
    );
    assert_lacks(&row(&w), "umu-run");
    // Silence is no answer, not "no umu".
    w.sim.on(EXISTS, Outcome::NoAnswer);
    let got = row(&w);
    assert_eq!(got.status, Warn);
    assert!(got.detail.starts_with("could not look"), "{}", got.detail);
}

#[test]
fn test_save_findings_are_the_host_folder_and_the_open_conflict() {
    covers!("F-DOC-09");
    let w = World::new();
    let pair = "[[game.saves]]\nhost = \"~/saves/demo\"\nsandbox = \"/home/player/saves/demo\"\n";
    write_config(&w, "", &plain(&w, pair));

    // A missing folder the next start makes: information only.
    let got = row(&w);
    assert_eq!(got.status, Info, "{}", got.detail);
    assert_has(
        &got,
        "stream-a/demo-racer: save folder ~/saves/demo is missing, created",
    );

    // No folder at all.
    w.home_file("saves/demo", "");
    let got = row(&w);
    assert_eq!(got.status, Warn);
    assert_has(&got, "save folder ~/saves/demo is not a folder");

    // An open conflict in the sandbox's vault.
    fs::remove_file(w.home().join("saves/demo")).unwrap();
    fs::create_dir_all(w.home().join("saves/demo")).unwrap();
    assert_eq!(row(&w).status, Ok);
    w.data_file("saves/stream-a/demo-racer/pairs.json", "[{}]");
    w.data_file(
        "saves/stream-a/demo-racer/state.json",
        r#"{"pairs":{"0":{"status":"conflict"}}}"#,
    );
    let got = row(&w);
    assert_eq!(got.status, Warn);
    assert_has(
        &got,
        "stream-a/demo-racer: save conflict open (podstage game saves stream-a demo-racer resolve",
    );
}

#[test]
fn test_take_over_findings() {
    covers!("F-DOC-09");
    let w = World::new();
    write_config(&w, "", &taken(&w, ""));
    let got = row(&w);
    assert_eq!(got.status, Warn);
    assert_has(&got, "stream-a/demo-racer: shared prefix without host_lock");
    write_config(&w, "", &taken(&w, "host_lock = \"racer-desktop\"\n"));
    assert_eq!(row(&w).status, Ok, "{}", row(&w).detail);

    // The sandbox's own prefix: left from before, then used since.
    let own = sandbox_home(&w).join(format!(
        ".local/share/Steam/steamapps/compatdata/{}",
        appid(&w)
    ));
    fs::create_dir_all(own.join("pfx")).unwrap();
    let got = row(&w);
    assert_eq!(got.status, Info, "{}", got.detail);
    assert_has(&got, "left from before the takeover and unused");
    let prefix = w.home().join("prefixes/demo");
    let stamps = sandbox_home(&w).join(".local/share/podstage/own-prefix-stamps.json");
    fs::create_dir_all(stamps.parent().unwrap()).unwrap();
    fs::write(
        &stamps,
        format!(r#"{{"demo-racer":{{"prefix":{prefix:?},"stamp":null}}}}"#),
    )
    .unwrap();
    let got = row(&w);
    assert_eq!(got.status, Warn);
    assert_has(&got, "the sandbox ran its own prefix (compatdata/");
    fs::remove_dir_all(own).unwrap();

    // No pfx in the desktop prefix: the start leaves the game out.
    fs::remove_dir(prefix.join("pfx")).unwrap();
    let got = row(&w);
    assert_has(&got, "stream-a/demo-racer: left out, prefix missing");
}

#[test]
fn test_a_pfx_link_to_its_own_folder_is_a_prefix() {
    covers!("F-DOC-09");
    let w = World::new();
    write_config(&w, "", &taken(&w, ""));
    let prefix = w.home().join("prefixes/demo");
    let pfx = prefix.join("pfx");
    fs::remove_dir(&pfx).unwrap();
    // umu-run writes the link by the folder's path; a switch writes `.`.
    for target in [PathBuf::from("."), prefix.clone()] {
        std::os::unix::fs::symlink(&target, &pfx).unwrap();
        let got = row(&w);
        assert_lacks(&got, "left out");
        // The game's other checks run.
        assert_has(&got, "stream-a/demo-racer: shared prefix without host_lock");
        fs::remove_file(&pfx).unwrap();
    }
    // Any other link is no prefix, a folder behind it or not.
    fs::create_dir_all(w.home().join("prefixes/other/pfx")).unwrap();
    for target in ["../other", "../other/pfx", "sub/.."] {
        std::os::unix::fs::symlink(target, &pfx).unwrap();
        assert_has(&row(&w), "stream-a/demo-racer: left out, prefix missing");
        fs::remove_file(&pfx).unwrap();
    }
}

#[test]
fn test_a_prefix_that_cannot_be_looked_at_is_not_reported_missing() {
    covers!("F-DOC-09");
    let w = World::new();
    write_config(&w, "", &taken(&w, ""));
    let prefix = w.home().join("prefixes/demo");
    let shut = Chmod::set(&prefix, 0o000);
    // A user who reads it anyway (root) cannot make this case.
    let closed = fs::read_dir(&prefix).is_err();
    let got = row(&w);
    drop(shut);
    if closed {
        assert_lacks(&got, "prefix missing");
        assert_has(&got, "stream-a/demo-racer: the prefix cannot be looked at");
    }
}

#[test]
fn test_a_desktop_shortcut_that_is_gone_is_a_note() {
    covers!("F-DOC-09");
    let w = World::new();
    let extra = "host_lock = \"racer-desktop\"\ndesktop_appid = 7\n";
    write_config(&w, "", &taken(&w, extra));
    // Without a desktop Steam nothing says it is gone.
    assert_eq!(row(&w).status, Ok, "{}", row(&w).detail);
    let root = ".local/share/Steam";
    w.home_file(
        &format!("{root}/steamapps/libraryfolders.vdf"),
        "\"libraryfolders\"\n{\n}\n",
    );
    w.home_file(
        &format!("{root}/config/loginusers.vdf"),
        &logins(76_561_197_960_265_730),
    );
    fs::create_dir_all(w.home().join(root).join("userdata/2/config")).unwrap();
    let got = row(&w);
    assert_eq!(got.status, Info, "{}", got.detail);
    assert_has(&got, "stream-a/demo-racer: desktop shortcut 7 is gone");
}

#[test]
fn test_own_file_findings() {
    covers!("F-DOC-09");
    let w = World::new();
    let extra = "mounts = [\"~/Extra:rw\"]\nown_files = [\"~/Extra/demo.ini\"]\n";
    fs::create_dir_all(w.home().join("Extra")).unwrap();
    write_config(&w, "", &plain(&w, extra));
    let got = row(&w);
    assert_eq!(got.status, Warn);
    assert_has(&got, "own file demo.ini is missing on the desktop");
    w.home_file("Extra/demo.ini", "a=1\n");
    let got = row(&w);
    assert_eq!(got.status, Info, "{}", got.detail);
    assert_has(
        &got,
        "own file demo.ini: its copy is made at the next session start",
    );
}

#[test]
fn test_a_game_that_runs_on_the_desktop_is_reported() {
    covers!("F-DOC-09");
    let mut w = World::new();
    write_config(&w, "", &plain(&w, "host_lock = \"racer-desktop\"\n"));
    set_procs(&mut w, &[b"/opt/racer-desktop"]);
    let got = row(&w);
    assert_eq!(got.status, Warn);
    assert_has(
        &got,
        "stream-a/demo-racer: running on the desktop (pid 4242)",
    );
}

#[test]
fn test_games_details_name_no_sandbox_home_and_nothing_is_written() {
    covers!("F-DOC-09", "F-DOC-01");
    let w = World::new();
    write_config(&w, "", &plain(&w, ""));
    let inside = sandbox_home(&w).join("Games/racer.exe");
    let games = format!(
        "{}{}",
        taken(&w, "own_files = [\"~/prefixes/demo/demo.ini\"]\n"),
        entry("sample-quest", "proton", inside.to_str().unwrap(), "")
    );
    write_config(&w, "", &games);
    let before = snapshot(&w.root());
    let got = row(&w);
    assert_eq!(snapshot(&w.root()), before, "the check changed the tree");
    assert_has(
        &got,
        "stream-a/sample-quest: target missing (<sandbox home>)",
    );
    assert_lacks(&got, "stream-a/Games");
    assert_lacks(&got, w.root().to_str().unwrap());
}

#[test]
fn test_compat_tool_of_a_take_over_against_the_desktop() {
    covers!("F-DOC-09");
    let w = World::new();
    let extra = format!(
        "host_lock = \"racer-desktop\"\ndesktop_appid = 7\ncompat_tool = \"{APPID_TOOL}\"\n"
    );
    write_config(&w, "", &taken(&w, &extra));
    let root = ".local/share/Steam";
    w.home_file(
        &format!("{root}/steamapps/libraryfolders.vdf"),
        "\"libraryfolders\"\n{\n}\n",
    );
    w.home_file(
        &format!("{root}/config/loginusers.vdf"),
        &logins(76_561_197_960_265_730),
    );
    w.home_file(
        &format!("{root}/config/config.vdf"),
        "\"InstallConfigStore\"\n{\n\"Software\"\n{\n\"Valve\"\n{\n\"Steam\"\n{\n\
         \"CompatToolMapping\"\n{\n\"7\"\n{\n\"name\" \"proton_experimental\"\n}\n}\n}\n}\n}\n}\n",
    );
    let userdata = w.home().join(root).join("userdata/2/config");
    fs::create_dir_all(&userdata).unwrap();
    fs::write(
        userdata.join("shortcuts.vdf"),
        b"\x00shortcuts\x00\x000\x00\x02appid\x00\x07\x00\x00\x00\x01appname\x00Demo Racer\x00\
          \x01exe\x00\"/games/demo/racer.exe\"\x00\x08\x08\x08",
    )
    .unwrap();
    let got = row(&w);
    assert_eq!(got.status, Warn);
    assert_has(
        &got,
        "stream-a/demo-racer: compat tool GE-Proton9-20 is not on the host",
    );
    assert_has(
        &got,
        "stream-a/demo-racer: the desktop runs it with proton_experimental, the entry with GE-Proton9-20",
    );
    // Installed on the host: only the difference is left.
    fs::create_dir_all(
        w.home()
            .join(root)
            .join("compatibilitytools.d")
            .join(APPID_TOOL),
    )
    .unwrap();
    let got = row(&w);
    assert_lacks(&got, "is not on the host");
    assert_has(&got, "the desktop runs it with");
}
