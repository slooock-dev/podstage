//! The mDNS record: published while the LAN listener is open, moved and
//! withdrawn with it at runtime, renamed on a collision, published again
//! after an avahi restart, absent without avahi. A fake avahi answers on one
//! end of a peer-to-peer pair; no bus, no daemon, no real record. The fake
//! gives every entry group a path of its own and refuses a second live
//! group of one name, as avahi does.

use std::ffi::OsString;
use std::sync::Arc;
use std::time::Duration;

use podstage_service::ServeOpts;
use podstage_service::server::{Bus, DiscoveryOpts};
use podstage_testkit::{World, covers};

use crate::common::avahi::{
    DAEMON, Script, adds, avahi, barrier, gone, group_state, lines, owner_changed, signal, started,
    stop, until, with_discovery,
};
use crate::common::bus::{PEER, pair};
use crate::common::{LAN_ON, Request, local, opts, start_with};

#[tokio::test(flavor = "current_thread")]
async fn test_discovery_publishes_the_record() {
    covers!("F-SVC-04");
    let (script, _peer, service, _w) = started(Script::default()).await;
    let port = service.tcp_addr().expect("the LAN listener").port();
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    assert_eq!(
        lines(&script),
        [
            "EntryGroupNew".to_owned(),
            format!(
                "AddService -1 -1 0 podstage _podstage._tcp [] [] {port} [\"version={}\", \"api=2\"]",
                env!("CARGO_PKG_VERSION")
            ),
            "Commit".to_owned(),
        ]
    );
    assert_eq!(local(&service, &Request::get("/api/v1/hello")).status, 200);
    stop(service).await;
    assert_eq!(
        lines(&script).last().unwrap(),
        "Free",
        "withdrawn at the stop"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn test_discovery_follows_the_lan_switch() {
    covers!("F-SVC-04");
    // LAN access off at the start: no record and no call at all.
    let world = World::new();
    world.config("schema = 1\n");
    let (script, _peer, bus) = avahi(Script::default()).await;
    let off = start_with(&world, with_discovery(bus));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(lines(&script).is_empty(), "{:?}", lines(&script));
    assert!(!off.shared().discovery.published());
    stop(off).await;

    // On at the start, then the handle: off, on with another port.
    let (script, _peer, service, _w) = started(Script::default()).await;
    let first = service.tcp_addr().unwrap().port();
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    handle.set(None);
    until("the withdrawal", || !handle.published()).await;
    assert_eq!(lines(&script).last().unwrap(), "Free");
    handle.set(Some(52001));
    until("the record again", || handle.published()).await;
    let added = lines(&script)
        .into_iter()
        .filter(|l| l.starts_with("AddService"))
        .collect::<Vec<_>>();
    assert_eq!(added.len(), 2);
    assert!(added[0].contains(&format!(" {first} [")), "{}", added[0]);
    assert!(added[1].contains(" 52001 ["), "{}", added[1]);
    // Another port with a record standing moves it.
    handle.set(Some(52002));
    // The record stands once the fake has its third `Commit`;
    // `AddService` is logged before that.
    until("the moved record", || {
        script.count("Commit") == 3 && !script.live().is_empty()
    })
    .await;
    assert!(handle.published());
    // Each record is given back before the next is made.
    let l = lines(&script);
    for (k, at) in l
        .iter()
        .enumerate()
        .filter(|(_, x)| *x == "EntryGroupNew")
        .map(|(i, _)| i)
        .enumerate()
        .skip(1)
    {
        assert_eq!(l[..at].iter().filter(|x| *x == "Free").count(), k, "{l:?}");
    }
    assert_eq!(script.live().len(), 1);
    stop(service).await;
}

#[tokio::test(flavor = "current_thread")]
async fn test_a_taken_name_is_replaced_by_avahis_alternative() {
    covers!("F-SVC-04");
    // Taken at AddService.
    let script = Script::default();
    script.taken.lock().unwrap().push("podstage".to_owned());
    let (script, _peer, service, _w) = started(script).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    assert_eq!(adds(&script), ["podstage", "podstage #2"]);
    assert!(lines(&script).contains(&"Alternative podstage".to_owned()));
    stop(service).await;

    // Taken at Commit.
    let script = Script::default();
    script
        .commit_taken
        .lock()
        .unwrap()
        .push("podstage".to_owned());
    let (script, _peer, service, _w) = started(script).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    assert_eq!(adds(&script), ["podstage", "podstage #2"]);
    stop(service).await;
}

#[tokio::test(flavor = "current_thread")]
async fn test_a_name_that_is_always_taken_gives_up_after_eight_tries() {
    covers!("F-SVC-04");
    let script = Script::default();
    // Every alternative is taken too.
    let names: Vec<String> = (0..9)
        .scan("podstage".to_owned(), |n, _| {
            let cur = n.clone();
            *n = format!("{n} #2");
            Some(cur)
        })
        .collect();
    *script.taken.lock().unwrap() = names;
    let (script, _peer, service, _w) = started(script).await;
    until("the tries", || adds(&script).len() >= 8).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(adds(&script).len(), 8);
    assert!(!service.shared().discovery.published());
    assert_eq!(local(&service, &Request::get("/api/v1/hello")).status, 200);
    stop(service).await;
}

#[tokio::test(flavor = "current_thread")]
async fn test_a_collision_found_after_the_commit_renames_the_record() {
    covers!("F-SVC-04");
    let (script, peer, service, _w) = started(Script::default()).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    // Avahi probes after the commit and finds the name in use.
    let probed = group_state(PEER, "/Client1/EntryGroup1", 3);
    peer.send(&probed).await.unwrap();
    until("the second name", || adds(&script).len() == 2).await;
    assert_eq!(adds(&script), ["podstage", "podstage #2"]);
    until("the record again", || handle.published()).await;
    // The first group is given back before the second one is made.
    let l = lines(&script);
    let second = l.iter().rposition(|x| x == "EntryGroupNew").unwrap();
    assert_eq!(
        l[..second].iter().filter(|x| *x == "Free").count(),
        1,
        "the first group is freed before the second is made: {l:?}"
    );
    assert_eq!(
        script.live(),
        [("/Client1/EntryGroup2".to_owned(), "podstage #2".to_owned())]
    );
    // A failure of the group withdraws the record and is not retried.
    peer.send(&group_state(PEER, "/Client1/EntryGroup2", 4))
        .await
        .unwrap();
    until("the withdrawal", || !handle.published()).await;
    assert!(script.live().is_empty());
    stop(service).await;
}

#[tokio::test(flavor = "current_thread")]
async fn test_an_avahi_restart_publishes_the_record_again() {
    covers!("F-SVC-04");
    let (script, peer, service, _w) = started(Script::default()).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    let before = lines(&script).len();
    // The bus name of avahi gets a new owner: its groups are gone.
    peer.send(&owner_changed(DAEMON, PEER, ":1.99"))
        .await
        .unwrap();
    until("the new record", || {
        lines(&script)[before..].iter().any(|l| l == "Commit")
    })
    .await;
    assert_eq!(adds(&script).len(), 2);
    until("published", || handle.published()).await;
    // Another name that changes owner is none of its business.
    let other = signal(
        DAEMON,
        "/org/freedesktop/DBus",
        DAEMON,
        "NameOwnerChanged",
        &("org.example.Other", "", ":1.100"),
    );
    peer.send(&other).await.unwrap();
    barrier(&peer, gone(), &script, handle).await;
    assert_eq!(adds(&script).len(), 2);
    stop(service).await;
}

#[tokio::test(flavor = "current_thread")]
async fn test_an_unusable_alternative_name_ends_the_tries() {
    covers!("F-SVC-04");
    for bad in ["x".repeat(64), "bad\nname".to_owned(), String::new()] {
        let script = Script {
            alternative: Some(bad.clone()),
            ..Script::default()
        };
        script.taken.lock().unwrap().push("podstage".to_owned());
        let (script, _peer, service, _w) = started(script).await;
        until("the alternative", || {
            lines(&script).iter().any(|l| l.starts_with("Alternative"))
        })
        .await;
        // The call after it would be the next try; the barrier is the end
        // of the first one: nothing follows the alternative.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(adds(&script), ["podstage"], "{bad:?} was tried");
        assert!(!service.shared().discovery.published());
        stop(service).await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn test_the_record_is_named_after_the_machine() {
    covers!("F-SVC-04");
    for (node, name) in [
        ("podstage-box.lan", "podstage-box"),
        ("box", "box"),
        ("", "podstage"),
        (".lan", "podstage"),
    ] {
        let world = World::new();
        // The config's host name does not name the record.
        world.config(&format!("{LAN_ON}\n[host]\nname = \"configured\"\n"));
        let (script, _peer, bus) = avahi(Script::default()).await;
        let service = start_with(
            &world,
            ServeOpts {
                discovery: Some(DiscoveryOpts {
                    bus: Bus::Ready(bus),
                    node: Some(OsString::from(node)),
                }),
                ..opts()
            },
        );
        until("the record", || service.shared().discovery.published()).await;
        assert_eq!(adds(&script), [name], "node {node:?}");
        stop(service).await;
    }
    // At most 63 bytes, cut on a character boundary.
    let long = format!("{}{}", "a".repeat(62), "é");
    let world = World::new();
    world.config(LAN_ON);
    let (script, _peer, bus) = avahi(Script::default()).await;
    let service = start_with(
        &world,
        ServeOpts {
            discovery: Some(DiscoveryOpts {
                bus: Bus::Ready(bus),
                node: Some(OsString::from(long)),
            }),
            ..opts()
        },
    );
    until("the record", || service.shared().discovery.published()).await;
    assert_eq!(adds(&script), ["a".repeat(62)]);
    stop(service).await;
}

#[tokio::test(flavor = "current_thread")]
async fn test_no_avahi_is_not_an_error() {
    covers!("T-SVC-05", "F-SVC-04");
    // A peer that has no avahi at all, then an avahi that refuses.
    let world = World::new();
    world.config(LAN_ON);
    let (peer, bus) = pair(|b| b).await;
    let service = start_with(&world, with_discovery(bus));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!service.shared().discovery.published());
    assert_eq!(local(&service, &Request::get("/api/v1/hello")).status, 200);
    stop(service).await;
    drop(peer);

    let script = Script {
        refuse: true,
        ..Script::default()
    };
    let (script, _peer, service, _w) = started(script).await;
    until("the refusal", || !lines(&script).is_empty()).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(lines(&script), ["EntryGroupNew"]);
    assert!(!service.shared().discovery.published());
    assert_eq!(local(&service, &Request::get("/api/v1/hello")).status, 200);
    stop(service).await;

    // A bus address that leads nowhere: one log line, still serving.
    let world = World::new();
    world.config(LAN_ON);
    let missing = world.root().join("no-bus");
    let service = start_with(
        &world,
        ServeOpts {
            discovery: Some(DiscoveryOpts {
                bus: Bus::Address(format!("unix:path={}", missing.display())),
                node: Some(OsString::from("podstage")),
            }),
            ..opts()
        },
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!service.shared().discovery.published());
    assert_eq!(local(&service, &Request::get("/api/v1/hello")).status, 200);
    stop(service).await;
}

/// A listener on a socket path that counts the connections made to it and
/// closes each at once.
fn counting(path: &std::path::Path) -> Arc<std::sync::atomic::AtomicUsize> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = std::os::unix::net::UnixListener::bind(path).unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            seen.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });
    count
}

