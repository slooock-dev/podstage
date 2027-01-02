//! The folder keys of `podstage.toml` (`[[sandbox]] home`,
//! `app.sandbox_root`, `app.game_dirs`): the forms they take and how they
//! resolve against the sandbox root and the home directory.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use podstage_core::config::{self, Config, SandboxConfig};
use podstage_core::games::model::slug;
use podstage_core::paths::Paths;
use podstage_core::sandbox::{dimensions, extra_mount};
use podstage_core::session::RESOLUTION_PRESETS;
use podstage_proto::{Code, Sid};
use podstage_testkit::{covers, ctx, fields, sid, write_config};

/// The keys `text` is refused for at load; empty when it loads. The tree
/// lies below cargo's target folder: a sandbox root in `/tmp` is refused.
fn refused_keys(text: &str) -> Vec<String> {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let ctx = ctx(dir.path());
    write_config(&ctx, text);
    match config::load(&ctx) {
        Ok(_) => Vec::new(),
        Err(e) => {
            assert_eq!(e.code, Code::ConfigInvalid, "{text}: {e}");
            fields(&e)
        }
    }
}

fn home(h: &str) -> String {
    format!("schema = 1\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\nhome = {h:?}\n")
}

fn root(r: &str) -> String {
    format!("schema = 1\n[app]\nsandbox_root = {r:?}\n")
}

/// `dir` as the second game dir, after a valid one.
fn game_dir(dir: &str) -> String {
    format!("schema = 1\n[app]\ngame_dirs = [\"/srv/games\", {dir:?}]\n")
}

#[test]
fn test_folder_keys_take_absolute_and_home_forms() {
    covers!("R-CFG-14");
    // Absolute, `~` and `~/...` hold for all three keys; neither a home
    // nor the sandbox root is the home directory itself (the folder rules,
    // `test_the_sandbox_root_never_holds_what_a_sandbox_must_not_be`).
    for good in ["/srv/sandboxes/a", "~", "~/", "~/sandboxes/a", "~//srv"] {
        let (home_keys, root_keys): (&[&str], &[&str]) = match good {
            "~" | "~/" => (&["sandbox[0].home"], &["app.sandbox_root"]),
            _ => (&[], &[]),
        };
        assert_eq!(refused_keys(&home(good)), home_keys, "{good}");
        assert_eq!(refused_keys(&root(good)), root_keys, "{good}");
        assert_eq!(
            refused_keys(&game_dir(good)),
            Vec::<String>::new(),
            "{good}"
        );
    }
    // Empty: the default root, the sandbox's own name; a game dir needs a
    // folder. One plain folder name only for a home.
    assert!(refused_keys(&home("")).is_empty());
    assert!(refused_keys(&home("steam-old")).is_empty());
    assert!(refused_keys(&root("")).is_empty());
    assert_eq!(refused_keys(&game_dir("")), ["app.game_dirs[1]"]);
    assert_eq!(refused_keys(&root("homes")), ["app.sandbox_root"]);
    assert_eq!(refused_keys(&game_dir("games")), ["app.game_dirs[1]"]);
    // A relative path with a slash would resolve against the folder each
    // process starts in; `~user` is another user's home; `..` after `~/`
    // leaves the home; control characters never pass.
    for bad in [
        "homes/a",
        "./a",
        "~player/a",
        "~/../a",
        "~/a/../../b",
        "~/..",
        "/srv/a\tb",
    ] {
        assert_eq!(refused_keys(&home(bad)), ["sandbox[0].home"], "{bad:?}");
        assert_eq!(refused_keys(&root(bad)), ["app.sandbox_root"], "{bad:?}");
        assert_eq!(
            refused_keys(&game_dir(bad)),
            ["app.game_dirs[1]"],
            "{bad:?}"
        );
    }
    for bad in [".", "..", "~player", "a\tb"] {
        assert_eq!(refused_keys(&home(bad)), ["sandbox[0].home"], "{bad:?}");
    }
}

