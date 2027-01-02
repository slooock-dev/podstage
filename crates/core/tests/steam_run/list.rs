//! The list of the account's games: where each lies, what is taken for it.

use std::fs;

use podstage_core::ops::{play, steam as ops};
use podstage_core::run::Caller;
use podstage_proto::Code;
use podstage_proto::api::{LibraryUpdate, SteamAction, SteamGame, SteamGamesQuery, SteamPlace};
use podstage_testkit::{covers, put, sid, steam_cache as cache};

use super::yard::*;

fn game(y: &Yard, appid: u32) -> SteamGame {
    let list = ops::games(y.ctx(), None).unwrap();
    list.games.into_iter().find(|g| g.appid == appid).unwrap()
}

#[test]
fn test_the_list_names_what_the_account_owns() {
    covers!("F-STM-01");
    let y = shared(35000);
    let list = ops::games(y.ctx(), None).unwrap();
    assert_eq!(list.sandbox, Some(sid("stream-a")));
    assert_eq!(list.sandboxes, [sid("stream-a")]);
    assert_eq!(list.place, SteamPlace::Shared);
    assert!(
        list.free_bytes.is_some_and(|n| n > 0),
        "of a folder not made yet"
    );
    let names: Vec<&str> = list.games.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(names, ["Demo Racer", "Tiles & Co"]);
    let racer = &list.games[0];
    assert_eq!(
        (racer.size_bytes, racer.size_estimated),
        (Some(50_000), true)
    );
    assert!(!racer.installed && !racer.linux && !racer.removable && racer.place.is_none());
    assert!(list.games[1].linux);
    assert_eq!(list.games[1].size_bytes, None);
}

#[test]
fn test_a_game_of_the_shared_folder_is_in_the_sandboxes_that_take_it() {
    covers!("F-STM-01");
    let y = shared(35100);
    y.s.config("steam = true", "steam = true\napps = [7]");
    install(&y.steamapps, RACER, "Demo Racer");
    fs::write(y.steamapps.parent().unwrap().join(".podstage-library"), "").unwrap();
    let racer = game(&y, RACER);
    assert!(racer.installed && racer.removable && !racer.prefix);
    assert_eq!(racer.place, Some(SteamPlace::Shared));
    assert_eq!(
        (racer.size_bytes, racer.size_estimated),
        (Some(8192), false)
    );
    assert_eq!(racer.update, Some(LibraryUpdate::Current));
    assert_eq!(racer.sandboxes, [sid("stream-a")]);
    // The same in the library every client reads.
    let all = play::library(y.ctx(), Caller::Local).unwrap();
    assert_eq!(all.games.len(), 1);
    assert_eq!(all.games[0].sandboxes.len(), 1);
}

/// What a sandbox installed into its own HOME is its alone, whatever the
/// others select.
#[test]
fn test_a_game_of_a_home_is_in_that_sandbox_alone() {
    covers!("F-STM-01");
    let y = at_home(35200);
    install(&y.steamapps, RACER, "Demo Racer");
    manifest(&y.steamapps, RACER, "Demo Racer", 6, "");
    fs::create_dir_all(y.steamapps.join(format!("compatdata/{RACER}/pfx"))).unwrap();
    let racer = game(&y, RACER);
    assert_eq!(racer.place, Some(SteamPlace::Sandbox));
    assert!(racer.removable && racer.prefix);
    assert_eq!(racer.update, Some(LibraryUpdate::Waiting));
    assert_eq!(racer.sandboxes, [sid("stream-a")]);
    let all = play::library(y.ctx(), Caller::Local).unwrap();
    let of: Vec<&str> = all.games[0]
        .sandboxes
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(of, ["stream-a"]);
}

#[test]
fn test_a_game_of_the_desktop_is_shown_and_not_taken_for() {
    covers!("F-STM-01");
    let y = at_home(35300);
    let desktop = y.ctx().paths.home.clone().unwrap();
    install(
        &desktop.join(".local/share/Steam/steamapps"),
        RACER,
        "Demo Racer",
    );
    let racer = game(&y, RACER);
    assert_eq!(racer.place, Some(SteamPlace::Desktop));
    assert!(racer.installed && !racer.removable);
    assert_eq!(racer.sandboxes, [sid("stream-a"), sid("stream-b")]);
}

