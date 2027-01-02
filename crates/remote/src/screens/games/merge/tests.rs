use podstage_testkit::{covers, sid};

use super::*;

fn game(id: &str, name: &str, sandboxes: &[(&str, bool)]) -> LibraryGame {
    let source = if id.starts_with("steam:") {
        LibrarySource::Steam
    } else {
        LibrarySource::Own
    };
    LibraryGame {
        id: id.to_owned(),
        name: name.to_owned(),
        source,
        origin: None,
        size_bytes: None,
        update: None,
        sandboxes: sandboxes
            .iter()
            .map(|(name, direct)| podstage_proto::api::LibrarySandbox {
                name: sid(name),
                direct: *direct,
            })
            .collect(),
    }
}

fn place(host: Key, sandbox: &str, direct: Option<&str>) -> Place {
    Place {
        host,
        sandbox: sid(sandbox),
        direct: direct.map(str::to_owned),
    }
}

fn stock<'a>(host: Key, library: &'a [LibraryGame]) -> Stock<'a> {
    Stock {
        host,
        library,
        steam: &[],
        work: None,
    }
}

fn merged(hosts: &[(Key, &[LibraryGame])]) -> Vec<Game> {
    let hosts = hosts.iter().map(|(host, library)| stock(*host, library));
    let list = Listing::of(hosts);
    assert_eq!((list.orders.len(), list.installs.len()), (0, 0));
    list.games
}

#[test]
fn test_a_game_of_two_hosts_is_listed_once() {
    covers!("F-CLT-13");
    let a = [
        game("steam:10", "Blue Racer", &[("stream-a", false)]),
        game("puzzle", "a puzzle", &[]),
    ];
    let mut there = game("steam:10", "Blauer Racer", &[("stream-b", false)]);
    there.update = Some(LibraryUpdate::Waiting);
    let mut puzzle = game("puzzle", "a puzzle", &[("stream-b", true)]);
    puzzle.update = Some(LibraryUpdate::Current);
    let b = [there, puzzle];
    let all = merged(&[(7, &a), (3, &b)]);
    let names: Vec<&str> = all.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(names, ["a puzzle", "Blue Racer"], "by name, not by case");
    assert_eq!(all[0].hosts, [7, 3], "the order of the hosts");
    assert_eq!(all[0].places, [place(3, "stream-b", Some("puzzle"))]);
    let both = [place(7, "stream-a", None), place(3, "stream-b", None)];
    assert_eq!(all[1].places, both);
    assert_eq!((&*all[1].waiting, all[1].updating.len()), (&[3][..], 0));
    assert!(all[0].waiting.is_empty());
}

#[test]
fn test_one_own_id_of_two_names_is_two_games() {
    covers!("F-CLT-13");
    let a = [game("game-1", "Red Tower", &[("stream-a", true)])];
    let b = [
        game("game-1", "Green Tower", &[("stream-a", true)]),
        // The same name from Steam is another game too.
        game("steam:5", "Red Tower", &[]),
    ];
    let all = merged(&[(1, &a), (2, &b)]);
    let of: Vec<(&str, &[Key])> = all.iter().map(|g| (&*g.name, &*g.hosts)).collect();
    let want: [(&str, &[Key]); 3] = [
        ("Green Tower", &[2]),
        ("Red Tower", &[2]),
        ("Red Tower", &[1]),
    ];
    assert_eq!(of, want);
}

fn owned(appid: u32, name: &str, sandboxes: &[&str]) -> SteamGame {
    SteamGame {
        appid,
        name: name.to_owned(),
        size_bytes: Some(u64::from(appid)),
        size_estimated: false,
        linux: true,
        installed: !sandboxes.is_empty(),
        place: None,
        update: None,
        removable: true,
        updatable: false,
        prefix: false,
        art: false,
        sandboxes: sandboxes.iter().map(|s| sid(s)).collect(),
    }
}

fn answer(sandbox: &str, place: SteamPlace, games: Vec<SteamGame>) -> SteamGames {
    SteamGames {
        sandbox: Some(sid(sandbox)),
        sandboxes: vec![sid("stream-a"), sid("stream-b")],
        place,
        free_bytes: Some(100),
        spare_bytes: 10,
        games,
        unnamed: 0,
    }
}

fn order(appid: u32, state: SteamOrderState) -> SteamOrder {
    serde_json::from_value(serde_json::json!({
        "appid": appid, "name": "Blue Racer", "action": "install",
        "sandbox": "stream-a", "state": state,
    }))
    .expect("an order")
}

fn offers(list: &Listing) -> Vec<&Offer> {
    let installs = list.installs.iter();
    let offers = installs.filter_map(|install| match install {
        Install::Offer(offer) => Some(offer),
        Install::Order(_) => None,
    });
    offers.collect()
}

