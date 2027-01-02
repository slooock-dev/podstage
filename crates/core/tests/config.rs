//! `podstage.toml`: strict load, the seed, the locked update, the output
//! form. The two-process test re-runs this test binary as a writer
//! (`config_helper_process`).

use std::cell::Cell;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use podstage_core::config::{self, Config, HostConfig, SandboxConfig};
use podstage_core::error::Error;
use podstage_core::fsx;
use podstage_core::locks;
use podstage_core::run::{Caller, Ctx};
use podstage_proto::{Code, GameId};
use podstage_testkit::{covers, ctx, fields, sid, write_config};

#[path = "config/desktop_steam.rs"]
mod desktop_steam;
#[path = "config/host_name.rs"]
mod host_name;
#[path = "config/ports.rs"]
mod ports;

const HELPER_ENV: &str = "PODSTAGE_TEST_CONFIG_HELPER";

fn bytes(ctx: &Ctx) -> Vec<u8> {
    fs::read(ctx.paths.config_file()).unwrap()
}

/// Loads `text` and expects `ConfigInvalid` naming exactly `key`, in the
/// fields and in the detail. The file is left as it was, and an update
/// refuses it without calling its function.
fn refused(text: &str, key: &str) -> Error {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    write_config(&ctx, text);
    let e = config::load(&ctx).unwrap_err();
    assert_eq!(e.code, Code::ConfigInvalid, "{text}: {e}");
    assert_eq!(fields(&e), [key], "{text}: {e}");
    assert!(e.detail.contains(key), "{e}");
    let file = ctx.paths.config_file();
    assert_eq!(e.extra["path"], file.to_str().unwrap());
    let called = Cell::new(false);
    let again = config::update(&ctx, |_| {
        called.set(true);
        Ok(())
    })
    .unwrap_err();
    assert_eq!(again.code, Code::ConfigInvalid);
    assert!(!called.get());
    assert_eq!(bytes(&ctx), text.as_bytes());
    e
}

const SANDBOX_A: &str = "[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n";

const GAME: &str = "[[game]]\nid = \"example-game\"\nname = \"Example Game\"\n\
                    kind = \"proton\"\ntarget = \"/srv/games/example/Example.exe\"\n\
                    compat_tool = \"GE-Proton9-20\"\nprefix_mode = \"shared\"\n";

#[test]
fn test_wrong_type_names_the_key() {
    covers!("F-CFG-01", "R-CFG-04", "R-CFG-03");
    refused(
        "schema = 1\n[host]\nport_base = \"47989\"\n",
        "host.port_base",
    );
    refused("schema = 1\n[host]\nname = 5\n", "host.name");
    refused(
        "schema = 1\n[host]\nmax_sessions = -1\n",
        "host.max_sessions",
    );
    refused("schema = 1\n[web]\nport = true\n", "web.port");
    refused("schema = 1\n[web]\nport = 70000\n", "web.port");
    refused(
        "schema = 1\n[app]\ngame_dirs = \"/srv/games\"\n",
        "app.game_dirs",
    );
    refused("schema = 1\n[app]\nlanguage = \"fr\"\n", "app.language");
    refused(
        "schema = 1\n[[sandbox]]\nname = 5\nport_base = 47989\n",
        "sandbox[0].name",
    );
    refused(
        &format!(
            "schema = 1\n{SANDBOX_A}[[sandbox]]\nname = \"stream-b\"\nport_base = \"48289\"\n"
        ),
        "sandbox[1].port_base",
    );
    refused(
        &format!("schema = 1\n{SANDBOX_A}apps = [1000010, \"x\"]\n"),
        "sandbox[0].apps[1]",
    );
    refused(
        &format!("schema = 1\n{GAME}desktop_appid = \"12\"\n"),
        "game[0].desktop_appid",
    );
    refused(
        &format!("schema = 1\n{}", GAME.replace("\"proton\"", "\"wine\"")),
        "game[0].kind",
    );
    // A key without a default is named where it is missing.
    refused(
        &format!("schema = 1\n{SANDBOX_A}[[sandbox]]\nname = \"stream-b\"\n"),
        "sandbox[1].port_base",
    );
    refused(
        &format!("schema = 1\n{}", GAME.replace("kind = \"proton\"\n", "")),
        "game[0].kind",
    );
    refused(
        &format!("schema = 1\n{GAME}[[game.saves]]\nsandbox = \"/srv/saves\"\n"),
        "game[0].saves[0].host",
    );
    // Not a TOML file at all: refused with its position, never read as
    // the defaults.
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    write_config(&ctx, "schema = 1\n[host\n");
    let e = config::load(&ctx).unwrap_err();
    assert_eq!(e.code, Code::ConfigInvalid);
    assert!(e.detail.contains("line 2"), "{e}");
    assert_eq!(bytes(&ctx), b"schema = 1\n[host\n");
}