/// The account's games as Steam's last start in `home` found them: each
/// with the build its public branch has.
fn knows(home: &std::path::Path, builds: &[(u32, Option<u32>)]) {
    let apps: Vec<u32> = builds.iter().map(|(appid, _)| *appid).collect();
    let mut all = cache::Cache::new().package(cache::Package::new(5, &apps));
    for (appid, build) in builds {
        let mut app = cache::App::game(*appid, "Demo Racer", "Demo Racer").build("beta", 90);
        if let Some(build) = build {
            app = app.build("public", *build);
        }
        all = all.app(app);
    }
    all.write(home);
}

/// What the lists say of the update of `appid`: the account's and the one
/// every client reads.
fn updates_of(y: &Yard, appid: u32) -> [Option<LibraryUpdate>; 2] {
    let all = play::library(y.ctx(), Caller::Local).unwrap();
    let id = format!("steam:{appid}");
    let listed = all.games.into_iter().find(|g| g.id == id).unwrap();
    [game(y, appid).update, listed.update]
}

/// Steam writes an update into the manifest of a library only where it
/// looks after it. The build its last start heard of tells it before.
#[test]
fn test_a_newer_build_steam_knows_of_waits() {
    covers!("F-STM-01", "F-SES-11");
    use LibraryUpdate::{Current, Running, Waiting};
    let y = shared(35600);
    fs::create_dir_all(&y.steamapps).unwrap();
    fs::write(y.steamapps.parent().unwrap().join(".podstage-library"), "").unwrap();
    install(&y.steamapps, RACER, "Demo Racer");
    let says = |build: &str, more: &str, flags: u32, known: Option<u32>| {
        let build = match build {
            "" => String::new(),
            n => format!("\t\"buildid\"\t\t\"{n}\"\n"),
        };
        let more = format!("{build}{more}");
        manifest(&y.steamapps, RACER, "Demo Racer", flags, &more);
        knows(&y.home(), &[(RACER, known)]);
        let [one, other] = updates_of(&y, RACER);
        assert_eq!(one, other, "every list says the same");
        one.unwrap()
    };
    assert_eq!(says("10", "", 4, Some(12)), Waiting);
    assert_eq!(says("12", "", 4, Some(12)), Current);
    assert_eq!(says("13", "", 4, Some(12)), Current, "Steam knows less");
    assert_eq!(says("", "", 4, Some(12)), Current, "a build is missing");
    assert_eq!(says("10", "", 4, None), Current, "a build is missing");
    assert_eq!(says("12", "", 6, Some(12)), Waiting, "Steam says so");
    assert_eq!(says("10", "", 1028, Some(12)), Running);
    for (block, branch, want) in [
        ("UserConfig", "beta", Current),
        ("MountedConfig", "beta", Current),
        ("UserConfig", "public", Waiting),
        ("UserConfig", "", Waiting),
    ] {
        let more = format!("\t\"{block}\"\n\t{{\n\t\t\"BetaKey\"\t\t\"{branch}\"\n\t}}\n");
        assert_eq!(says("10", &more, 4, Some(12)), want, "{block} {branch:?}");
    }
}

/// A build is the same for every account: the newest one any of the
/// signed-in sandboxes knows counts, also for a game of the desktop.
#[test]
fn test_the_newest_build_of_the_signed_in_sandboxes_counts() {
    covers!("F-STM-01", "F-SES-11");
    let y = at_home(35700);
    let desktop = y.ctx().paths.home.clone().unwrap();
    let desktop = desktop.join(".local/share/Steam/steamapps");
    install(&desktop, RACER, "Demo Racer");
    let build = "\t\"buildid\"\t\t\"10\"\n";
    manifest(&desktop, RACER, "Demo Racer", 4, build);
    knows(&y.home(), &[(RACER, Some(10))]);
    knows(&y.s.home("stream-b"), &[(RACER, Some(12))]);
    let current = Some(LibraryUpdate::Current);
    assert_eq!(updates_of(&y, RACER), [current; 2], "signed out");
    sign_in(&y.s.home("stream-b"));
    let waiting = Some(LibraryUpdate::Waiting);
    assert_eq!(updates_of(&y, RACER), [waiting; 2]);
}