#[test]
fn test_home_and_root_resolve_with_and_without_a_known_home() {
    covers!("F-CFG-06", "R-CFG-14");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let paths = &ctx.paths;
    let user = dir.path().join("home");
    assert_eq!(paths.home, Some(user.clone()));
    let mut cfg = Config::default();
    let root = paths.data_dir.join("homes");
    assert_eq!(cfg.sandbox_root(paths).unwrap(), root);
    let mut a = SandboxConfig::new(sid("stream-a"), 47989);
    assert_eq!(cfg.home_dir(paths, &a).unwrap(), root.join("stream-a"));
    a.home = "steam-old".to_owned();
    assert_eq!(cfg.home_dir(paths, &a).unwrap(), root.join("steam-old"));
    a.home = "/srv/sandboxes/a".to_owned();
    assert_eq!(
        cfg.home_dir(paths, &a).unwrap(),
        PathBuf::from("/srv/sandboxes/a")
    );
    a.home = "~/sandboxes/a".to_owned();
    assert_eq!(cfg.home_dir(paths, &a).unwrap(), user.join("sandboxes/a"));
    // `~` is the user's home itself: no sandbox HOME (see the safety test).
    a.home = "~".to_owned();
    assert_eq!(cfg.home_dir(paths, &a).unwrap_err().code, Code::Invalid);
    cfg.app.sandbox_root = "/srv/homes".to_owned();
    a.home = String::new();
    assert_eq!(
        cfg.sandbox_root(paths).unwrap(),
        PathBuf::from("/srv/homes")
    );
    assert_eq!(
        cfg.home_dir(paths, &a).unwrap(),
        PathBuf::from("/srv/homes/stream-a")
    );
    cfg.app.sandbox_root = "~/homes".to_owned();
    assert_eq!(cfg.sandbox_root(paths).unwrap(), user.join("homes"));
    assert_eq!(
        cfg.home_dir(paths, &a).unwrap(),
        user.join("homes/stream-a")
    );
    cfg.app.game_dirs = vec![
        "/srv/games".to_owned(),
        "~/Games".to_owned(),
        "~".to_owned(),
    ];
    assert_eq!(
        cfg.game_dirs(paths).unwrap(),
        [
            PathBuf::from("/srv/games"),
            user.join("Games"),
            user.clone()
        ]
    );

    // The expansion itself: `~/` never reaches outside the home, and a
    // slash after it does not make the rest absolute.
    assert_eq!(paths.expand_home("~//srv").unwrap(), user.join("srv"));
    assert_eq!(paths.expand_home("~/./a").unwrap(), user.join("a"));
    assert_eq!(
        paths.expand_home("/srv/a").unwrap(),
        PathBuf::from("/srv/a")
    );
    for bad in ["~/../a", "~/a/../../b", "~/.."] {
        let e = paths.expand_home(bad).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{bad}");
        assert!(!e.detail.contains(bad), "{e}");
    }

    // No known home: every `~` form refuses with a clear error; the rest
    // resolves as before.
    let mut lost = ctx.paths.clone();
    lost.home = None;
    for form in ["~", "~/Games"] {
        let e = lost.expand_home(form).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{form}");
        assert!(e.detail.contains("no home directory"), "{e}");
    }
    assert_eq!(cfg.sandbox_root(&lost).unwrap_err().code, Code::Invalid);
    assert_eq!(cfg.home_dir(&lost, &a).unwrap_err().code, Code::Invalid);
    assert_eq!(cfg.game_dirs(&lost).unwrap_err().code, Code::Invalid);
    cfg.app.sandbox_root = String::new();
    cfg.app.game_dirs = vec!["/srv/games".to_owned()];
    a.home = "/srv/sandboxes/a".to_owned();
    assert_eq!(
        cfg.home_dir(&lost, &a).unwrap(),
        PathBuf::from("/srv/sandboxes/a")
    );
    a.home = String::new();
    assert_eq!(cfg.home_dir(&lost, &a).unwrap(), root.join("stream-a"));
    assert_eq!(cfg.game_dirs(&lost).unwrap(), [PathBuf::from("/srv/games")]);

    // The file keeps the `~` form as it was written.
    write_config(&ctx, &home("~/sandboxes/a"));
    config::update(&ctx, |_| Ok(())).unwrap();
    let text = fs::read_to_string(ctx.paths.config_file()).unwrap();
    assert!(text.contains("home = \"~/sandboxes/a\"\n"), "{text}");
}

