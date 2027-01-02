//! Updates of the desktop Steam's own games, for a sandbox that writes its
//! libraries.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use podstage_core::ops::steam as ops;
use podstage_core::ops::steam::run::Worked;
use podstage_core::sandbox::overlay;
use podstage_proto::Code;
use podstage_proto::api::{LibraryUpdate, SteamAction, SteamGame, SteamOrderState, SteamWait};
use podstage_testkit::{covers, sid, steam_cache as cache};

use super::back::work_with;
use super::yard::*;

const DEPOT: u32 = 1003;
const DLC: u32 = 1004;
pub const REDISTRIBUTABLES: u32 = 228980;

/// What a manifest says of its version beside the head.
pub fn built(build: u32, more: &str) -> String {
    format!(
        "\t\"LastUpdated\"\t\t\"17{build}\"\n\t\"buildid\"\t\t\"{build}\"\n\
         \t\"InstalledDepots\"\n\t{{\n\t\t\"{DEPOT}\"\n\t\t{{\n\
         \t\t\t\"manifest\"\t\t\"70{build}\"\n\t\t}}\n\t}}\n{more}"
    )
}

/// What of the desktop's manifest no update may change.
pub const KEPT: &str = "\t\"LastOwner\"\t\t\"76561190000000001\"\n\
                    \t\"AutoUpdateBehavior\"\t\t\"1\"\n\
                    \t\"UserConfig\"\n\t{\n\t\t\"language\"\t\t\"german\"\n\t}\n\
                    \t\"SomethingNew\"\n\t{\n\t\t\"a\"\t\t\"b\"\n\t}\n";

pub struct Desk {
    pub y: Arc<Yard>,
    /// The desktop's `steamapps`.
    pub at: PathBuf,
}

/// The sandbox writes the desktop's library, in which a game of build 10
/// lies, and its Steam knows of build 12.
pub fn desk(base: u16) -> Desk {
    let y = at_home(base);
    y.s.config("steam = true\nlibrary_rw = true", "steam = true");
    let home = y.ctx().paths.home.clone().unwrap();
    let at = home.join(".local/share/Steam/steamapps");
    install(&at, RACER, "Demo Racer");
    manifest(&at, RACER, "Demo Racer", 4, &built(10, KEPT));
    knows(&y.home(), &[RACER, TILES], 12);
    maps(y.steamapps.parent().unwrap(), "proton_x", "");
    Desk { y: Arc::new(y), at }
}

/// The Steam in `root` runs the games for Windows with `all`, and
/// [`RACER`] with `tool`.
pub fn maps(root: &Path, all: &str, tool: &str) {
    let text = format!(
        "\"InstallConfigStore\" {{ \"Software\" {{ \"Valve\" {{ \"Steam\" {{\n\
         \"CompatToolMapping\" {{ \"0\" {{ \"name\" \"{all}\" }}\n\
         \"{RACER}\" {{ \"name\" \"{tool}\" }} }}\n}} }} }} }}\n"
    );
    fs::create_dir_all(root.join("config")).unwrap();
    fs::write(root.join("config/config.vdf"), text).unwrap();
}

pub fn knows(home: &Path, licensed: &[u32], build: u32) {
    let mut all = cache::Cache::new().package(cache::Package::new(5, licensed));
    for (appid, name) in [(RACER, "Demo Racer"), (TILES, "Tiles")] {
        all = all.app(cache::App::game(appid, name, name).build("public", build));
    }
    all.write(home);
}

pub fn field(text: &str, key: &str) -> Option<String> {
    let (_, rest) = text.split_once(&format!("\"{key}\"\t\t\""))?;
    Some(rest.split_once('"')?.0.to_owned())
}

impl Desk {
    pub fn game(&self, appid: u32) -> SteamGame {
        let of = Some(&sid("stream-a"));
        let list = ops::games(self.y.ctx(), of).unwrap();
        list.games.into_iter().find(|g| g.appid == appid).unwrap()
    }

    /// The desktop's manifest.
    pub fn says(&self) -> String {
        read_manifest(&self.at, RACER).unwrap()
    }

    /// The binds of the last container from the desktop's library.
    pub fn binds(&self) -> Vec<String> {
        let args = self.y.s.last_run();
        let binds = args.windows(2).filter(|w| w[0] == "-v");
        let of = |bind: &String| bind.starts_with(self.at.to_str().unwrap());
        binds.map(|w| w[1].clone()).filter(of).collect()
    }