#[test]
fn test_unknown_key_refuses_and_names_it() {
    covers!("F-CFG-01", "R-CFG-04");
    refused("schema = 1\nnope = 1\n", "nope");
    refused("schema = 1\n[host]\nnope = 1\n", "host.nope");
    refused("schema = 1\n[web]\nbind = \"lan\"\n", "web.bind");
    refused(
        &format!(
            "schema = 1\n{SANDBOX_A}[[sandbox]]\nname = \"stream-b\"\nport_base = 48289\nbackend = \"x\"\n"
        ),
        "sandbox[1].backend",
    );
    refused(
        &format!("schema = 1\n{GAME}[[game.saves]]\nhost = \"/srv/saves\"\nmirror = true\n"),
        "game[0].saves[0].mirror",
    );
    refused(
        &format!("schema = 1\n{GAME}[game.art]\nbanner = \"b.png\"\n"),
        "game[0].art.banner",
    );
    refused(
        "schema = 1\n[experimental]\nnope = true\n",
        "experimental.nope",
    );
    // A key nobody knows stays refused when it is off.
    refused(
        "schema = 1\n[experimental]\nnope = false\n",
        "experimental.nope",
    );
}

/// A setting podstage no longer has takes no other with it: the file loads,
/// and the next write drops the key.
#[test]
fn test_a_retired_setting_is_dropped() {
    covers!("F-CFG-01", "R-CFG-04");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let kept = "schema = 1\n[host]\nmax_sessions = 5\nmouse_keyboard = false\n";
    write_config(&ctx, &format!("{kept}{SANDBOX_A}"));
    let want = config::load(&ctx).unwrap();
    for value in ["true", "false", "\"x\""] {
        write_config(&ctx, &format!("{kept}direct_start = {value}\n{SANDBOX_A}"));
        assert_eq!(config::load(&ctx).unwrap(), want, "{value}");
    }
    config::update(&ctx, |cfg| {
        cfg.host.max_sessions = 4;
        Ok(())
    })
    .unwrap();
    let written = String::from_utf8(bytes(&ctx)).unwrap();
    assert!(!written.contains("direct_start"), "{written}");
    assert!(written.contains("max_sessions = 4\n"), "{written}");
    assert!(written.contains("mouse_keyboard = false\n"), "{written}");
    // Elsewhere the key was never one.
    refused(
        "schema = 1\n[web]\ndirect_start = true\n",
        "web.direct_start",
    );
}

#[test]
fn test_string_false_is_not_a_bool() {
    covers!("R-CFG-04");
    refused(
        "schema = 1\n[host]\nmouse_keyboard = \"false\"\n",
        "host.mouse_keyboard",
    );
    refused(
        "schema = 1\n[host]\nclose_desktop_steam = 0\n",
        "host.close_desktop_steam",
    );
    refused("schema = 1\n[web]\nlan = \"false\"\n", "web.lan");
    refused(
        "schema = 1\n[experimental]\nhdr = \"true\"\n",
        "experimental.hdr",
    );
    refused(
        &format!("schema = 1\n{SANDBOX_A}steam = \"false\"\n"),
        "sandbox[0].steam",
    );
    refused(
        &format!("schema = 1\n{GAME}save_sync = 1\n"),
        "game[0].save_sync",
    );
    // And no bool where a number belongs.
    refused(
        "schema = 1\n[host]\nguide_hold_ms = true\n",
        "host.guide_hold_ms",
    );
}