#[test]
fn test_home_never_is_the_users_home_or_podstages_folders() {
    covers!("R-CFG-14");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let paths = Paths::under(&root);
    let user = paths.home.clone().unwrap();
    fs::create_dir_all(&user).unwrap();
    fs::create_dir_all(&paths.data_dir).unwrap();
    let mut cfg = Config::default();
    cfg.sandboxes
        .push(SandboxConfig::new(sid("stream-a"), 47989));
    let home_of = |cfg: &Config, home: &str| {
        let mut a = cfg.sandboxes[0].clone();
        a.home = home.to_owned();
        cfg.home_dir(&paths, &a)
    };
    let refused = |cfg: &Config, home: &str| {
        let e = home_of(cfg, home).expect_err(home);
        assert_eq!(e.code, Code::Invalid, "{home}: {e}");
        assert_eq!(fields(&e), ["sandbox[0].home"], "{home}");
        // The detail never repeats the folder.
        assert!(home.len() < 5 || !e.detail.contains(home), "{e}");
    };
    // Equal to or above the user's home, the config dir, the data dir, or
    // `/`; in the config dir, or in the data dir outside its homes.
    for bad in [
        "~".to_owned(),
        "~/".to_owned(),
        "/".to_owned(),
        user.display().to_string(),
        root.display().to_string(),
        paths.config_dir.display().to_string(),
        paths.data_dir.display().to_string(),
        format!("{}/homes/..", paths.data_dir.display()),
        format!("{}/x/..", user.display()),
        format!("{}/inner", paths.config_dir.display()),
        format!("{}/saves", paths.data_dir.display()),
        format!("{}/overlays/abc", paths.data_dir.display()),
        format!("{}/runtime", paths.data_dir.display()),
    ] {
        refused(&cfg, &bad);
    }
    // A folder drives mount in, a system folder or one in it.
    for bad in [
        "/mnt",
        "/run/media/player",
        "/usr/lib/sandbox",
        "/etc/sandbox",
    ] {
        refused(&cfg, bad);
    }
    // At or below `<data>/homes` is podstage's own place.
    assert!(home_of(&cfg, &format!("{}/homes", paths.data_dir.display())).is_ok());
    // A link to one of them counts as what it points to.
    let link = root.join("link-to-home");
    std::os::unix::fs::symlink(&user, &link).unwrap();
    refused(&cfg, &link.display().to_string());
    // A HOME below the home is allowed; a root above the data dir with
    // the data dir's name as folder name is not.
    let mut cfg2 = cfg.clone();
    cfg2.app.sandbox_root = "~/sandboxes".to_owned();
    assert_eq!(home_of(&cfg2, "").unwrap(), user.join("sandboxes/stream-a"));
    cfg2.app.sandbox_root = root.display().to_string();
    refused(&cfg2, "data");
    // A derived HOME is named by the keys that make it.
    let e = cfg2
        .home_dir(&paths, &SandboxConfig::new(sid("data"), 47989))
        .unwrap_err();
    assert_eq!(fields(&e), ["app.sandbox_root", "name"]);
    // Below them is fine: the default root lies in the data dir.
    assert_eq!(
        home_of(&cfg, "").unwrap(),
        paths.data_dir.join("homes/stream-a")
    );
    assert_eq!(
        home_of(&cfg, "~/sandboxes/a").unwrap(),
        user.join("sandboxes/a")
    );
    // An entry not in the config is named by its request field.
    let mut other = SandboxConfig::new(sid("stream-b"), 48289);
    other.home = "~".to_owned();
    let e = cfg.home_dir(&paths, &other).unwrap_err();
    assert_eq!(fields(&e), ["home"]);
}

