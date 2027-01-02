//! The games an account owns, read from files in the layout of Steam's
//! caches ([`podstage_testkit::steam_cache`]): what is listed, what is not, and what a file that is
//! not as expected does.

use std::fs;

use podstage_core::steam::owned::{self, Owned, tools};
use podstage_proto::Code;
use podstage_testkit::covers;
use tempfile::TempDir;

use podstage_testkit::steam_cache::{self as cache, App, Cache, Depot, Package};

fn read(cache: &Cache) -> Owned {
    let home = TempDir::new().unwrap();
    cache.write(home.path());
    owned::read(home.path()).unwrap()
}

#[test]
fn test_only_games_with_a_licence_are_listed() {
    covers!("F-STM-01");
    let out = read(
        &Cache::new()
            .package(Package::new(10, &[1001, 1002, 1003, 1004, 1005]))
            .package(Package::new(0, &[1006, 1007]))
            .app(App::game(1001, "Demo Racer", "Demo Racer"))
            .app(App::kind(1002, "Demo Racer Soundtrack", "DLC"))
            .app(App::kind(1003, "Proton Demo", "Tool"))
            .app(App::kind(1004, "Racer Trial", "Demo"))
            .app(App::kind(1005, "Spelled Small", "game").dir("small"))
            .app(App::game(1006, "Free Racer", "free"))
            .app(App::kind(1007, "A Config", "Config"))
            .app(App::game(1900, "Not Owned", "other")),
    );
    let names: Vec<&str> = out.games.values().map(|g| g.name.as_str()).collect();
    assert_eq!(names, ["Demo Racer", "Spelled Small", "Free Racer"]);
    assert_eq!(out.unnamed, 0);
}

#[test]
fn test_a_licence_without_the_info_an_install_needs_is_counted() {
    covers!("F-STM-01");
    let out = read(
        &Cache::new()
            .package(Package::new(10, &[1001, 1002, 1003, 1004]))
            .app(App::game(1001, "Demo Racer", "Demo Racer"))
            .app(App::game(1002, "No Folder", ""))
            .app(App::game(1003, "Leaves The Library", "../outside")),
    );
    assert_eq!(out.games.keys().collect::<Vec<_>>(), [&1001]);
    assert_eq!(out.unnamed, 3);
}

#[test]
fn test_a_package_without_a_licence_lists_nothing() {
    covers!("F-STM-01");
    let out = read(
        &Cache::new()
            .package(Package::new(10, &[1001]).licence(0))
            .package(Package::new(11, &[1002]).status(3))
            .app(App::game(1001, "Demo Racer", "a"))
            .app(App::game(1002, "Demo Racer 2", "b")),
    );
    assert_eq!(out, Owned::default());
}

#[test]
fn test_the_size_counts_the_depots_of_this_system() {
    covers!("F-STM-01");
    let out = read(
        &Cache::new()
            .package(Package::new(10, &[1001, 1002, 1003, 1101]))
            .app(
                App::game(1001, "Native", "native")
                    .os("windows,macos,linux")
                    .depot(Depot::new(1).size(1000))
                    .depot(Depot::new(2).size(200).os("linux"))
                    .depot(Depot::new(3).size(9000).os("windows"))
                    .depot(Depot::new(4).size(30).language("english"))
                    .depot(Depot::new(5).size(9000).language("german"))
                    .depot(Depot::new(6).size(9000).of_app(228_980))
                    .depot(Depot::new(7).size(4).dlc(1101))
                    .depot(Depot::new(8).size(9000).dlc(1102))
                    .depot(Depot::new(9).size(9000).arch("32")),
            )
            .app(
                App::game(1002, "Windows Only", "windows")
                    .os("windows")
                    .depot(Depot::new(1).size(70).os("windows"))
                    .depot(Depot::new(2).size(9000).os("macos")),
            )
            .app(App::game(1003, "No Size", "none")),
    );
    let of = |id: u32| (out.games[&id].linux, out.games[&id].bytes);
    assert_eq!(of(1001), (true, Some(1234)));
    assert_eq!(of(1002), (false, Some(70)));
    assert_eq!(of(1003), (false, None));
}

