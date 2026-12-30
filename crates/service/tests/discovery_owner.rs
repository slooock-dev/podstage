//! The record against avahi's owner and state signals: who may say them,
//! and what a stale one does. The fake avahi (`common/avahi.rs`) queues
//! signals behind a publish with `Script::inject`, as a bus delivers them.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use podstage_service::ServeOpts;
use podstage_service::discovery::short_name;
use podstage_service::server::{Bus, DiscoveryOpts};
use podstage_testkit::{World, covers};

use crate::common;
use crate::common::avahi::{
    DAEMON, STRANGER, Script, adds, avahi, barrier, gone, group_state, lines, owner_changed,
    server_state, started, stop, until,
};
use crate::common::bus::PEER;
use crate::common::{LAN_ON, opts, start_with};

const GROUP1: &str = "/Client1/EntryGroup1";

#[tokio::test(flavor = "current_thread")]
async fn test_an_owner_signal_for_the_peer_that_made_the_group_changes_nothing() {
    covers!("F-SVC-04");
    // The daemon announces avahi's owner while the first group is made:
    // the announcement is queued behind the publish.
    let script = Script::default();
    script
        .inject
        .lock()
        .unwrap()
        .push(owner_changed(DAEMON, "", PEER));
    let (script, peer, service, _w) = started(script).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    // The same owner again, once the record stands.
    peer.send(&owner_changed(DAEMON, "", PEER)).await.unwrap();
    barrier(&peer, gone(), &script, handle).await;
    assert_eq!(adds(&script), ["podstage"], "no second record, no #2");
    assert_eq!(script.count("EntryGroupNew"), 1);
    assert_eq!(script.count("Free"), 0);
    assert_eq!(script.live().len(), 1, "the one group stands");
    stop(service).await;
}

#[tokio::test(flavor = "current_thread")]
async fn test_a_new_owner_frees_the_old_group_first() {
    covers!("F-SVC-04");
    let (script, peer, service, _w) = started(Script::default()).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    peer.send(&owner_changed(DAEMON, PEER, ":1.99"))
        .await
        .unwrap();
    until("the second record", || {
        script.live().len() == 1 && script.count("Commit") == 2
    })
    .await;
    let l = lines(&script);
    let second = l.iter().rposition(|x| x == "EntryGroupNew").unwrap();
    assert_eq!(
        l[..second].iter().filter(|x| *x == "Free").count(),
        1,
        "the first group is freed before the second is made: {l:?}"
    );
    assert_eq!(adds(&script), ["podstage", "podstage"], "{l:?}");
    assert_eq!(
        script.live(),
        [("/Client1/EntryGroup2".to_owned(), "podstage".to_owned())],
        "one group stands, none leaks"
    );
    stop(service).await;
}

#[tokio::test(flavor = "current_thread")]
async fn test_a_signal_from_another_sender_is_ignored() {
    covers!("F-SVC-04");
    // Owner change from a process that is not the daemon: believed, the
    // record is made twice.
    let (script, peer, service, _w) = started(Script::default()).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    peer.send(&owner_changed(STRANGER, PEER, ":1.99"))
        .await
        .unwrap();
    barrier(&peer, gone(), &script, handle).await;
    assert_eq!(adds(&script), ["podstage"], "{:?}", lines(&script));
    assert_eq!(script.count("EntryGroupNew"), 1);
    assert_eq!(script.count("Free"), 0);
    stop(service).await;

    // A collision of a process that is not avahi: believed, the record is
    // renamed.
    let (script, peer, service, _w) = started(Script::default()).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    peer.send(&group_state(STRANGER, GROUP1, 3)).await.unwrap();
    barrier(&peer, group_state(PEER, GROUP1, 4), &script, handle).await;
    assert_eq!(adds(&script), ["podstage"], "{:?}", lines(&script));
    assert_eq!(script.count("EntryGroupNew"), 1);
    assert_eq!(script.count("Free"), 1, "only the barrier's");
    stop(service).await;

    // A failure of a process that is not avahi, then a real collision:
    // believed, the failure withdraws the record and the collision finds
    // none to rename.
    let (script, peer, service, _w) = started(Script::default()).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    peer.send(&group_state(STRANGER, GROUP1, 4)).await.unwrap();
    peer.send(&group_state(PEER, GROUP1, 3)).await.unwrap();
    until("the rename", || {
        adds(&script).len() == 2 && handle.published()
    })
    .await;
    assert_eq!(adds(&script), ["podstage", "podstage #2"]);
    stop(service).await;

    // A host name change of a process that is not avahi, then avahi's:
    // RUNNING, then not RUNNING. Believed, the first withdraws the record,
    // RUNNING makes it again, and the last frees a second group.
    // `published` alone can be read between a believed withdrawal and the
    // record made again, so the test waits until all three are handled.
    let (script, peer, service, _w) = started(Script::default()).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    let seen = handle.handled();
    peer.send(&server_state(STRANGER, 1)).await.unwrap();
    peer.send(&server_state(PEER, 2)).await.unwrap();
    peer.send(&server_state(PEER, 1)).await.unwrap();
    until("three signals handled", || handle.handled() >= seen + 3).await;
    assert!(!handle.published());
    assert_eq!(adds(&script), ["podstage"], "{:?}", lines(&script));
    assert_eq!(script.count("EntryGroupNew"), 1);
    assert_eq!(script.count("Free"), 1, "only the barrier's");
    stop(service).await;
}