/// The offers as name and where each can go.
fn rooms(list: &Listing) -> Vec<(&str, Vec<(Key, &str)>)> {
    offers(list)
        .into_iter()
        .map(|o| {
            let rooms = o.rooms.iter().map(|r| (r.host, r.sandbox.as_str()));
            (o.name.as_str(), rooms.collect())
        })
        .collect()
}

#[test]
fn test_what_the_accounts_own_besides_is_offered_once_for_a_folder() {
    covers!("F-CLT-13", "F-STM-01");
    let games = || {
        vec![
            owned(10, "Blue Racer", &["stream-b"]),
            owned(20, "Red Tower", &[]),
            owned(95, "amber coast", &[]),
        ]
    };
    let (a, b) = (sid("stream-a"), sid("stream-b"));
    let first = answer("stream-a", SteamPlace::Shared, games());
    let second = answer("stream-b", SteamPlace::Shared, games());
    let steam = [(&a, &first), (&b, &second)];
    // The library of the host has one the account's answer does not.
    let library = [game("steam:20", "Red Tower", &[("stream-a", true)])];
    let host = Stock {
        steam: &steam,
        ..stock(7, &library)
    };
    let list = Listing::of([host].into_iter());
    assert_eq!(rooms(&list), [("amber coast", vec![(7, "stream-a")])]);
    let room = &offers(&list)[0].rooms[0];
    assert!(!room.own && !room.fits(), "95 and the 10 to spare of 100");
    let names: Vec<&str> = list.games.iter().map(|g| &*g.name).collect();
    assert_eq!(names, ["Blue Racer", "Red Tower"]);
    assert_eq!(list.games[0].places, [place(7, "stream-b", None)]);
    assert_eq!(
        (&*list.games[0].managed, list.games[0].size),
        (&[7][..], Some(10))
    );
    let direct = [place(7, "stream-a", Some("steam:20"))];
    assert_eq!(list.games[1].places, direct);
    assert!(
        list.games[1].managed.is_empty(),
        "no account has it installed"
    );
}

#[test]
fn test_a_home_takes_a_game_for_its_sandbox_alone() {
    covers!("F-STM-01");
    let (a, b) = (sid("stream-a"), sid("stream-b"));
    let first = vec![
        owned(10, "Blue Racer", &["stream-a"]),
        owned(20, "Red", &[]),
    ];
    let second = vec![owned(10, "Blue Racer", &[]), owned(20, "Red", &[])];
    let first = answer("stream-a", SteamPlace::Sandbox, first);
    let second = answer("stream-b", SteamPlace::Sandbox, second);
    let steam = [(&a, &first), (&b, &second)];
    let library = [game("steam:10", "Blue Racer", &[("stream-a", false)])];
    let host = Stock {
        steam: &steam,
        ..stock(1, &library)
    };
    let list = Listing::of([host].into_iter());
    let both = vec![(1, "stream-a"), (1, "stream-b")];
    let want = [("Blue Racer", vec![(1, "stream-b")]), ("Red", both)];
    assert_eq!(rooms(&list), want);
    let room = &offers(&list)[0].rooms[0];
    assert!(room.own && room.fits());
}

#[test]
fn test_an_ordered_game_is_its_order_also_when_that_failed() {
    covers!("F-STM-01");
    let a = sid("stream-a");
    let games = vec![owned(10, "Blue Racer", &[]), owned(20, "Red Tower", &[])];
    let games = answer("stream-a", SteamPlace::Shared, games);
    let steam = [(&a, &games)];
    let mut work = SteamWork {
        run: podstage_proto::api::SteamRun::Off,
        sandbox: None,
        waits: Some(SteamWait::Session),
        orders: vec![
            order(20, SteamOrderState::Failed),
            order(10, SteamOrderState::Waiting),
            order(30, SteamOrderState::Waiting),
        ],
    };
    let listing = |work: &SteamWork| {
        let host = Stock {
            steam: &steam,
            work: Some(work),
            ..stock(1, &[])
        };
        Listing::of([host].into_iter())
    };
    let list = listing(&work);
    assert!(rooms(&list).is_empty());
    let appids = |install: &Install| match install {
        Install::Order(o) => o.order.appid,
        Install::Offer(o) => o.appid,
    };
    let listed: Vec<u32> = list.installs.iter().map(appids).collect();
    assert_eq!(listed, [10, 20, 30], "by name, not in the order they go");
    let waits: Vec<_> = list.orders.iter().map(|o| o.waits).collect();
    let said = Some(SteamWait::Session);
    assert_eq!(waits, [None, said, None], "at the one it goes on with");
    work.orders.clear();
    assert_eq!(rooms(&listing(&work)).len(), 2);

    // What is updated or removed is installed.
    work.orders = vec![order(10, SteamOrderState::Waiting)];
    work.orders[0].action = SteamAction::Remove;
    let installs = listing(&work).installs;
    assert!(matches!(&installs[..], [Install::Offer(o)] if o.appid == 20));
}