#[test]
fn test_the_folder_rules_refuse_at_load_and_name_the_key() {
    covers!("R-CFG-14", "R-CFG-15");
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let ctx = ctx(&dir.path().canonicalize().unwrap());
    fs::create_dir_all(ctx.paths.home.as_ref().unwrap()).unwrap();
    let data = ctx.paths.data_dir.display().to_string();
    let load = |text: &str| {
        write_config(&ctx, &format!("schema = 1\n{text}"));
        let e = config::load(&ctx).unwrap_err();
        assert_eq!(e.code, Code::ConfigInvalid, "{text}: {e}");
        fields(&e)
    };
    // A set home names `home`; a derived HOME names the name and the root.
    let entry = |name: &str, home: &str| {
        format!("[[sandbox]]\nname = {name:?}\nport_base = 47989\nhome = {home:?}\n")
    };
    assert_eq!(load(&entry("stream-a", "~")), ["sandbox[0].home"]);
    assert_eq!(
        load(&format!(
            "[app]\nsandbox_root = {data:?}\n{}",
            entry("saves", "")
        )),
        ["app.sandbox_root", "sandbox[0].name"]
    );
    // The root: never `/`, the home or above it, podstage's folders, a
    // folder above them or a store, also through a link, a folder drives
    // mount in, a folder the system empties or a system folder.
    let config_dir = ctx.paths.config_dir.clone();
    let to_data = dir.path().canonicalize().unwrap().join("srv/to-data");
    fs::create_dir_all(to_data.parent().unwrap()).unwrap();
    fs::create_dir_all(&ctx.paths.data_dir).unwrap();
    std::os::unix::fs::symlink(&ctx.paths.data_dir, &to_data).unwrap();
    for bad in [
        "/".to_owned(),
        "~".to_owned(),
        data.clone(),
        format!("{data}/saves"),
        format!("{}/x", config_dir.display()),
        config_dir.display().to_string(),
        config_dir.parent().unwrap().display().to_string(),
        ctx.paths.data_dir.parent().unwrap().display().to_string(),
        to_data.display().to_string(),
        format!("{}/saves", to_data.display()),
        "/run/media".to_owned(),
        "/run/media/user1".to_owned(),
        "/var/mnt".to_owned(),
        "/mnt".to_owned(),
        "/media".to_owned(),
        "/tmp/sandboxes".to_owned(),
        "/var/tmp/sandboxes".to_owned(),
        "/dev/shm/sandboxes".to_owned(),
        "/run/sandboxes".to_owned(),
        "/usr/local/sandboxes".to_owned(),
        "/var/lib/sandboxes".to_owned(),
        "/sysroot/sandboxes".to_owned(),
        "/home".to_owned(),
    ] {
        assert_eq!(
            load(&format!("[app]\nsandbox_root = {bad:?}\n")),
            ["app.sandbox_root"],
            "{bad}"
        );
    }
    // Written the same way: nothing reaches the file.
    write_config(&ctx, "schema = 1\n");
    let e = config::update(&ctx, |c| {
        c.app.sandbox_root = "/".to_owned();
        Ok(())
    })
    .unwrap_err();
    assert_eq!(fields(&e), ["app.sandbox_root"]);
    assert_eq!(
        fs::read_to_string(ctx.paths.config_file()).unwrap(),
        "schema = 1\n"
    );
    // These load: below the home, on a drive, the default.
    for good in [
        "~/sandboxes",
        "/run/media/user1/drive",
        "/run/media/user1/drive/sandboxes",
        "/var/mnt/drive/sandboxes",
        "/mnt/drive",
        "/srv/sandboxes",
        "",
    ] {
        write_config(
            &ctx,
            &format!("schema = 1\n[app]\nsandbox_root = {good:?}\n"),
        );
        config::load(&ctx).unwrap_or_else(|e| panic!("{good}: {e}"));
    }
}

