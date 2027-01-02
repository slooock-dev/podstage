//! `podstage.toml`: what is written, the rules that settle or refuse a
//! value, the experimental registry, revision.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use podstage_core::config::{
    self, Config, EXPERIMENTAL, Experimental, GameKind, PrefixMode, SandboxConfig,
};
use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_proto::{Code, GameId};
use podstage_testkit::{covers, ctx, fields, sid, write_config};

fn text(ctx: &Ctx) -> String {
    fs::read_to_string(ctx.paths.config_file()).unwrap()
}

/// The key `text` is refused for at load.
fn refused_key(text: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    write_config(&ctx, text);
    let e = config::load(&ctx).unwrap_err();
    assert_eq!(e.code, Code::ConfigInvalid, "{text}: {e}");
    let keys = fields(&e);
    assert_eq!(keys.len(), 1, "{text}: {e}");
    keys[0].clone()
}

/// Every key off its default, `guide_hold_ms = 0` among them.
const FULL: &str = r#"schema = 1

[host]
name = "podstage-two"
port_base = 48989
max_sessions = 2
same_account = true
close_desktop_steam = false
close_desktop_steam_remote = true
mouse_keyboard = false
perf_metrics = false
session_lan = false
guide_hold_ms = 0
preview_keep_last = false
steam_library = "/srv/steam-library"

[web]
lan = false
port = 47900
access_requests = false

[app]
language = "de"
sandbox_root = "/srv/podstage/homes"
game_dirs = ["/srv/games", "~/Games"]
tray_load = "window"
login_start_offered = true

[experimental]
hdr = true

[[sandbox]]
name = "stream-a"
home = "/srv/sandboxes/stream-a"
resolution = "1440p60"
dynamic_resolution = false
port_base = 47989
apps = [1000010, 1000020]
preview_interval_s = 5
extra_mounts = ["/srv/media", "/srv/mods:rw"]
library_rw = true
steam = false
surface = "podstage"
autostart_game = "example-game"
hidden_games = ["demo-racer"]
fec_percent = 20
keyboard_layout = "de"
keyboard_variant = "nodeadkeys"
disconnect_grace_min = 3

[[sandbox]]
name = "stream-b"
port_base = 48289

[[game]]
id = "example-game"
name = "Example Game"
kind = "proton"
target = "/srv/games/example/Example.exe"
args = "-windowed"
workdir = "/srv/games/example"
compat_tool = "GE-Proton9-20"
prefix_mode = "parallel"
mounts = ["/srv/games/shared"]
host_lock = "Example\\.exe"
own_files = ["/srv/games/example/settings.ini"]
desktop_appid = 3000000001
source = "manual"
source_ref = "ref-1"
proton_drift_ok = true
save_sync = false

[game.env]
DXVK_HUD = "fps"

[game.art]
grid = "example-grid.png"
icon = "example-icon.png"

[[game.saves]]
host = "/srv/saves/example"
sandbox = "${PREFIX}/drive_c/saves"

[[game.saves]]
host = "/srv/saves/example-cloud"