    pub fn files(&self) -> String {
        fs::read_to_string(self.at.join("common/Demo Racer/game.bin")).unwrap()
    }

    /// Steam updates the game after `after` seconds of the `run`-th run: the
    /// files through the sandbox's link, and its own manifest.
    fn updates(&self, run: u32, after: u64, build: u32) {
        let home = self.y.steamapps.clone();
        self.y.steam(run, after, move || {
            let asked = read_manifest(&home, RACER).expect("the sandbox has a manifest");
            assert_eq!(field(&asked, "StateFlags").unwrap(), "6", "{asked}");
            assert_eq!(field(&asked, "buildid").unwrap(), "10", "{asked}");
            steam_wrote(&home, build);
        });
    }
}

pub fn open(procs: &podstage_testkit::FakeProcs, home: &Path) {
    procs
        .add_complete(3002, "steamwebhelper")
        .home(home.to_str().unwrap());
}

/// What a finished update to `build` leaves, by way of the HOME.
pub fn steam_wrote(home: &Path, build: u32) {
    let game = home.join("common/Demo Racer/game.bin");
    fs::write(game, format!("build {build}")).unwrap();
    let more = "\t\"LastOwner\"\t\t\"76561190000000002\"\n\t\"SizeOnDisk\"\t\t\"9\"\n\
                \t\"BytesToStage\"\t\t\"9\"\n";
    manifest(home, RACER, "Demo Racer", 4, &built(build, more));
}

#[test]
fn test_an_update_of_the_desktops_game_is_taken_where_the_sandbox_writes_it() {
    covers!("F-STM-01");
    let d = desk(36000);
    let racer = d.game(RACER);
    assert_eq!(racer.update, Some(LibraryUpdate::Waiting));
    assert!(racer.updatable && !racer.removable);
    // Nothing else of a game there is changed.
    for action in [SteamAction::Install, SteamAction::Remove] {
        let refused = ops::order(d.y.ctx(), &ask(action, RACER)).unwrap_err();
        assert_eq!(refused.code, Code::Invalid, "{action:?}");
    }

    let refused = |why: &str| {
        assert!(!d.game(RACER).updatable, "{why}");
        let update = ops::order(d.y.ctx(), &ask(SteamAction::Update, RACER));
        assert_eq!(update.unwrap_err().code, Code::Invalid, "{why}");
        let mut all = ask(SteamAction::Update, RACER);
        all.appid = None;
        assert_eq!(ops::order(d.y.ctx(), &all).unwrap().orders, [], "{why}");
    };
    let desktop = |flags: u32, build: u32, more: &str| {
        manifest(&d.at, RACER, "Demo Racer", flags, &built(build, more));
    };
    desktop(4, 12, "");
    refused("nothing waits");
    for flags in [1030, 518, 262, 38, 2] {
        desktop(flags, 10, "");
        refused("the desktop's Steam is at it, or the game is broken");
    }
    desktop(
        4,
        10,
        "\t\"UserConfig\"\n\t{\n\t\t\"BetaKey\"\t\t\"beta\"\n\t}\n",
    );
    refused("a beta branch");
    let dlc = format!("\"{DEPOT}\"\n\t\t{{\n\t\t\t\"dlcappid\"\t\t\"{DLC}\"\n");
    let text = built(10, "").replace(&format!("\"{DEPOT}\"\n\t\t{{\n"), &dlc);
    manifest(&d.at, RACER, "Demo Racer", 4, &text);
    refused("the account lacks a DLC that is installed");
    knows(&d.y.home(), &[RACER, TILES, DLC], 12);
    assert!(d.game(RACER).updatable, "the account has the DLC");

    desktop(6, 10, "");
    assert!(d.game(RACER).updatable, "Steam itself says that it waits");
    let half = d.at.join(format!("downloading/{RACER}"));
    fs::create_dir_all(&half).unwrap();
    assert!(d.game(RACER).updatable, "an empty folder is no download");
    fs::write(half.join("part"), "x").unwrap();
    refused("the desktop's Steam has begun to load it");
    fs::remove_file(half.join("part")).unwrap();

    knows(&d.y.home(), &[TILES], 12);
    let mut all = ask(SteamAction::Update, RACER);
    assert_eq!(
        ops::order(d.y.ctx(), &all).unwrap_err().code,
        Code::Invalid,
        "the account does not own it"
    );
    all.appid = None;
    assert_eq!(ops::order(d.y.ctx(), &all).unwrap().orders, []);
    knows(&d.y.home(), &[RACER, TILES], 12);

    d.y.s.config(
        "steam = true\nlibrary_rw = true\napps = [7]",
        "steam = true",
    );
    refused("the sandbox does not show it");
    d.y.s
        .config("steam = true", "steam = true\nlibrary_rw = true");
    refused("the sandbox does not write the library");
}