#[test]
fn test_other_schema_refuses() {
    covers!("T-CFG-06");
    // A newer program's file: refused as newer, not for the key it added.
    let e = refused("schema = 2\n[future]\nkey = 1\n", "schema");
    assert!(e.detail.contains("newer"), "{e}");
    refused("schema = 0\n", "schema");
    refused("schema = \"1\"\n", "schema");
    refused("schema = true\n", "schema");
    refused("[host]\nname = \"podstage\"\n", "schema");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    write_config(&ctx, "schema = 1\n");
    assert_eq!(config::load(&ctx).unwrap(), Config::default());
}

/// The seed as this program writes it: the desktop Steam left open,
/// `app.language` and every sandbox key.
const SEED_FILE: &str = r#"schema = 1

[host]
close_desktop_steam = false

[app]
language = "auto"

[[sandbox]]
name = "sandbox-steam"
home = ""
resolution = "1080p60"
dynamic_resolution = true
port_base = 47989
apps = []
preview_interval_s = 10
extra_mounts = []
library_rw = false
steam = true
surface = "bigpicture"
autostart_game = ""
hidden_games = []
fec_percent = -1
keyboard_layout = ""
keyboard_variant = ""
disconnect_grace_min = 10
"#;

#[test]
fn test_no_file_gives_defaults_and_the_seed() {
    covers!("F-CFG-01", "F-CFG-03", "T-CFG-10");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let cfg = config::load(&ctx).unwrap();
    let seed = SandboxConfig {
        resolution: "1080p60".to_owned(),
        ..SandboxConfig::new(sid("sandbox-steam"), 47989)
    };
    assert_eq!(
        cfg,
        Config {
            host: HostConfig {
                close_desktop_steam: false,
                ..HostConfig::default()
            },
            sandboxes: vec![seed],
            ..Config::default()
        }
    );
    // Moonlight hides a name with an underscore.
    assert!(!cfg.sandboxes[0].name.as_str().contains('_'));
    assert_eq!(cfg.web.lan, None);
    // Loading writes nothing; the first update writes the seed.
    assert!(!ctx.paths.config_dir.exists());
    config::update(&ctx, |_| Ok(())).unwrap();
    assert_eq!(String::from_utf8(bytes(&ctx)).unwrap(), SEED_FILE);
    assert_eq!(config::load(&ctx).unwrap(), cfg);
    // An existing file without sandboxes is no new install.
    write_config(&ctx, "schema = 1\n");
    let cfg = config::load(&ctx).unwrap();
    assert!(cfg.sandboxes.is_empty());
    assert_eq!(cfg.web.lan, None);
}

#[test]
fn test_old_config_present_seeds_nothing() {
    covers!("F-CFG-03");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    assert!(!config::old_config_present(&ctx));
    let old = ctx.paths.old_config_file();
    fs::create_dir_all(&ctx.paths.config_dir).unwrap();
    fs::write(&old, "[[sessions]]\nname = \"stream-a\"\n").unwrap();
    fs::set_permissions(&old, fs::Permissions::from_mode(0o000)).unwrap();
    let before = fs::metadata(&old).unwrap();
    assert!(config::old_config_present(&ctx));
    let cfg = config::load(&ctx).unwrap();
    assert!(cfg.sandboxes.is_empty());
    config::update(&ctx, |_| Ok(())).unwrap();
    assert_eq!(bytes(&ctx), b"schema = 1\n\n[app]\nlanguage = \"auto\"\n");
    let after = fs::metadata(&old).unwrap();
    assert_eq!(after.mode(), before.mode());
    assert_eq!(after.modified().unwrap(), before.modified().unwrap());
    assert_eq!(after.ino(), before.ino());
    fs::set_permissions(&old, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        fs::read(&old).unwrap(),
        b"[[sessions]]\nname = \"stream-a\"\n"
    );
}

