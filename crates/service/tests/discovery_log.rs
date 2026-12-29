//! What the record's task says in the log. This binary installs its own
//! logger to count the lines; its one test runs the cases in turn.

mod common;

use std::ffi::OsString;
use std::time::{Duration, Instant};

use common::bus::{WAIT, pair};
use common::{LAN_ON, Request, local, opts, start_with};
use podstage_service::ServeOpts;
use podstage_service::server::{Bus, DiscoveryOpts};
use podstage_testkit::{World, covers, logs};

/// The lines about the record, at the level the logger of the product
/// shows (Info and up).
fn mdns() -> Vec<String> {
    logs::lines()
        .iter()
        .filter(|l| l.contains("mDNS") && !l.starts_with("DEBUG") && !l.starts_with("TRACE"))
        .cloned()
        .collect()
}

fn discovery(bus: Bus) -> ServeOpts {
    ServeOpts {
        discovery: Some(DiscoveryOpts {
            bus,
            node: Some(OsString::from("podstage")),
        }),
        ..opts()
    }
}

async fn stop(service: podstage_service::Running) {
    tokio::task::spawn_blocking(move || drop(service))
        .await
        .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn test_the_record_logs_one_line_per_failure() {
    covers!("T-SVC-05", "F-SVC-04");
    logs::capture();

    // No LAN access: the bus is never touched, nothing is said.
    let world = World::new();
    world.config("schema = 1\n");
    let missing = world.root().join("no-bus");
    let off = start_with(
        &world,
        discovery(Bus::Address(format!("unix:path={}", missing.display()))),
    );
    assert_eq!(local(&off, &Request::get("/api/v1/hello")).status, 200);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(mdns(), Vec::<String>::new());
    stop(off).await;

    // No avahi on a bus that answers nothing: one line.
    let world = World::new();
    world.config(LAN_ON);
    let (peer, bus) = pair(|b| b).await;
    let on = start_with(&world, discovery(Bus::Ready(bus)));
    let end = Instant::now() + WAIT;
    while mdns().is_empty() {
        assert!(Instant::now() < end, "no line about the missing avahi");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(mdns().len(), 1, "{:?}", mdns());
    // The peer leaving ends the signal stream: one more line.
    drop(peer);
    let end = Instant::now() + WAIT;
    while mdns().len() < 2 {
        assert!(Instant::now() < end, "no line about the lost bus");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(mdns().len(), 2, "{:?}", mdns());
    assert!(mdns()[1].starts_with("WARN"), "{:?}", mdns());
    stop(on).await;
}