/// Every game podstage installed, and of the desktop's those that wait.
#[test]
fn test_update_all_takes_the_desktops_waiting_games_along() {
    covers!("F-STM-01");
    let d = desk(36100);
    install(&d.at, TILES, "Tiles");
    manifest(&d.at, TILES, "Tiles", 4, &built(12, ""));
    let mut all = ask(SteamAction::Update, RACER);
    all.appid = None;
    let told = ops::order(d.y.ctx(), &all).unwrap();
    let ordered: Vec<u32> = told.orders.iter().map(|o| o.appid).collect();
    assert_eq!(ordered, [RACER]);
}

#[test]
fn test_the_desktops_game_is_updated_and_its_manifest_says_so() {
    covers!("F-STM-03");
    let d = desk(36200);
    install(&d.at, TILES, "Tiles");
    install(&d.at, REDISTRIBUTABLES, "Steamworks Shared");
    d.y.order(SteamAction::Update, RACER);
    let (at, seen) = (d.at.clone(), Arc::new(std::sync::Mutex::new(String::new())));
    let out = seen.clone();
    d.y.steam(1, 10, move || {
        *out.lock().unwrap() = read_manifest(&at, RACER).unwrap();
    });
    d.updates(1, 20, 12);
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(d.y.orders(), []);
    d.y.assert_ended();
    assert_eq!(d.y.runs(), 1);

    // While Steam works the desktop's Steam must not start it as it is.
    let during = seen.lock().unwrap().clone();
    assert_eq!(field(&during, "StateFlags").unwrap(), "6");
    assert_eq!(field(&during, "buildid").unwrap(), "10");

    assert_eq!(d.files(), "build 12");
    let want = format!(
        "\"AppState\"\n{{\n\t\"appid\"\t\t\"{RACER}\"\n\t\"name\"\t\t\"Demo Racer\"\n\
         \t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"Demo Racer\"\n{KEPT}"
    );
    let now = d.says();
    assert!(now.starts_with(&want), "{now}");
    assert_eq!(now.matches("\"buildid\"").count(), 1, "{now}");
    assert_eq!(now.matches("\"InstalledDepots\"").count(), 1, "{now}");
    for said in [
        "\"buildid\"\t\t\"12\"",
        "\"manifest\"\t\t\"7012\"",
        "\"SizeOnDisk\"\t\t\"9\"",
    ] {
        assert!(now.contains(said), "{said}: {now}");
    }
    assert!(!now.contains("BytesToStage"), "{now}");
    let racer = d.game(RACER);
    assert_eq!(racer.update, Some(LibraryUpdate::Current));
    assert!(!racer.updatable);

    // Steam could write this game and the redistributables, which an update
    // can need more of; a play session writes all.
    let whole = |path: &Path| format!("{0}:{0}", path.display());
    let (game, parts) = ("common/Demo Racer", "common/Steamworks Shared");
    let (game, parts) = (whole(&d.at.join(game)), whole(&d.at.join(parts)));
    assert_eq!(d.binds(), [whole(&d.at) + ":ro", game, parts]);
    d.y.s.start("stream-a").unwrap();
    assert_eq!(d.binds(), [whole(&d.at)]);
}

/// Steam updates whatever it finds outdated, also beside an install: no
/// game of the desktop is half updated when the run ends. The
/// redistributables an install needs go where the others are.
#[test]
fn test_an_install_cannot_write_the_desktops_games() {
    covers!("F-STM-03");
    let d = desk(40600);
    install(&d.at, REDISTRIBUTABLES, "Steamworks Shared");
    d.y.order(SteamAction::Install, TILES);
    d.y.loads(1, 20, TILES, "Tiles");
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(d.y.orders(), []);
    let lib = d.at.display();
    let parts = format!("{lib}/common/Steamworks Shared");
    assert_eq!(
        d.binds(),
        [format!("{lib}:{lib}:ro"), format!("{parts}:{parts}")]
    );
}