/// The host's own Steam library: the forms of the other folders, never a
/// folder of podstage, of a sandbox, of the system or one it empties.
#[test]
fn test_the_steam_library_is_a_folder_of_its_own() {
    covers!("F-PRV-12", "R-CFG-14");
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let ctx = ctx(dir.path());
    let refused = |library: &str, rest: &str| {
        write_config(
            &ctx,
            &format!("schema = 1\n[host]\nsteam_library = {library:?}\n{rest}"),
        );
        match config::load(&ctx) {
            Ok(_) => false,
            Err(e) => {
                assert_eq!(e.code, Code::ConfigInvalid, "{library}: {e}");
                assert_eq!(fields(&e), ["host.steam_library"], "{library}: {e}");
                true
            }
        }
    };
    let data = ctx.paths.data_dir.to_str().unwrap().to_owned();
    let config = ctx.paths.config_dir.to_str().unwrap().to_owned();
    for good in [
        "/srv/steam-library",
        "~/steam-library",
        "/mnt/games/steam",
        "/run/media/player_one/disk/steam",
        &format!("{data}/steam-library"),
    ] {
        assert!(!refused(good, ""), "{good}");
    }
    for bad in [
        "",
        "steam-library",
        "~player/steam",
        "~/../steam",
        "/",
        "~",
        "/mnt",
        "/run/media/player_one",
        "/tmp/steam",
        "/var/tmp/steam",
        "/usr/share/steam",
        &data,
        &format!("{data}/saves"),
        &format!("{data}/homes/steam"),
        &config,
        &format!("{config}/steam"),
    ] {
        assert!(refused(bad, ""), "{bad}");
    }
    // Beside the sandboxes, in both directions.
    let sandboxes = "[app]\nsandbox_root = \"/srv/homes\"\n[[sandbox]]\nname = \"stream-a\"\n\
                     port_base = 47989\nhome = \"/srv/other/stream-a\"\n";
    for bad in [
        "/srv/homes",
        "/srv/homes/steam",
        "/srv/other",
        "/srv/other/stream-a/steam",
    ] {
        assert!(refused(bad, sandboxes), "{bad}");
    }
    assert!(!refused("/srv/steam", sandboxes));
}

#[test]
fn test_value_helpers_read_presets_mounts_names_and_ids() {
    covers!("F-CFG-11");
    for (name, size) in [
        ("deck", (1280, 800, 60)),
        ("1080p60", (1920, 1080, 60)),
        ("1080p120", (1920, 1080, 120)),
        ("1440p60", (2560, 1440, 60)),
        ("4k60", (3840, 2160, 60)),
    ] {
        assert_eq!(dimensions(name), Some(size), "{name}");
        let (w, h, r) = size;
        assert!(RESOLUTION_PRESETS.contains(&(name, w, h, r)), "{name}");
    }
    assert_eq!(dimensions("800x600"), Some((800, 600, 60)));
    assert_eq!(dimensions("800x600@90"), Some((800, 600, 90)));
    for bad in ["", "ask", "800", "800x0", "800x600@", "800x600@0", "+1x2"] {
        assert_eq!(dimensions(bad), None, "{bad:?}");
    }
    assert_eq!(extra_mount("/srv/media"), Some(("/srv/media", false)));
    assert_eq!(extra_mount("~/media:rw"), Some(("~/media", true)));
    for bad in ["media", "/a:ro", "/a,b", "/a\nb"] {
        assert_eq!(extra_mount(bad), None, "{bad:?}");
    }
    assert!(Sid::parse("stream-a").is_ok());
    assert!(Sid::parse("no name").is_err());
    let taken = BTreeSet::from(["example-game".to_owned()]);
    assert_eq!(slug("Example  Game!", &taken).as_str(), "example-game-2");
}
