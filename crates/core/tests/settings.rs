//! `ops::settings`: what every surface shows and changes of `[host]`,
//! `[web]`, `[app]` and `[experimental]`.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::Arc;

use podstage_core::config::{self, HostConfig, Language, TrayLoad, WebConfig};
use podstage_core::error::Error;
use podstage_core::ops::settings::{self, AppSettings, SettingsPatch};
use podstage_core::paths::Paths;
use podstage_core::run::{Caller, Ctx};
use podstage_core::steam::shared::{self, Place};
use podstage_core::sys::Clock;
use podstage_proto::Code;
use podstage_proto::api::{AppImageState, LoginStart};
use podstage_testkit::{FakeProcs, FakeRun, FixedClock, covers, ctx};

/// A context whose programs are the testkit's, with a program file: a
/// LAN switch syncs the user unit through `systemctl --user`.
fn ctx_with_unit(root: &Path) -> (Arc<FakeRun>, Ctx) {
    let run = Arc::new(FakeRun::new());
    run.on("systemctl", ["--user"]).ok("");
    let mut paths = Paths::under(root);
    let exe = root.join("bin/podstage");
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(&exe, "").unwrap();
    paths.exe = Some(exe);
    let ctx = Ctx {
        paths,
        run: run.clone(),
        procs: Arc::new(FakeProcs::new()),
        clock: Arc::new(FixedClock::new()) as Arc<dyn Clock>,
    };
    (run, ctx)
}

/// A temp folder whose path has no dot folder in it (`tempdir()` names
/// its folders `.tmp...`, which the game dir rule would refuse).
fn plain_dir() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("cfg").tempdir().unwrap()
}

