//! The Moonlight record: `_nvstream._tcp` on the head's port under the
//! host name, IPv4 only, beside the podstage record and independent of
//! LAN access, withdrawn when the head is down. A fake avahi answers on
//! one end of a peer-to-peer pair.

use std::ffi::OsString;
use std::net::Ipv4Addr;

use podstage_service::ServeOpts;
use podstage_service::server::{Bus, DiscoveryOpts};
use podstage_testkit::{World, covers};

use crate::common::avahi::{Script, avahi, lines, started, stop, until};
use crate::common::{opts, start_with};

const HEAD_RECORD: &str = "AddService -1 0 0 podstage _nvstream._tcp [] [] 47989 []";

#[tokio::test(flavor = "current_thread")]
async fn test_publisher_announces_the_head_under_host_name() {
    covers!("F-HST-29", "F-BKD-02");
    let (script, _peer, service, _w) = started(Script::default()).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    assert!(!handle.head_published());
    // The head serves: its record joins under the same name, another type.
    handle.set_head(Some(("podstage".to_owned(), 47989)));
    until("the head's record", || handle.head_published()).await;
    let all = lines(&script);
    assert!(all.iter().any(|l| l == HEAD_RECORD), "{all:?}");
    assert_eq!(script.live().len(), 2);
    // The head is down: its record goes, the podstage record stays.
    handle.set_head(None);
    until("the head's record withdrawn", || !handle.head_published()).await;
    assert!(handle.published());
    assert_eq!(script.live().len(), 1);
    stop(service).await;
}

/// The Moonlight record names a host of its own with the IPv4 address of
/// each interface on that interface, never avahi's host name: that one
/// carries IPv6 addresses too (AAAA, also over IPv4 mDNS), and Moonlight
/// tries one first and is refused, since the head listens on IPv4 only.
/// No reverse record: avahi's own for the same address would collide.
#[tokio::test(flavor = "current_thread")]
async fn test_the_head_record_resolves_to_ipv4_only() {
    covers!("F-HST-29");
    let (script, _peer, service, _w) = started(Script::default()).await;
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    let lan: Ipv4Addr = "192.168.1.50".parse().unwrap();
    let bridge: Ipv4Addr = "10.88.0.1".parse().unwrap();
    handle.set_head_addresses(vec![(2, lan), (5, bridge)]);
    handle.set_head(Some(("podstage".to_owned(), 47989)));
    until("the head's record", || handle.head_published()).await;
    let head: Vec<String> = lines(&script)
        .into_iter()
        .filter(|l| l.starts_with("AddAddress") || l.contains("_nvstream"))
        .collect();
    assert_eq!(
        head,
        [
            "AddAddress 2 0 16 podstage-ipv4.local 192.168.1.50",
            "AddAddress 5 0 16 podstage-ipv4.local 10.88.0.1",
            "AddService -1 0 0 podstage _nvstream._tcp [] [podstage-ipv4.local] 47989 []",
        ]
    );
    // DHCP moves the LAN address: the record follows.
    let moved: Ipv4Addr = "192.0.2.51".parse().unwrap();
    handle.set_head_addresses(vec![(2, moved), (5, bridge)]);
    until("the moved record", || {
        lines(&script)
            .iter()
            .any(|l| l == "AddAddress 2 0 16 podstage-ipv4.local 192.0.2.51")
    })
    .await;
    // `head_published` holds through the exchange, so it proves nothing here.
    until("both records again", || script.live().len() == 2).await;
    stop(service).await;
}

#[tokio::test(flavor = "current_thread")]
async fn test_the_head_record_stands_without_lan_access() {
    covers!("F-HST-29");
    let world = World::new();
    world.config("schema = 1\n");
    let (script, _peer, bus) = avahi(Script::default()).await;
    let service = start_with(
        &world,
        ServeOpts {
            discovery: Some(DiscoveryOpts {
                bus: Bus::Ready(bus),
                node: Some(OsString::from("podstage")),
            }),
            ..opts()
        },
    );
    let handle = &service.shared().discovery;
    handle.set_head(Some(("podstage".to_owned(), 47989)));
    until("the head's record", || handle.head_published()).await;
    assert!(!handle.published(), "no LAN access, no podstage record");
    let adds: Vec<String> = lines(&script)
        .into_iter()
        .filter(|l| l.starts_with("AddService"))
        .collect();
    assert_eq!(adds, [HEAD_RECORD]);
    stop(service).await;
}