#[tokio::test(flavor = "current_thread")]
async fn test_owner_loss_reads_as_not_published() {
    covers!("F-SVC-04");
    let (script, peer, service, _w) = started(Script::default()).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    // Avahi leaves the bus: its groups are gone with it, nothing to free.
    script.forget();
    peer.send(&gone()).await.unwrap();
    until("not published", || !handle.published()).await;
    assert_eq!(script.count("Free"), 0);
    // Another peer takes the name: the record is made once.
    peer.send(&owner_changed(DAEMON, "", ":1.99"))
        .await
        .unwrap();
    until("published again", || handle.published()).await;
    assert_eq!(adds(&script), ["podstage", "podstage"]);
    assert_eq!(script.count("EntryGroupNew"), 2);
    assert_eq!(script.live().len(), 1);
    stop(service).await;
}

/// The owner signals of an earlier avahi peer queue behind a publish; the
/// last of them is the barrier: a new peer, which frees and publishes.
/// Returns once that publish ended.
async fn behind_a_publish(script: &Script, peer: &zbus::Connection, commits: usize) {
    peer.send(&owner_changed(DAEMON, "", ":1.9")).await.unwrap();
    until("the barrier's record", || script.count("Commit") >= commits).await;
}

#[tokio::test(flavor = "current_thread")]
async fn test_a_stale_owner_loss_behind_a_port_move_changes_nothing() {
    covers!("F-SVC-04");
    let (script, peer, service, _w) = started(Script::default()).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    // Avahi restarted while the port moves: the loss of an earlier peer
    // and the arrival of the peer that serves the publish queue up.
    script.inject.lock().unwrap().extend([
        owner_changed(DAEMON, ":1.5", ""),
        owner_changed(DAEMON, "", PEER),
    ]);
    handle.set(Some(52001));
    // The stale signals go out while the move's group is made; the barrier
    // must follow them, so it waits for that publish to end.
    until("the move's record", || script.count("Commit") >= 2).await;
    behind_a_publish(&script, &peer, 3).await;
    assert_eq!(adds(&script), ["podstage", "podstage", "podstage"]);
    assert_eq!(script.count("Free"), 2);
    assert_eq!(
        script.live(),
        [("/Client1/EntryGroup3".to_owned(), "podstage".to_owned())]
    );
    handle.set(None);
    until("the withdrawal", || !handle.published()).await;
    assert!(script.live().is_empty(), "{:?}", script.live());
    stop(service).await;
}

#[tokio::test(flavor = "current_thread")]
async fn test_two_restarts_queued_behind_a_publish_leave_one_record() {
    covers!("F-SVC-04");
    // [A -> none, none -> B, B -> none, none -> C] behind the publish on C.
    let script = Script::default();
    script.inject.lock().unwrap().extend([
        owner_changed(DAEMON, ":1.3", ""),
        owner_changed(DAEMON, "", ":1.4"),
        owner_changed(DAEMON, ":1.4", ""),
        owner_changed(DAEMON, "", PEER),
    ]);
    let (script, peer, service, _w) = started(script).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    behind_a_publish(&script, &peer, 3).await;
    assert!(
        adds(&script).iter().all(|n| n == "podstage"),
        "{:?}",
        adds(&script)
    );
    assert_eq!(script.live().len(), 1, "{:?}", script.live());
    handle.set(None);
    until("the withdrawal", || !handle.published()).await;
    assert!(script.live().is_empty(), "{:?}", script.live());
    stop(service).await;
}