fn fields(e: &Error) -> BTreeMap<String, String> {
    e.extra
        .get("fields")
        .and_then(|f| f.as_object())
        .map(|f| {
            f.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_owned()))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn test_get_lists_every_setting() {
    covers!("F-CFG-07", "F-CFG-08", "F-CFG-06");
    let dir = plain_dir();
    let ctx = ctx(dir.path());
    let now = settings::get(&ctx, Caller::Local).unwrap();
    // Without a file this is a new install.
    let new = HostConfig {
        close_desktop_steam: false,
        ..HostConfig::default()
    };
    assert_eq!(now.host, new);
    assert!(
        now.host.mouse_keyboard,
        "mouse and keyboard pass by default"
    );
    assert_eq!(now.web, WebConfig::default());
    assert_eq!(
        now.app,
        AppSettings {
            language: Language::Auto,
            game_dirs: Vec::new(),
            tray_load: TrayLoad::Always,
            notifications: true,
            build_image: true,
            login_start_offered: false,
            login_start: LoginStart::Off,
            menu_entry: false,
            appimage: AppImageState::None,
        }
    );
    assert_eq!(
        now.experimental,
        BTreeMap::from([("hdr".to_owned(), false)])
    );
    assert_eq!(now.sandbox_root, ctx.paths.data_dir.join("homes"));
    // Reading writes nothing.
    assert!(!ctx.paths.config_file().exists());
}

#[test]
fn test_patch_changes_what_it_names_through_the_locked_update() {
    covers!("F-CFG-07", "R-SET-11", "R-CFG-01");
    let dir = plain_dir();
    let (_run, ctx) = ctx_with_unit(dir.path());
    let mut patch = SettingsPatch::default();
    patch.host.max_sessions = Some(5);
    patch.host.guide_hold_ms = Some(0);
    patch.web.lan = Some(true);
    patch.web.port = Some(47900);
    patch.app.language = Some(Language::De);
    patch.app.tray_load = Some(TrayLoad::Off);
    patch.app.game_dirs = Some(vec![
        "/srv/games".to_owned(),
        "~/Games".to_owned(),
        "/srv/games".to_owned(),
    ]);
    patch.experimental.insert("hdr".to_owned(), true);
    let now = settings::patch(&ctx, Caller::Local, patch).unwrap();
    assert_eq!(now, settings::get(&ctx, Caller::Local).unwrap());
    assert_eq!((now.host.max_sessions, now.host.guide_hold_ms), (5, 0));
    assert_eq!((now.web.lan, now.web.port), (Some(true), 47900));
    assert_eq!(
        (now.app.language, now.app.tray_load),
        (Language::De, TrayLoad::Off)
    );
    // Deduplicated in order.
    assert_eq!(now.app.game_dirs, ["/srv/games", "~/Games"]);
    assert!(now.experimental["hdr"]);
    // The seed went into the file with the first write.
    assert_eq!(config::load(&ctx).unwrap().sandboxes.len(), 1);
    // A patch changes only what it names; experimental per key.
    let mut patch = SettingsPatch::default();
    patch.host.perf_metrics = Some(false);
    patch.host.session_lan = Some(false);
    patch.experimental.insert("hdr".to_owned(), false);
    let after = settings::patch(&ctx, Caller::Local, patch).unwrap();
    assert!(!after.host.perf_metrics && now.host.session_lan && !after.host.session_lan);
    assert_eq!(after.host.max_sessions, 5);
    assert_eq!(after.app.game_dirs, now.app.game_dirs);
    assert!(!after.experimental["hdr"]);
    // An empty patch changes nothing.
    let before = fs::read(ctx.paths.config_file()).unwrap();
    assert_eq!(
        settings::patch(&ctx, Caller::Local, SettingsPatch::default()).unwrap(),
        after
    );
    assert_eq!(fs::read(ctx.paths.config_file()).unwrap(), before);
}

#[test]
fn test_patch_refuses_bad_values_and_writes_nothing() {
    covers!("R-SET-11");
    let dir = plain_dir();
    let ctx = ctx(dir.path());
    settings::patch(&ctx, Caller::Local, SettingsPatch::default()).unwrap();
    let before = fs::read(ctx.paths.config_file()).unwrap();
    let mut patch = SettingsPatch::default();
    patch.host.guide_hold_ms = Some(10_001);
    patch.host.max_sessions = Some(0);
    patch.web.port = Some(80);
    patch.app.game_dirs = Some(vec!["games".to_owned(), "/srv/\u{7}games".to_owned()]);
    patch.experimental.insert("nope".to_owned(), true);
    patch.experimental.insert("none".to_owned(), false);
    let e = settings::patch(&ctx, Caller::Local, patch).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    assert_eq!(
        fields(&e).keys().collect::<Vec<_>>(),
        [
            "app.game_dirs[0]",
            "app.game_dirs[1]",
            "experimental.none",
            "experimental.nope",
            "host.guide_hold_ms",
            "host.max_sessions",
            "web.port",
        ]
    );
    assert_eq!(fs::read(ctx.paths.config_file()).unwrap(), before);
    // The web port stays out of every sandbox's port block (the seed's
    // block of 47989 holds its RTSP port 48010).
    let mut patch = SettingsPatch::default();
    patch.web.port = Some(48010);
    let e = settings::patch(&ctx, Caller::Local, patch).unwrap_err();
    assert!(fields(&e)["web.port"].contains("sandbox[0]"), "{e}");
    assert_eq!(fs::read(ctx.paths.config_file()).unwrap(), before);
}

#[test]
fn test_patch_refuses_a_new_hidden_game_dir() {
    covers!("R-SET-11");
    let dir = plain_dir();
    let ctx = ctx(dir.path());
    let hidden = dir.path().join(".games");
    fs::create_dir(&hidden).unwrap();
    let link = dir.path().join("games-link");
    symlink(&hidden, &link).unwrap();
    let home = ctx.paths.home.clone().unwrap();
    fs::create_dir_all(home.join(".data")).unwrap();
    symlink(home.join(".data"), home.join("games")).unwrap();
    for bad in [
        hidden.to_str().unwrap().to_owned(),
        "/srv/.cache/games".to_owned(),
        "~/.local/share/games".to_owned(),
        // Resolved: a link into a dot folder is in it, also below `~`.
        link.to_str().unwrap().to_owned(),
        "~/games".to_owned(),
    ] {
        let mut patch = SettingsPatch::default();
        patch.app.game_dirs = Some(vec!["/srv/games".to_owned(), bad.clone()]);
        let e = settings::patch(&ctx, Caller::Local, patch).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{bad}");
        assert_eq!(
            fields(&e),
            BTreeMap::from([(
                "app.game_dirs[1]".to_owned(),
                "is or lies in a hidden folder".to_owned()
            )]),
            "{bad}"
        );
    }
    assert!(!ctx.paths.config_file().exists());
    // One already in the list stays; only a newly added one is refused.
    config::update(&ctx, |c| {
        c.app.game_dirs = vec!["/srv/.cache/games".to_owned()];
        Ok(())
    })
    .unwrap();
    let mut patch = SettingsPatch::default();
    patch.app.game_dirs = Some(vec![
        "/srv/.cache/games".to_owned(),
        "/srv/games".to_owned(),
    ]);
    let now = settings::patch(&ctx, Caller::Local, patch).unwrap();
    assert_eq!(now.app.game_dirs, ["/srv/.cache/games", "/srv/games"]);
}

#[test]
fn test_game_dir_changes_made_at_once_all_land() {
    covers!("F-GCL-03");
    let root = plain_dir();
    let ctx = ctx(root.path());
    let dirs: Vec<String> = (0..8).map(|i| format!("/srv/games/{i}")).collect();
    let gate = std::sync::Barrier::new(dirs.len());
    std::thread::scope(|s| {
        for dir in &dirs {
            s.spawn(|| {
                gate.wait();
                settings::add_game_dir(&ctx, Caller::Local, dir).unwrap();
            });
        }
    });
    let mut list = config::load(&ctx).unwrap().app.game_dirs;
    list.sort();
    assert_eq!(list, dirs);
    std::thread::scope(|s| {
        for dir in &dirs[1..] {
            s.spawn(|| settings::remove_game_dir(&ctx, Caller::Local, dir).unwrap());
        }
    });
    assert_eq!(config::load(&ctx).unwrap().app.game_dirs, dirs[..1]);
}

#[test]
fn test_game_dir_add_and_remove() {
    covers!("F-GCL-03");
    let root = plain_dir();
    let ctx = ctx(root.path());
    let home = ctx.paths.home.clone().unwrap();
    fs::create_dir_all(home.join("Games")).unwrap();
    fs::create_dir_all(home.join(".hidden")).unwrap();
    symlink(home.join("Games"), home.join("link")).unwrap();
    let dirs = || config::load(&ctx).unwrap().app.game_dirs;
    let link = home.join("link").display().to_string();
    // Stored resolved, `~/...` inside the home, once.
    settings::add_game_dir(&ctx, Caller::Local, &link).unwrap();
    settings::add_game_dir(&ctx, Caller::Local, "~/Games").unwrap();
    assert_eq!(dirs(), ["~/Games"]);
    let e = settings::add_game_dir(&ctx, Caller::Local, "~/.hidden").unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e:?}");
    let e = settings::add_game_dir(&ctx, Caller::Local, "Games").unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e:?}");
    let e = settings::remove_game_dir(&ctx, Caller::Local, "/srv/none").unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e:?}");
    assert_eq!(e.detail, "/srv/none is not in the list");
    settings::remove_game_dir(&ctx, Caller::Local, &link).unwrap();
    assert!(dirs().is_empty());
}