/// An update that ends early is one the desktop's Steam knows of: it goes
/// on with it, or the next order does.
#[test]
fn test_an_update_cut_off_stays_one_that_waits() {
    covers!("F-STM-03");
    let d = desk(36300);
    d.y.order(SteamAction::Update, RACER);
    for run in [1, 2] {
        let file =
            d.y.ctx()
                .paths
                .share_dir(&sid("stream-a"))
                .join("stream.json");
        d.y.steam(run, 10, move || say(&file, "idle"));
    }
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    let orders = d.y.orders();
    assert_eq!(orders[0].state, SteamOrderState::Failed);
    let why = orders[0].why.as_deref().unwrap();
    assert!(why.starts_with("Steam ended before"), "{why}");
    let want = built(10, KEPT);
    let now = d.says();
    assert!(now.contains(&want), "{now}");
    assert_eq!(field(&now, "StateFlags").unwrap(), "6");
    assert!(d.game(RACER).updatable);
}

/// The desktop's Steam has its manifests in its hands: nothing is written
/// then, and the update is not loaded twice.
#[test]
fn test_a_desktop_steam_that_opens_is_told_later() {
    covers!("F-STM-04");
    let d = desk(36400);
    d.y.order(SteamAction::Update, RACER);
    let (home, procs) = (d.y.steamapps.clone(), d.y.s.procs.clone());
    let desktop = d.y.ctx().paths.home.clone().unwrap();
    d.y.steam(1, 20, move || {
        steam_wrote(&home, 12);
        open(&procs, &desktop);
    });
    assert_eq!(d.y.work().unwrap(), Worked::Waits(SteamWait::DesktopSteam));
    assert_eq!(d.y.orders()[0].state, SteamOrderState::Waiting);
    let now = d.says();
    assert_eq!(field(&now, "buildid").unwrap(), "10", "{now}");

    d.y.s.procs.remove(3002);
    let home = d.y.steamapps.clone();
    d.y.steam(2, 10, move || {
        let asked = read_manifest(&home, RACER).unwrap();
        assert_eq!(field(&asked, "buildid").unwrap(), "12", "{asked}");
        steam_wrote(&home, 12);
    });
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(field(&d.says(), "buildid").unwrap(), "12");
    assert_eq!(field(&d.says(), "StateFlags").unwrap(), "4");
}

/// A remove goes first and takes its time: the desktop's Steam can open
/// meanwhile.
#[test]
fn test_a_desktop_steam_that_opens_during_a_remove_keeps_its_manifest() {
    covers!("F-STM-04");
    let d = desk(38900);
    install(&d.y.steamapps, TILES, "Tiles");
    d.y.order(SteamAction::Remove, TILES);
    d.y.order(SteamAction::Update, RACER);
    let before = d.says();
    let desktop = d.y.ctx().paths.home.clone().unwrap();
    let came = work_with(&d.y, "removing Tiles", || open(&d.y.s.procs, &desktop));
    assert_eq!(came, Worked::Waits(SteamWait::DesktopSteam));
    assert_eq!((d.says(), d.y.runs()), (before, 0));
    let orders = d.y.orders();
    assert_eq!(orders.len(), 1, "the remove is done");
    assert_eq!(orders[0].state, SteamOrderState::Waiting);
}

/// The sandbox updated or changed the game in its overlay before it wrote
/// the library: its manifest may be ahead of files that are the old ones.
/// Nothing of that reaches the desktop's manifest, and the upper goes.
#[test]
fn test_a_sandbox_manifest_ahead_of_the_files_is_not_believed() {
    covers!("F-STM-03");
    for (base, upper, ahead) in [
        (36500, true, 12),
        (36600, false, 12),
        // Of the same version, with a changed file.
        (40700, true, 10),
    ] {
        let d = desk(base);
        fs::create_dir_all(d.y.steamapps.join("common")).unwrap();
        let link = d.y.steamapps.join("common/Demo Racer");
        std::os::unix::fs::symlink(d.at.join("common/Demo Racer"), &link).unwrap();
        manifest(&d.y.steamapps, RACER, "Demo Racer", 4, &built(ahead, ""));
        let dirs = overlay::dirs(d.y.ctx(), &d.y.home(), &d.at);
        let stale = dirs.upper.join("common/Demo Racer");
        if upper {
            fs::create_dir_all(&stale).unwrap();
            fs::write(stale.join("game.bin"), "build 12").unwrap();
        }
        d.y.order(SteamAction::Update, RACER);
        d.updates(1, 20, 12);
        assert_eq!(d.y.work().unwrap(), Worked::Done);
        assert_eq!(d.files(), "build 12");
        assert_eq!(field(&d.says(), "buildid").unwrap(), "12");
        assert!(!stale.exists(), "it would hide the new files in an overlay");
    }
}