/// Appends `count` game dirs tagged `tag` in a second process, once the
/// `go` file exists; run only that way, a no-op without its variable.
#[test]
#[ignore = "a helper process of the config tests"]
fn config_helper_process() {
    let Some(spec) = std::env::var_os(HELPER_ENV) else {
        return;
    };
    let spec = spec.into_string().unwrap();
    let lines: Vec<&str> = spec.lines().collect();
    let [root, tag, count, go] = lines[..] else {
        panic!("bad helper spec {spec:?}");
    };
    let ctx = ctx(Path::new(root));
    let deadline = podstage_testkit::wait::deadline();
    while !Path::new(go).exists() {
        assert!(Instant::now() < deadline, "never started");
        thread::sleep(Duration::from_millis(5));
    }
    for i in 0..count.parse::<u32>().unwrap() {
        config::update(&ctx, |c| {
            c.app.game_dirs.push(format!("/srv/games/{tag}-{i:02}"));
            Ok(())
        })
        .unwrap();
    }
}

fn writer(root: &Path, tag: &str, count: u32, go: &Path) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "config::config_helper_process",
            "--include-ignored",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env(
            HELPER_ENV,
            format!("{}\n{tag}\n{count}\n{}", root.display(), go.display()),
        )
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn test_two_processes_update_without_a_lost_write() {
    covers!("F-CFG-02", "R-CFG-01", "T-CFG-11");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let go = root.join("go");
    let children: Vec<Child> = ["a", "b"]
        .iter()
        .map(|t| writer(root, t, 20, &go))
        .collect();
    fs::write(&go, "go").unwrap();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    let dirs = config::load(&ctx(root)).unwrap().app.game_dirs;
    assert_eq!(dirs.len(), 40, "{dirs:?}");
    for tag in ["a", "b"] {
        let mine: Vec<String> = dirs
            .iter()
            .filter(|d| d.contains(&format!("/{tag}-")))
            .cloned()
            .collect();
        let want: Vec<String> = (0..20)
            .map(|i| format!("/srv/games/{tag}-{i:02}"))
            .collect();
        assert_eq!(mine, want);
    }
}

#[test]
fn test_interrupted_config_write_keeps_the_old_file() {
    covers!("R-CFG-02");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    config::update(&ctx, |c| {
        c.host.max_sessions = 2;
        Ok(())
    })
    .unwrap();
    let old = bytes(&ctx);
    let mut failed = 0;
    for n in 1..100 {
        fs::write(ctx.paths.config_file(), &old).unwrap();
        fsx::failpoint::arm(n);
        let done = config::update(&ctx, |c| {
            c.host.max_sessions = 5;
            Ok(())
        });
        fsx::failpoint::disarm();
        let now = config::load(&ctx).unwrap().host.max_sessions;
        let mut left: Vec<String> = fs::read_dir(&ctx.paths.config_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["podstage.toml", "podstage.toml.lock"], "step {n}");
        if done.is_ok() {
            assert_eq!(now, 5);
            break;
        }
        failed += 1;
        // Only the folder sync after the rename leaves the new content.
        if now == 2 {
            assert_eq!(bytes(&ctx), old, "step {n}");
        } else {
            assert_eq!((n, now), (5, 5));
        }
    }
    // Create, write, sync the file, rename, sync the folder.
    assert_eq!(failed, 5);
}