/// The folder of the host's own Steam library: set on the host only, made
/// a library, and nothing made of one that is refused.
#[test]
fn test_the_steam_library_folder_is_set_and_made() {
    covers!("F-PRV-12");
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path().canonicalize().unwrap();
    let ctx = ctx(&root);
    let home = ctx.paths.home.clone().unwrap();
    let desktop = home.join(".local/share/Steam");
    fs::create_dir_all(desktop.join("steamapps")).unwrap();
    let text = || fs::read_to_string(ctx.paths.config_file()).unwrap_or_default();
    let set = |dir: &str| settings::set_steam_library(&ctx, Caller::Local, dir);

    let device = podstage_testkit::device();
    let e = settings::set_steam_library(&ctx, device, "~/steam").unwrap_err();
    assert_eq!(e.code, Code::LocalOnly);
    fs::write(root.join("file"), "").unwrap();
    for bad in [
        "steam",
        "/usr/share/steam",
        "~/.local/share/Steam",
        "~/.local/share/Steam/below",
        root.join("none/steam").to_str().unwrap(),
        root.join("file").to_str().unwrap(),
        ctx.paths.data_dir.join("homes").to_str().unwrap(),
    ] {
        let e = set(bad).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{bad}: {e}");
        let keys: Vec<String> = fields(&e).into_keys().collect();
        assert!(keys[0].ends_with("steam_library"), "{bad}: {e}");
    }
    assert!(!home.join("steam").exists() && !desktop.join("below").exists());
    assert_eq!(text(), "");

    // Stored resolved, `~/...` inside the home.
    fs::create_dir_all(home.join("disk")).unwrap();
    symlink(home.join("disk"), root.join("link")).unwrap();
    let now = set(root.join("link/steam").to_str().unwrap()).unwrap();
    assert_eq!(now, Place::Shared(home.join("disk/steam")));
    assert!(text().contains("steam_library = \"~/disk/steam\""));
    assert!(home.join("disk/steam/steamapps").is_dir());
    shared::ready(&ctx, &home.join("disk/steam")).unwrap();

    // Back to the default: the folder stays, the key goes.
    assert_eq!(set("").unwrap(), Place::Home);
    assert!(!text().contains("steam_library"), "{}", text());
    assert!(home.join("disk/steam/steamapps").is_dir());
}