#[tokio::test(flavor = "current_thread")]
async fn test_a_withdrawal_between_stale_signals_leaves_no_group() {
    covers!("F-SVC-04");
    let (script, peer, service, _w) = started(Script::default()).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    // The loss of an earlier peer, handled (nothing on the wire follows,
    // so the test waits for the count), then the listener closes, then
    // the arrival.
    let seen = handle.handled();
    peer.send(&owner_changed(DAEMON, ":1.5", "")).await.unwrap();
    until("the loss handled", || handle.handled() > seen).await;
    handle.set(None);
    until("the withdrawal", || !handle.published()).await;
    peer.send(&owner_changed(DAEMON, "", PEER)).await.unwrap();
    until("the arrival handled", || handle.handled() > seen + 1).await;
    assert!(script.live().is_empty(), "{:?}", script.live());
    assert!(!handle.published());
    assert_eq!(adds(&script), ["podstage"]);
    stop(service).await;
}

#[tokio::test(flavor = "current_thread")]
async fn test_a_host_name_change_publishes_again() {
    covers!("F-SVC-04");
    let (script, peer, service, _w) = started(Script::default()).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    // Avahi registers its host name anew: REGISTERING, then RUNNING.
    peer.send(&server_state(PEER, 1)).await.unwrap();
    until("withdrawn", || !handle.published()).await;
    assert!(script.live().is_empty());
    peer.send(&server_state(PEER, 2)).await.unwrap();
    until("published again", || handle.published()).await;
    assert_eq!(adds(&script), ["podstage", "podstage"]);
    assert_eq!(
        script.live(),
        [("/Client1/EntryGroup2".to_owned(), "podstage".to_owned())]
    );
    stop(service).await;
}

#[test]
fn test_a_node_name_that_is_not_utf8_falls_back() {
    covers!("F-SVC-04");
    assert_eq!(short_name(OsStr::from_bytes(b"\xff\xfe.lan")), "podstage");
    assert_eq!(short_name(OsStr::from_bytes(b"box\xff.lan")), "podstage");
    assert_eq!(short_name(OsStr::new("box.lan")), "box");
}

#[tokio::test(flavor = "current_thread")]
async fn test_the_system_node_name_names_the_record() {
    covers!("F-SVC-04");
    let world = World::new();
    world.config(LAN_ON);
    let (script, _peer, bus) = avahi(Script::default()).await;
    let service = start_with(
        &world,
        ServeOpts {
            discovery: Some(DiscoveryOpts {
                bus: Bus::Ready(bus),
                node: None,
            }),
            ..common::opts()
        },
    );
    until("the record", || service.shared().discovery.published()).await;
    let names = adds(&script);
    assert_eq!(names.len(), 1);
    assert!(!names[0].is_empty() && names[0].len() <= 63);
    assert!(!names[0].contains('.'), "{names:?}");
    stop(service).await;
}

/// A bus connection that ends (the bus daemon restarted) takes the record;
/// the service connects again by itself and publishes on the new one.
#[tokio::test(flavor = "current_thread")]
async fn test_the_record_returns_after_the_bus_connection_ended() {
    covers!("F-SVC-04");
    let world = World::new();
    world.config(LAN_ON);
    let (first, peer, bus) = avahi(Script::default()).await;
    let (second, _second_peer, next) = avahi(Script::default()).await;
    let queue = std::sync::Mutex::new(std::collections::VecDeque::from([bus, next]));
    let service = start_with(
        &world,
        ServeOpts {
            discovery: Some(DiscoveryOpts {
                bus: Bus::Queue(queue),
                node: Some("podstage".into()),
            }),
            ..opts()
        },
    );
    let handle = &service.shared().discovery;
    until("the first record", || {
        handle.published() && first.live().len() == 1
    })
    .await;
    peer.close().await.unwrap();
    until("the record on the next connection", || {
        handle.published() && second.live().len() == 1
    })
    .await;
    assert_eq!(adds(&second), ["podstage"]);
    stop(service).await;
}