#[test]
fn test_without_a_list_of_licences_nothing_is_owned() {
    covers!("F-STM-01");
    let home = TempDir::new().unwrap();
    assert_eq!(owned::read(home.path()).unwrap(), Owned::default());
}

#[test]
fn test_a_list_of_licences_that_does_not_read_is_an_error() {
    covers!("F-STM-01");
    let home = TempDir::new().unwrap();
    let cache = Cache::new()
        .package(Package::new(10, &[1001]))
        .app(App::game(1001, "Demo Racer", "a"));
    cache.write(home.path());
    let file = home.path().join(cache::PACKAGES);
    let whole = fs::read(&file).unwrap();
    for cut in (0..whole.len()).step_by(7) {
        fs::write(&file, &whole[..cut]).unwrap();
        assert_eq!(
            owned::read(home.path()).unwrap_err().code,
            Code::Invalid,
            "cut at {cut}"
        );
    }
    let mut other = whole.clone();
    other[0] ^= 1;
    fs::write(&file, &other).unwrap();
    assert_eq!(owned::read(home.path()).unwrap_err().code, Code::Invalid);

    // A link could lead to another account's file.
    let outside = home.path().join("outside.vdf");
    fs::write(&outside, &whole).unwrap();
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&outside, &file).unwrap();
    assert!(owned::read(home.path()).is_err());
}

#[test]
fn test_an_app_info_file_that_does_not_read_leaves_its_apps_unnamed() {
    covers!("F-STM-01");
    let home = TempDir::new().unwrap();
    let cache = Cache::new()
        .package(Package::new(10, &[1001, 1002]))
        .app(App::game(1001, "Demo Racer", "a").file(0x0a))
        .app(App::game(1002, "Demo Racer 2", "b").file(0xff));
    cache.write(home.path());
    let file = home.path().join(cache::APPS).join("appinfo_0a.vdf");
    let whole = fs::read(&file).unwrap();
    for cut in (0..whole.len()).step_by(7) {
        fs::write(&file, &whole[..cut]).unwrap();
        let out = owned::read(home.path()).unwrap();
        assert_eq!(
            out.games.keys().collect::<Vec<_>>(),
            [&1002],
            "cut at {cut}"
        );
        assert_eq!(out.unnamed, 1, "cut at {cut}");
    }
    // Every byte of the head, the index and the strings may be anything.
    for at in (0..whole.len()).step_by(3) {
        let mut bytes = whole.clone();
        bytes[at] = 0xff;
        fs::write(&file, &bytes).unwrap();
        assert!(owned::read(home.path()).unwrap().games.contains_key(&1002));
    }
}

#[test]
fn test_no_token_of_a_file_is_in_what_is_returned_or_shown() {
    covers!("F-STM-01");
    let out = read(
        &Cache::new()
            .package(Package::new(10, &[1001]))
            .app(App::game(1001, "Demo Racer", "a")),
    );
    let shown = format!("{out:?}");
    assert!(!shown.contains(&cache::TOKEN.to_string()), "{shown}");
}

/// Steam names its compat tools with the runtime each one needs.
#[test]
fn test_a_tool_comes_after_what_it_needs() {
    covers!("F-STM-03");
    let home = TempDir::new().unwrap();
    let tool = |id, name: &str, dir: &str| {
        let depot = Depot::new(id + 1).os("linux").size(700);
        App::kind(id, name, "Tool").dir(dir).depot(depot)
    };
    Cache::new()
        .tool(
            "proton_demo",
            tool(2001, "Proton Demo", "Proton - Demo"),
            Some(2010),
        )
        .tool(
            "runtime_demo",
            tool(2010, "Runtime", "SteamLinuxRuntime_demo"),
            None,
        )
        .tool("proton_bare", App::kind(2020, "Proton Bare", "Tool"), None)
        .tool(
            "proton_loop",
            tool(2030, "Proton Loop", "Proton Loop"),
            Some(2030),
        )
        .write(home.path());
    let needed = |name| tools::needed(home.path(), name);
    let ids = |name| needed(name).iter().map(|t| t.appid).collect::<Vec<_>>();
    assert_eq!(ids("proton_demo"), [2010, 2001]);
    let proton = needed("proton_demo").pop().unwrap();
    assert_eq!(proton.name, "Proton Demo");
    assert_eq!(proton.installdir, "Proton - Demo");
    assert_eq!(proton.bytes, Some(700));
    assert_eq!(ids("runtime_demo"), [2010]);
    for none in ["proton_bare", "proton_loop", "GE-Demo", ""] {
        assert_eq!(ids(none), [0; 0], "{none}");
    }
}