#[test]
fn test_update_validates_before_writing() {
    covers!("F-CFG-02", "R-CFG-02");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    write_config(&ctx, &format!("schema = 1\n{SANDBOX_A}{GAME}"));
    let before = bytes(&ctx);
    // A failing function writes nothing; its error comes through.
    let e = config::update(&ctx, |c| -> Result<(), Error> {
        c.host.max_sessions = 7;
        Err(Error::new(Code::NotFound, "no such thing"))
    })
    .unwrap_err();
    assert_eq!(
        (e.code, e.detail.as_str()),
        (Code::NotFound, "no such thing")
    );
    assert_eq!(bytes(&ctx), before);
    // An invalid result is refused with every problem, nothing written.
    let e = config::update(&ctx, |c| {
        c.host.max_sessions = 0;
        let copy = c.sandboxes[0].clone();
        c.sandboxes.push(copy);
        c.sandboxes[0].hidden_games = vec![GameId::parse("sample-quest").unwrap()];
        c.sandboxes[0].autostart_game = Some(GameId::parse("demo-racer").unwrap());
        Ok(())
    })
    .unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    assert_eq!(
        fields(&e),
        [
            "host.max_sessions",
            "sandbox[0].autostart_game",
            "sandbox[0].hidden_games[0]",
            "sandbox[1].name",
            "sandbox[1].port_base",
        ]
    );
    assert_eq!(bytes(&ctx), before);
    // The same rules hold for a config in memory.
    let mut cfg = config::load(&ctx).unwrap();
    assert_eq!(cfg.validate(), Ok(()));
    cfg.sandboxes[0].hidden_games = vec![GameId::parse("example-game").unwrap()];
    assert_eq!(cfg.validate(), Ok(()));
    cfg.experimental.insert("nope".to_owned());
    assert_eq!(fields(&cfg.validate().unwrap_err()), ["experimental.nope"]);
}

#[test]
fn test_lock_busy_after_5s() {
    covers!("F-CFG-02", "T-CFG-11");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    config::update(&ctx, |_| Ok(())).unwrap();
    let before = bytes(&ctx);
    let lock = ctx.paths.config_dir.join("podstage.toml.lock");
    let held = locks::file_lock(&lock, Duration::ZERO).unwrap();
    let called = Cell::new(false);
    let start = Instant::now();
    let e = config::update(&ctx, |c| {
        called.set(true);
        c.host.max_sessions = 9;
        Ok(())
    })
    .unwrap_err();
    let waited = start.elapsed();
    assert_eq!(e.code, Code::Busy);
    assert!(!called.get());
    assert!(waited >= Duration::from_secs(5), "{waited:?}");
    assert!(waited < Duration::from_secs(8), "{waited:?}");
    assert_eq!(bytes(&ctx), before);
    // A holder that lets go within the wait is waited for.
    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(500));
        drop(held);
    });
    config::update(&ctx, |c| {
        c.host.max_sessions = 9;
        Ok(())
    })
    .unwrap();
    release.join().unwrap();
    assert_eq!(config::load(&ctx).unwrap().host.max_sessions, 9);
    assert!(lock.exists());
}

#[test]
fn test_host_name_with_underscore_refused() {
    covers!("F-CFG-07", "R-SET-11");
    refused("schema = 1\n[host]\nname = \"pod_stage\"\n", "host.name");
    refused("schema = 1\n[host]\nname = \"\"\n", "host.name");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    config::update(&ctx, |_| Ok(())).unwrap();
    let before = bytes(&ctx);
    let e = config::update(&ctx, |c| {
        c.host.name = Some("pod_stage".to_owned());
        Ok(())
    })
    .unwrap_err();
    assert_eq!(
        (e.code, fields(&e)),
        (Code::Invalid, vec!["host.name".to_owned()])
    );
    let mut patch = podstage_core::ops::settings::SettingsPatch::default();
    patch.host.name = Some("pod_stage".to_owned());
    let e = podstage_core::ops::settings::patch(&ctx, Caller::Local, patch.clone()).unwrap_err();
    assert_eq!(
        (e.code, fields(&e)),
        (Code::Invalid, vec!["host.name".to_owned()])
    );
    assert_eq!(bytes(&ctx), before);
    patch.host.name = Some("podstage-two".to_owned());
    let now = podstage_core::ops::settings::patch(&ctx, Caller::Local, patch.clone()).unwrap();
    assert_eq!(now.host_name, "podstage-two");
    // An empty name in a patch is the machine's: the key leaves the file.
    patch.host.name = Some(String::new());
    let now = podstage_core::ops::settings::patch(&ctx, Caller::Local, patch).unwrap();
    assert_eq!(now.host.name, None);
    assert_eq!(now.host_name, HostConfig::default().name_in_use(&ctx));
    assert_eq!(config::load(&ctx).unwrap().host.name, None);
    assert!(
        !String::from_utf8(bytes(&ctx))
            .unwrap()
            .contains("podstage-two")
    );
}