/// Steam puts an update off to a time of its own and notes it in the
/// manifest. An order is for now.
#[test]
fn test_an_update_steam_put_off_is_asked_for_now() {
    covers!("F-STM-03");
    let later = "\t\"ScheduledAutoUpdate\"\t\t\"1893456000\"\n";
    for (base, in_home) in [(37000, false), (37100, true)] {
        let d = desk(base);
        manifest(&d.at, RACER, "Demo Racer", 6, &built(10, later));
        if in_home {
            manifest(&d.y.steamapps, RACER, "Demo Racer", 6, &built(10, later));
        }
        d.y.order(SteamAction::Update, RACER);
        let home = d.y.steamapps.clone();
        d.y.steam(1, 10, move || {
            let asked = read_manifest(&home, RACER).unwrap();
            assert!(!asked.contains("ScheduledAutoUpdate"), "{asked}");
        });
        d.updates(1, 20, 12);
        assert_eq!(d.y.work().unwrap(), Worked::Done);
        let now = d.says();
        assert!(!now.contains("ScheduledAutoUpdate"), "{now}");
    }
}

/// A half download stays when a session goes first.
#[test]
fn test_a_half_download_of_the_desktops_game_goes_on() {
    covers!("F-STM-03");
    let d = desk(36700);
    d.y.order(SteamAction::Update, RACER);
    let (home, procs) = (d.y.steamapps.clone(), d.y.s.procs.clone());
    let desktop = d.y.ctx().paths.home.clone().unwrap();
    let half = home.join(format!("downloading/{RACER}/part"));
    let part = half.clone();
    d.y.steam(1, 10, move || {
        fs::create_dir_all(part.parent().unwrap()).unwrap();
        fs::write(&part, "half").unwrap();
        manifest(&home, RACER, "Demo Racer", 1030, &built(10, ""));
        open(&procs, &desktop);
    });
    assert_eq!(d.y.work().unwrap(), Worked::Waits(SteamWait::DesktopSteam));
    d.y.s.procs.remove(3002);
    let (home, part) = (d.y.steamapps.clone(), half.clone());
    d.y.steam(2, 10, move || {
        assert!(part.exists(), "what was loaded is there");
        steam_wrote(&home, 12);
    });
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(field(&d.says(), "buildid").unwrap(), "12");
}

/// What changed since the order was taken: the order says why, and the
/// desktop's library is as it was.
#[test]
fn test_an_order_the_sandbox_may_not_do_any_more_fails() {
    covers!("F-STM-03");
    let d = desk(36800);
    d.y.order(SteamAction::Update, RACER);
    d.y.s.config("steam = true", "steam = true");
    let before = d.says();
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(d.y.runs(), 0);
    let orders = d.y.orders();
    assert_eq!(orders[0].state, SteamOrderState::Failed);
    let why = orders[0].why.as_deref().unwrap();
    assert!(why.contains("desktop"), "{why}");
    assert_eq!(d.says(), before);
}

/// The files are new and the desktop's manifest cannot be written: the
/// order says it.
#[test]
fn test_a_desktop_manifest_that_cannot_be_written_fails_the_order() {
    covers!("F-STM-03");
    let d = desk(36900);
    d.y.order(SteamAction::Update, RACER);
    let (home, at) = (d.y.steamapps.clone(), d.at.clone());
    d.y.steam(1, 20, move || {
        // No depot says which files these are.
        manifest(&home, RACER, "Demo Racer", 4, "\t\"buildid\"\t\t\"12\"\n");
        assert!(at.exists());
    });
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    let orders = d.y.orders();
    assert_eq!(orders[0].state, SteamOrderState::Failed);
    let why = orders[0].why.as_deref().unwrap();
    assert!(why.contains("desktop's Steam"), "{why}");
    let now = d.says();
    assert!(now.contains(&built(10, KEPT)), "{now}");
    assert_eq!(field(&now, "StateFlags").unwrap(), "6");
}