/// An app info file: an index of (app, offset, size) over `data`.
fn app_file(index: &[(u32, u32, u32)], strings: &[u8], data: &[u8]) -> Vec<u8> {
    let names = strings.iter().filter(|&&b| b == 0).count();
    let mut out = Vec::new();
    for n in [0x0756_442A, 1, 0, 256] {
        out.extend_from_slice(&u32::to_le_bytes(n));
    }
    let sizes = [
        index.len(),
        index.len() * 80,
        names,
        strings.len(),
        data.len(),
        0,
        0,
    ];
    for n in sizes {
        out.extend_from_slice(&u32::try_from(n).unwrap().to_le_bytes());
    }
    for (app, offset, size) in index {
        let mut entry = [0; 80];
        entry[..4].copy_from_slice(&app.to_le_bytes());
        entry[4..8].copy_from_slice(&offset.to_le_bytes());
        entry[8..12].copy_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&entry);
    }
    out.extend_from_slice(strings);
    out.extend_from_slice(data);
    out
}

/// A map of `n` empty strings under the first key of the file.
fn empty_strings(n: usize) -> Vec<u8> {
    let mut data = vec![0xcd; 20];
    for _ in 0..n {
        data.extend_from_slice(&[1, 0, 0, 0, 0, 0]);
    }
    data.push(8);
    data
}

/// Reads the games of an account with `RACER` in the cache and `file` as
/// one more app info file, in its own thread: a reader that does not end
/// fails the test instead of stopping it.
fn read_with(file: Vec<u8>, licensed: &[u32]) -> Owned {
    let home = TempDir::new().unwrap();
    Cache::new()
        .package(Package::new(10, licensed))
        .app(App::game(1001, "Demo Racer", "Demo Racer").file(0x10))
        .write(home.path());
    let at = ".local/share/Steam/appcache/appinfo/appinfo_20.vdf";
    fs::write(home.path().join(at), file).unwrap();
    let (said, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = said.send(owned::read(home.path()).unwrap());
    });
    let limit = std::time::Duration::from_secs(5);
    heard.recv_timeout(limit).expect("the reader does not end")
}

/// A game in the container can write these files. Their size is bounded,
/// and so is the work for one: no app's data counts twice.
#[test]
fn test_an_index_that_names_one_map_again_and_again_is_not_read() {
    covers!("F-STM-01");
    let data = empty_strings(100_000);
    let size = u32::try_from(data.len()).unwrap();
    let apps: Vec<u32> = (1001..51_001).collect();
    let index: Vec<_> = apps.iter().map(|app| (*app, 0, size)).collect();
    let out = read_with(app_file(&index, b"k\0", &data), &apps);
    assert_eq!(out.games.keys().collect::<Vec<_>>(), [&1001]);

    // Each a byte further into the same data, and sizes that say so.
    let index: Vec<_> = (0..50_000)
        .map(|n| (1001 + n, n * 6, size - n * 6))
        .collect();
    let out = read_with(app_file(&index, b"k\0", &data), &apps);
    assert_eq!(out.games.keys().collect::<Vec<_>>(), [&1001]);

    // Sizes that add up, offsets outside.
    let index = [(1001, 0, 30), (1002, u32::MAX, 30)];
    let out = read_with(app_file(&index, b"k\0", &data), &apps);
    assert_eq!(out.games.keys().collect::<Vec<_>>(), [&1001]);
}

/// One long key name in every field: names are not copied.
#[test]
fn test_a_long_key_name_costs_no_memory_per_field() {
    covers!("F-STM-01");
    let mut strings = vec![b'k'; 8 << 20];
    strings.push(0);
    let data = empty_strings(200_000);
    let size = u32::try_from(data.len()).unwrap();
    let out = read_with(app_file(&[(1002, 0, size)], &strings, &data), &[1001, 1002]);
    assert_eq!(out.games.keys().collect::<Vec<_>>(), [&1001]);
    assert_eq!(out.unnamed, 1);
}

