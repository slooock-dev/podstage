//! `podstage.toml` guards: `update` reads the file under its lock, and no
//! error carries a value from the file.

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use podstage_core::config;
use podstage_core::error::Error;
use podstage_core::locks;
use podstage_core::ops::settings::{self, SettingsPatch};
use podstage_core::paths::Paths;
use podstage_core::run::{Caller, Ctx};
use podstage_proto::Code;
use podstage_testkit::covers;

fn ctx(root: &Path) -> Ctx {
    Ctx::system(Paths::under(root))
}

fn write(ctx: &Ctx, text: &str) {
    fs::create_dir_all(&ctx.paths.config_dir).unwrap();
    fs::write(ctx.paths.config_file(), text).unwrap();
}

/// How many descriptors of this process are open on `path`.
fn descriptors_on(path: &Path) -> usize {
    fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|e| fs::read_link(e.ok()?.path()).ok())
        .filter(|target| target == path)
        .count()
}

#[test]
fn test_update_reads_the_file_inside_the_lock() {
    covers!("R-CFG-01");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    let ctx = ctx(&root);
    config::update(&ctx, |_| Ok(())).unwrap();
    let lock: PathBuf = ctx.paths.config_dir.join("podstage.toml.lock");
    let held = locks::file_lock(&lock, Duration::ZERO).unwrap();
    let lock = fs::canonicalize(&lock).unwrap();
    assert_eq!(descriptors_on(&lock), 1);
    let worker = thread::spawn(move || {
        config::update(&Ctx::system(Paths::under(&root)), |c| {
            c.app.game_dirs.push("/srv/games/from-update".to_owned());
            Ok(())
        })
    });
    // The worker opens the lock file before it waits; whatever it does
    // before taking the lock is done once its descriptor is open.
    let deadline = podstage_testkit::wait::deadline();
    while descriptors_on(&lock) < 2 {
        assert!(
            Instant::now() < deadline,
            "the update never reached the lock"
        );
        thread::sleep(Duration::from_millis(2));
    }
    // Another writer's change, made while the worker waits.
    write(
        &ctx,
        "schema = 1\n[host]\nmax_sessions = 2\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n",
    );
    drop(held);
    worker.join().unwrap().unwrap();
    let cfg = config::load(&ctx).unwrap();
    assert_eq!(cfg.host.max_sessions, 2);
    assert_eq!(cfg.sandboxes.len(), 1);
    assert_eq!(cfg.sandboxes[0].name.as_str(), "stream-a");
    assert_eq!(cfg.app.game_dirs, ["/srv/games/from-update"]);
}

const SECRET: &str = "hunter2-s3cr3t";

/// Asserts that `e` names `key` and that neither its detail nor any extra
/// holds [`SECRET`].
fn clean(e: &Error, key: &str) {
    let extras = serde_json::to_string(&e.extra).unwrap();
    assert!(!e.detail.contains(SECRET), "{}", e.detail);
    assert!(!extras.contains(SECRET), "{extras}");
    let fields = e.extra["fields"].as_object().unwrap();
    assert!(fields.contains_key(key), "{key}: {extras}");
    assert!(e.detail.contains(key), "{}", e.detail);
}

#[test]
fn test_error_details_carry_no_value_from_the_file() {
    let sandbox = |rest: &str| {
        format!("schema = 1\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n{rest}")
    };
    let game = |id: &str| {
        format!(
            "schema = 1\n[[game]]\nid = {id:?}\nname = \"Example Game\"\nkind = \"native\"\n\
             target = \"/srv/games/example/run.sh\"\nprefix_mode = \"none\"\n"
        )
    };
    let s = SECRET;
    let cases = [
        // Strict decoding: wrong type, unknown value, bad id.
        (
            format!("schema = 1\n[app]\ngame_dirs = \"{s}\"\n"),
            "app.game_dirs",
        ),
        (
            format!("schema = 1\n[app]\nlanguage = \"{s}\"\n"),
            "app.language",
        ),
        (
            format!("schema = 1\n[host]\nport_base = \"{s}\"\n"),
            "host.port_base",
        ),
        (
            format!("schema = 1\n[host]\nname = [\"{s}\"]\n"),
            "host.name",
        ),
        (
            format!("schema = 1\n[experimental]\nhdr = \"{s}\"\n"),
            "experimental.hdr",
        ),
        (format!("schema = \"{s}\"\n"), "schema"),
        (
            format!("schema = 1\n[[sandbox]]\nname = \"{s} x\"\nport_base = 47989\n"),
            "sandbox[0].name",
        ),
        (
            sandbox(&format!("autostart_game = \"{s}_X\"\n")),
            "sandbox[0].autostart_game",
        ),
        (game(&format!("{s}_X")), "game[0].id"),
        // Validation: folders, ids naming no game, a name used twice.
        (
            format!("schema = 1\n[app]\ngame_dirs = [\"/srv/games\", \"{s}/games\"]\n"),
            "app.game_dirs[1]",
        ),
        (
            format!("schema = 1\n[app]\nsandbox_root = \"{s}\"\n"),
            "app.sandbox_root",
        ),
        (sandbox(&format!("home = \"{s}/a\"\n")), "sandbox[0].home"),
        (
            sandbox(&format!("hidden_games = [\"{s}\"]\n")),
            "sandbox[0].hidden_games[0]",
        ),
        (
            sandbox(&format!("autostart_game = \"{s}\"\n")),
            "sandbox[0].autostart_game",
        ),
        (
            format!(
                "schema = 1\n[[sandbox]]\nname = \"{s}\"\nport_base = 47989\n\
                 [[sandbox]]\nname = \"{s}\"\nport_base = 48289\n"
            ),
            "sandbox[1].name",
        ),
    ];
    for (text, key) in &cases {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path());
        write(&ctx, text);
        let e = config::load(&ctx).unwrap_err();
        assert_eq!(e.code, Code::ConfigInvalid, "{text}");
        clean(&e, key);
        // The file's own path is named.
        assert_eq!(
            e.extra["path"],
            ctx.paths.config_file().to_str().unwrap(),
            "{text}"
        );
    }
    // A TOML syntax error names its position, not the text around it.
    let dir = tempfile::tempdir().unwrap();
    let broken = ctx(dir.path());
    write(&broken, &format!("schema = 1\n[host]\nname = {s}\n"));
    let e = config::load(&broken).unwrap_err();
    assert_eq!(e.code, Code::ConfigInvalid);
    assert!(!e.detail.contains(s), "{}", e.detail);
    assert!(e.detail.contains("line 3"), "{}", e.detail);

    // The same for a change refused before it is written.
    let dir = tempfile::Builder::new().prefix("cfg").tempdir().unwrap();
    let ctx = ctx(dir.path());
    for (dirs, key) in [
        (vec![format!("/srv/.{s}")], "app.game_dirs[0]"),
        (
            vec!["/srv/games".to_owned(), format!("{s}/games")],
            "app.game_dirs[1]",
        ),
    ] {
        let mut patch = SettingsPatch::default();
        patch.app.game_dirs = Some(dirs);
        let e = settings::patch(&ctx, Caller::Local, patch).unwrap_err();
        assert_eq!(e.code, Code::Invalid);
        clean(&e, key);
    }
    let e = config::update(&ctx, |c| {
        c.host.name = Some(format!("{s}_x"));
        Ok(())
    })
    .unwrap_err();
    clean(&e, "host.name");
}