#[tokio::test(flavor = "current_thread")]
async fn test_no_lan_access_means_no_bus_connection() {
    covers!("F-SVC-04");
    use std::sync::atomic::Ordering;
    let world = World::new();
    world.config("schema = 1\n");
    let socket = world.root().join("bus");
    std::fs::create_dir_all(world.root()).unwrap();
    let connections = counting(&socket);
    let service = start_with(
        &world,
        ServeOpts {
            discovery: Some(DiscoveryOpts {
                bus: Bus::Address(format!("unix:path={}", socket.display())),
                node: Some(OsString::from("podstage")),
            }),
            ..opts()
        },
    );
    // The service answers, so its side tasks have had their turn.
    assert_eq!(local(&service, &Request::get("/api/v1/hello")).status, 200);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        connections.load(Ordering::SeqCst),
        0,
        "connected without LAN"
    );
    // The first port wanted makes the connection (it is refused here, one
    // line), and the next one tries again.
    let handle = &service.shared().discovery;
    handle.set(Some(52001));
    until("the first attempt", || {
        connections.load(Ordering::SeqCst) == 1
    })
    .await;
    handle.set(Some(52002));
    until("the second attempt", || {
        connections.load(Ordering::SeqCst) == 2
    })
    .await;
    stop(service).await;
}