/// A game that reads, with `more` empty fields beside what it needs.
fn padded_game(more: usize) -> (&'static [u8], Vec<u8>) {
    let mut data = vec![0xcd; 20];
    let mut field = |kind: u8, key: u32, value: &[u8]| {
        data.push(kind);
        data.extend_from_slice(&key.to_le_bytes());
        data.extend_from_slice(value);
    };
    field(0, 0, b"");
    field(1, 1, b"Game\0");
    field(1, 2, b"Padded\0\x08");
    field(0, 3, b"");
    field(1, 4, b"padded\0\x08");
    for _ in 0..more {
        field(1, 5, b"\0");
    }
    data.push(8);
    (b"common\0type\0name\0config\0installdir\0x\0", data)
}

/// More fields than any app or package of Steam has, more names than any
/// file: it counts as one that does not read.
#[test]
fn test_a_file_of_too_many_fields_is_not_read() {
    covers!("F-STM-01");
    let both = [1001, 1002];
    for (more, games) in [(1000, 2), (1 << 18, 1)] {
        let (names, data) = padded_game(more);
        let index = [(1002, 0, u32::try_from(data.len()).unwrap())];
        let out = read_with(app_file(&index, names, &data), &both);
        assert_eq!(out.games.len(), games, "{more}");
    }
    // One name of a length no key of Steam has.
    for (length, games) in [(1 << 10, 2), ((1 << 10) + 1, 1)] {
        let (names, data) = padded_game(0);
        let names = [names, &vec![b'k'; length], b"\0"].concat();
        let index = [(1002, 0, u32::try_from(data.len()).unwrap())];
        let out = read_with(app_file(&index, &names, &data), &both);
        assert_eq!(out.games.len(), games, "{length}");
    }

    let (names, data) = padded_game(0);
    let names = [names, &vec![0; 1 << 18]].concat();
    let index = [(1002, 0, u32::try_from(data.len()).unwrap())];
    let out = read_with(app_file(&index, &names, &data), &both);
    assert_eq!(out.games.len(), 1);

    let home = TempDir::new().unwrap();
    let apps: Vec<u32> = (1..=1 << 18).collect();
    let cache = Cache::new().package(Package::new(10, &apps));
    cache.write(home.path());
    assert_eq!(owned::read(home.path()).unwrap_err().code, Code::Invalid);
}

/// All files together are read to a limit of their own, those too large
/// for one among them.
#[test]
fn test_the_app_info_files_share_one_limit() {
    covers!("F-STM-01");
    for size in [15 << 20, 17 << 20] {
        let home = TempDir::new().unwrap();
        Cache::new()
            .package(Package::new(10, &[1001, 1002]))
            .app(App::game(1001, "Demo Racer", "Demo Racer").file(0))
            .app(App::game(1002, "Late Racer", "late").file(0xff))
            .write(home.path());
        let at = home.path().join(".local/share/Steam/appcache/appinfo");
        let filler = vec![0; size];
        for number in 1..=5 {
            fs::write(at.join(format!("appinfo_{number:02x}.vdf")), &filler).unwrap();
        }
        let out = owned::read(home.path()).unwrap();
        assert_eq!(out.games.keys().collect::<Vec<_>>(), [&1001], "{size}");
        assert_eq!(out.unnamed, 1);
    }
}

/// A name goes to every client in the list: one of some megabytes is none.
#[test]
fn test_a_game_with_an_endless_name_counts_as_unnamed() {
    covers!("F-STM-01");
    let home = TempDir::new().unwrap();
    let long = "n".repeat(5 << 10);
    Cache::new()
        .package(Package::new(10, &[1001, 1002]))
        .app(App::game(1001, "Demo Racer", "Demo Racer"))
        .app(App::game(1002, &long, "late"))
        .write(home.path());
    let out = owned::read(home.path()).unwrap();
    assert_eq!(out.games.keys().collect::<Vec<_>>(), [&1001]);
}