/// A host where nobody signed in has no list, and that is no error.
#[test]
fn test_without_a_sign_in_the_list_is_empty() {
    covers!("F-STM-01");
    let y = shared(35400);
    fs::remove_file(crate::steam_fixture::login_file(&y.home())).unwrap();
    let list = ops::games(y.ctx(), None).unwrap();
    assert_eq!((list.sandbox, list.games.len()), (None, 0));
    assert!(y.state().steam.is_none());
}

/// A run does not see what lies in the HOME, where the folder is mounted
/// over it: the game would be loaded a second time. It stays the
/// sandbox's own, for its own Steam to change.
#[test]
fn test_a_game_the_sandbox_installed_itself_is_not_ordered_for_the_folder() {
    covers!("F-STM-01");
    let y = shared(35800);
    install(
        &y.home().join(".local/share/Steam/steamapps"),
        RACER,
        "Demo Racer",
    );
    let racer = game(&y, RACER);
    assert!(racer.installed && !racer.removable);
    assert_eq!(racer.place, Some(SteamPlace::Sandbox));
    assert_eq!(racer.sandboxes, [sid("stream-a")]);
    for action in [
        SteamAction::Install,
        SteamAction::Update,
        SteamAction::Remove,
    ] {
        let refused = ops::order(y.ctx(), &ask(action, RACER)).unwrap_err();
        assert_eq!(refused.code, Code::Invalid);
        assert!(
            refused.extra["fields"].get("appid").is_some(),
            "{refused:?}"
        );
    }
    let mut all = ask(SteamAction::Update, RACER);
    all.appid = None;
    assert_eq!(ops::order(y.ctx(), &all).unwrap().orders, []);
}

/// Steam keeps an upright picture of some games, in the app's folder or
/// one level deeper in a folder named by a hash.
#[test]
fn test_a_picture_of_steams_cache_is_served_and_no_link_followed() {
    covers!("F-STM-01");
    let y = shared(35500);
    let cache = y.home().join(cache::PICTURES);
    let (png, jpeg) = (b"\x89PNG\r\n\x1a\nrest", b"\xff\xd8\xff\xe0rest");
    let of = |appid| ops::art(y.ctx(), &SteamGamesQuery::default(), appid);
    assert!(!game(&y, RACER).art);
    assert_eq!(of(RACER).unwrap_err().code, Code::NotFound);

    put(cache.join(format!("{RACER}/library_600x900.jpg")), png);
    put(
        cache.join(format!("{TILES}/notahash/library_capsule.jpg")),
        jpeg,
    );
    assert!(game(&y, RACER).art && !game(&y, TILES).art);
    assert_eq!(of(RACER).unwrap().mime, "image/png");
    let hash = "0123456789abcdef0123456789abcdef01234567";
    put(
        cache.join(format!("{TILES}/{hash}/library_capsule.jpg")),
        jpeg,
    );
    assert!(game(&y, TILES).art);
    let tiles = of(TILES).unwrap();
    assert_eq!(
        (tiles.mime, tiles.data.as_slice()),
        ("image/jpeg", &jpeg[..])
    );

    // What runs in the sandbox writes there: a link leads nowhere.
    let upright = cache.join(format!("{RACER}/library_600x900.jpg"));
    fs::remove_file(&upright).unwrap();
    put(y.s.w.root().join("secret.png"), png);
    std::os::unix::fs::symlink(y.s.w.root().join("secret.png"), &upright).unwrap();
    assert!(!game(&y, RACER).art);
    assert_eq!(of(RACER).unwrap_err().code, Code::NotFound);
    put(cache.join("7/library_600x900.jpg"), "no picture");
    assert_eq!(of(7).unwrap_err().code, Code::NotFound);
}