[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/run.sh"
prefix_mode = "none"

[[game]]
id = "sample-quest"
name = "Sample Quest"
kind = "proton"
target = "/srv/games/quest/Quest.exe"
compat_tool = "proton_experimental"
prefix_mode = "desktop"
prefix_path = "~/desktop/compatdata/4242"
desktop_appid = 4242
"#;

#[test]
fn test_scalar_fields_round_trip_and_the_written_form_is_stable() {
    covers!("R-CFG-05", "T-CFG-07");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    write_config(&ctx, FULL);
    let read = config::load(&ctx).unwrap();
    assert_eq!(read.host.guide_hold_ms, 0);
    assert!(!read.host.mouse_keyboard);
    assert_eq!(read.web.lan, Some(false));
    assert!(read.experimental.contains("hdr"));
    assert_eq!(
        read.sandboxes[1],
        SandboxConfig::new(sid("stream-b"), 48289)
    );
    assert_eq!(read.games[0].kind, GameKind::Proton);
    assert_eq!(read.games[0].prefix_mode, PrefixMode::Parallel);
    assert_eq!(read.games[0].saves[1].sandbox, "");
    assert!(read.games[1].save_sync);
    assert_eq!(read.games[2].prefix_mode, PrefixMode::Desktop);
    assert_eq!(read.games[2].prefix_path, "~/desktop/compatdata/4242");
    // The first update writes this program's form of the same config.
    config::update(&ctx, |_| Ok(())).unwrap();
    let written = text(&ctx);
    assert_eq!(config::load(&ctx).unwrap(), read);
    assert!(written.starts_with("schema = 1\n\n[host]\n"), "{written}");
    assert!(written.contains("guide_hold_ms = 0\n"));
    assert!(written.contains("mouse_keyboard = false\n"), "{written}");
    assert!(written.contains("[experimental]\nhdr = true\n"));
    // A sandbox writes every key, a game only what differs.
    let b = written.split("name = \"stream-b\"").nth(1).unwrap();
    assert!(b.contains("home = \"\""), "{written}");
    assert!(b.contains("disconnect_grace_min = 10"));
    assert!(written.contains("prefix_path = \"~/desktop/compatdata/4242\"\n"));
    let racer = written.split("id = \"demo-racer\"").nth(1).unwrap();
    assert!(!racer.contains("save_sync"));
    assert!(!racer.contains("args"));
    // Loaded and updated with no change, the bytes stay.
    for _ in 0..2 {
        config::update(&ctx, |_| Ok(())).unwrap();
        assert_eq!(text(&ctx), written);
    }
    // A key back at its default leaves the file; an empty table goes.
    // `app.language` stays, also at `auto`.
    config::update(&ctx, |c| {
        c.host = Default::default();
        c.app = Default::default();
        c.experimental.clear();
        Ok(())
    })
    .unwrap();
    let now = text(&ctx);
    assert!(!now.contains("[host]"), "{now}");
    assert!(!now.contains("guide_hold_ms"));
    assert!(!now.contains("[experimental]"));
    assert!(now.contains("[web]\nlan = false\n"));
    assert!(
        now.contains("[app]\nlanguage = \"auto\"\n\n[[sandbox]]"),
        "{now}"
    );
    // A key written with its default value is dropped at the next write;
    // the language is kept.
    write_config(
        &ctx,
        "schema = 1\n[host]\nmax_sessions = 3\n[app]\nlanguage = \"auto\"\ntray_load = \"always\"\n",
    );
    config::update(&ctx, |_| Ok(())).unwrap();
    assert_eq!(text(&ctx), "schema = 1\n\n[app]\nlanguage = \"auto\"\n");
}

#[test]
fn test_ask_resolution_is_never_dynamic() {
    covers!("R-CFG-08");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    write_config(
        &ctx,
        "schema = 1\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\
         resolution = \"ask\"\ndynamic_resolution = true\n",
    );
    let cfg = config::load(&ctx).unwrap();
    assert!(!cfg.sandboxes[0].dynamic_resolution);
    config::update(&ctx, |c| {
        c.sandboxes.push(SandboxConfig {
            resolution: "ask".to_owned(),
            ..SandboxConfig::new(sid("stream-b"), 48289)
        });
        Ok(())
    })
    .unwrap();
    let cfg = config::load(&ctx).unwrap();
    assert!(!cfg.sandboxes[1].dynamic_resolution);
    assert!(text(&ctx).contains("resolution = \"ask\"\ndynamic_resolution = false\n"));
}

#[test]
fn test_names_and_ids_are_checked_as_they_are_read() {
    covers!("R-CFG-13");
    let sandbox =
        |name: &str| format!("schema = 1\n[[sandbox]]\nname = {name:?}\nport_base = 47989\n");
    let long = "a".repeat(65);
    for bad in [
        "_runtime",
        "_shared",
        "stream/a",
        "",
        "-stream",
        "stream a",
        "stream-a\n",
        &long,
    ] {
        assert_eq!(refused_key(&sandbox(bad)), "sandbox[0].name", "{bad:?}");
    }
    let game = |id: &str| {
        format!(
            "schema = 1\n[[game]]\nid = {id:?}\nname = \"Example Game\"\nkind = \"native\"\n\
             target = \"/srv/games/example/run.sh\"\nprefix_mode = \"none\"\n"
        )
    };
    let long = "a".repeat(64);
    for bad in ["Example-Game", "example_game", "-example", "", &long] {
        assert_eq!(refused_key(&game(bad)), "game[0].id", "{bad:?}");
    }
    let named = format!("{}hidden_games = [\"Demo\"]\n", sandbox("stream-a"));
    assert_eq!(refused_key(&named), "sandbox[0].hidden_games[0]");
    let named = format!("{}autostart_game = \"Demo\"\n", sandbox("stream-a"));
    assert_eq!(refused_key(&named), "sandbox[0].autostart_game");
    let none = format!("{}autostart_app = 0\n", sandbox("stream-a"));
    assert_eq!(refused_key(&none), "sandbox[0].autostart_app");
    let both = "schema = 1\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\
                autostart_game = \"example-game\"\nautostart_app = 1001\n\
                [[game]]\nid = \"example-game\"\nname = \"Example Game\"\nkind = \"native\"\n\
                target = \"/srv/games/example/run.sh\"\nprefix_mode = \"none\"\n";
    assert_eq!(refused_key(both), "sandbox[0].autostart_app");
    // Underscores are fine in a sandbox name past its first character.
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    write_config(&ctx, &sandbox("stream_a"));
    assert_eq!(
        config::load(&ctx).unwrap().sandboxes[0].name,
        sid("stream_a")
    );
}

#[test]
fn test_experimental_registry() {
    covers!("F-CFG-08");
    assert_eq!(
        EXPERIMENTAL,
        [Experimental {
            key: "hdr",
            env: "PS_HDR"
        }]
    );
    let mut cfg = Config::default();
    assert_eq!(cfg.experimental_env(), BTreeMap::new());
    cfg.experimental.insert("hdr".to_owned());
    assert_eq!(
        cfg.experimental_env(),
        BTreeMap::from([("PS_HDR".to_owned(), "enabled".to_owned())])
    );
    cfg.experimental.insert("nope".to_owned());
    assert_eq!(fields(&cfg.validate().unwrap_err()), ["experimental.nope"]);
    // Off is the default: read as absent, not written.
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    write_config(&ctx, "schema = 1\n[experimental]\nhdr = false\n");
    assert!(config::load(&ctx).unwrap().experimental.is_empty());
    config::update(&ctx, |_| Ok(())).unwrap();
    assert_eq!(text(&ctx), "schema = 1\n\n[app]\nlanguage = \"auto\"\n");
}

#[test]
fn test_revision_changes_with_every_content_change() {
    covers!("F-CFG-09");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    // No file: the old config decides the seed, so it moves the revision.
    let none = config::revision(&ctx);
    fs::create_dir_all(&ctx.paths.config_dir).unwrap();
    fs::write(ctx.paths.old_config_file(), "").unwrap();
    let old = config::revision(&ctx);
    assert_ne!(none, old);
    fs::remove_file(ctx.paths.old_config_file()).unwrap();
    assert_eq!(config::revision(&ctx), none);
    // Same size, written within one clock tick: still a new revision.
    let mut seen = vec![none];
    for port in [47900, 47901, 47902, 47903, 47904] {
        config::update(&ctx, |c| {
            c.web.port = port;
            Ok(())
        })
        .unwrap();
        let now = config::revision(&ctx);
        assert!(!seen.contains(&now), "{port}");
        seen.push(now);
    }
    // Equal content, equal revision.
    let last = text(&ctx);
    write_config(&ctx, &last);
    assert_eq!(config::revision(&ctx), *seen.last().unwrap());
    write_config(&ctx, &last.replace("47904", "47903"));
    assert_eq!(config::revision(&ctx), seen[seen.len() - 2]);
    // A file that cannot be read is a revision of its own.
    fs::remove_file(ctx.paths.config_file()).unwrap();
    fs::create_dir(ctx.paths.config_file()).unwrap();
    assert!(!seen.contains(&config::revision(&ctx)));
    assert_eq!(config::load(&ctx).unwrap_err().code, Code::Internal);
}

#[test]
fn test_a_game_writes_its_keys_without_a_default() {
    covers!("R-CFG-05");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    config::update(&ctx, |c| {
        c.sandboxes.clear();
        c.games.push(config::RawGame {
            prefix_base: Default::default(),
            id: GameId::parse("sample-quest").unwrap(),
            name: "Sample Quest".to_owned(),
            kind: GameKind::Umu,
            target: "/srv/games/quest/Quest.exe".to_owned(),
            args: String::new(),
            workdir: String::new(),
            env: BTreeMap::new(),
            compat_tool: String::new(),
            prefix_mode: PrefixMode::Shared,
            prefix_path: String::new(),
            mounts: Vec::new(),
            art: Default::default(),
            host_lock: String::new(),
            saves: Vec::new(),
            own_files: Vec::new(),
            desktop_appid: 0,
            source: String::new(),
            source_ref: String::new(),
            proton_drift_ok: false,
            save_sync: true,
        });
        Ok(())
    })
    .unwrap();
    assert_eq!(
        text(&ctx),
        "schema = 1\n\n[host]\nclose_desktop_steam = false\n\n[app]\nlanguage = \"auto\"\n\n\
         [[game]]\nid = \"sample-quest\"\nname = \"Sample Quest\"\nkind = \"umu\"\ntarget = \"/srv/games/quest/Quest.exe\"\nprefix_mode = \"shared\"\n"
    );
}

/// A sandbox HOME at the host home or above it would run the sandbox on
/// the desktop Steam's folders: refused at load and at write, in every
/// spelling, a link to the home included.
#[test]
fn test_a_sandbox_home_is_never_the_host_home_or_above_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // `<root>/home` links to `<root>/var/home`, as `/home` on some hosts.
    let real = root.join("var/home/user1");
    let link = root.join("home/user1");
    fs::create_dir_all(real.join("podstage/homes/stream-b")).unwrap();
    std::os::unix::fs::symlink(root.join("var/home"), root.join("home")).unwrap();
    let s = |p: &Path| p.to_str().unwrap().to_owned();
    let over = [
        "~".to_owned(),
        "~/".to_owned(),
        s(&real),
        s(&link),
        format!("{}/", s(&link)),
        s(&real.join("podstage/..")),
        s(&root.join("var/home")),
        s(&root.join("home")),
        "/".to_owned(),
    ];
    let below = [
        "~/podstage/homes/stream-a".to_owned(),
        s(&link.join("podstage/homes/stream-b")),
        s(&root.join("var/home/user2")),
        "stream-a".to_owned(),
    ];
    let home_of = |ctx: &Ctx, home: &str| {
        config::update(ctx, |c| {
            c.sandboxes = vec![SandboxConfig {
                home: home.to_owned(),
                ..SandboxConfig::new(sid("stream-a"), 48989)
            }];
            Ok(())
        })
    };
    for host in [&real, &link] {
        let ctx = Ctx::system(Paths {
            home: Some(host.clone()),
            ..Paths::under(root)
        });
        for home in &over {
            let e = home_of(&ctx, home).unwrap_err();
            assert_eq!(e.code, Code::Invalid, "{home}: {e}");
            assert_eq!(fields(&e), ["sandbox[0].home"], "{home}: {e}");
            assert!(e.detail.contains("home directory"), "{e}");
            assert!(!e.detail.contains(&s(root)), "{e}");
        }
        for home in &below {
            home_of(&ctx, home).unwrap_or_else(|e| panic!("{home}: {e}"));
        }
        // At load: the file keeps the sandbox, the program refuses it.
        write_config(
            &ctx,
            &format!(
                "schema = 1\n[[sandbox]]\nname = \"stream-a\"\nport_base = 48989\nhome = \"{}\"\n",
                s(&link)
            ),
        );
        let e = config::load(&ctx).unwrap_err();
        assert_eq!(e.code, Code::ConfigInvalid, "{e}");
        assert_eq!(fields(&e), ["sandbox[0].home"], "{e}");
        let message = e.extra["fields"]["sandbox[0].home"].as_str().unwrap();
        assert!(!message.contains(&s(root)), "{message}");
        fs::remove_file(ctx.paths.config_file()).unwrap();
    }
}
