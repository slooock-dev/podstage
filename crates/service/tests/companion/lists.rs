//! The lists the head is told, and when.

use super::*;

#[test]
fn test_push_after_register_and_sandbox_changes() {
    covers!("F-HST-22");
    // Access from the network is on: a first pairing would else start the
    // head again, which gets both lists anew.
    let config = lan_on();
    let rig = Rig::new(&config);
    let svc = rig.serve();
    rig.serving(&svc);
    let first = rig.head(FakeHead::apps_sets);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0][0].title, "stream-a");
    assert_eq!(rig.head(FakeHead::devices_sets), [Vec::new()]);
    // A device paired, then limited to no sandbox: only the device list
    // goes out.
    let deck = devices::add_moonlight(&rig.world.ctx(), "steamdeck", CERT_A).unwrap();
    until("the device", || rig.head(FakeHead::devices_sets).len() == 2);
    assert_eq!(rig.head(FakeHead::apps_sets).len(), 1);
    devices::set_sandboxes(
        &rig.world.ctx(),
        deck.id.as_str(),
        Sandboxes::Only(Vec::new()),
    )
    .unwrap();
    until("the rights", || rig.head(FakeHead::devices_sets).len() == 3);
    let last = rig.head(FakeHead::devices_sets).pop().unwrap();
    assert_eq!(
        last[0].apps,
        podstage_proto::host::PermittedApps::Only(Vec::new())
    );
    // A sandbox added to the config: only the app list goes out.
    rig.world.config(&format!(
        "{config}\n[[sandbox]]\nname = \"stream-b\"\nsteam = false\nport_base = 52300\n"
    ));
    until("the apps", || rig.head(FakeHead::apps_sets).len() == 2);
    let apps = rig.head(FakeHead::apps_sets).pop().unwrap();
    let titles: Vec<&str> = apps.iter().map(|a| a.title.as_str()).collect();
    assert_eq!(titles, ["stream-a", "stream-b"]);
    // Nothing changed: nothing more is sent.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(rig.head(FakeHead::apps_sets).len(), 2);
    assert_eq!(rig.head(FakeHead::devices_sets).len(), 3);
    svc.stop().unwrap();
}

#[test]
fn test_a_revoke_during_a_pairing_leaves_the_head_without_the_device() {
    covers!("F-HST-22", "F-DEV-09");
    let rig = Rig::new(CONFIG);
    let svc = rig.serve();
    rig.serving(&svc);
    rig.head(|h| {
        h.pair_with(Pair::Done {
            cert: CERT_A.to_owned(),
            sha: SHA_A.to_owned(),
            name: "steamdeck".to_owned(),
        });
        h.pending_with(vec![waiting("r1", "steamdeck", "192.168.1.50")]);
        h.hold_pairing_list();
    });
    let ctx = rig.world.ctx();
    std::thread::scope(|scope| {
        let pairing = scope.spawn(|| {
            let req = Request::new("POST", "/api/v1/auth/devices/pair")
                .header("Content-Type", "application/json")
                .body(br#"{"request":"r1","pin":"0042"}"#);
            local(&svc, &req)
        });
        assert!(rig.head(|h| h.wait_list_held(WAIT)));
        // The pairing has read the register; its list is not sent yet.
        let deck = devices::list(&ctx).unwrap().pop().unwrap();
        devices::revoke(&ctx, &deck.id).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        rig.head(FakeHead::release_pairing_list);
        assert_eq!(pairing.join().unwrap().status, 200);
    });
    let sets = rig.head(FakeHead::devices_sets);
    assert!(sets.iter().any(|s| !s.is_empty()), "no older list was sent");
    until("the list without the device", || {
        rig.head(FakeHead::devices_sets)
            .last()
            .is_some_and(Vec::is_empty)
    });
    svc.stop().unwrap();
}

#[test]
fn test_cli_register_write_is_pushed() {
    covers!("F-HST-22");
    // Access from the network is on: a first pairing would else start the
    // head again, which gets both lists anew.
    let config = lan_on();
    let rig = Rig::new(&config);
    let svc = rig.serve();
    rig.serving(&svc);
    // The CLI writes the register in its own process: no request reaches
    // the service, the tick reads the change.
    let ctx = rig.world.ctx();
    let deck = devices::add_moonlight(&ctx, "steamdeck", CERT_A).unwrap();
    until("the pairing", || {
        rig.head(FakeHead::devices_sets).len() == 2
    });
    assert_eq!(rig.head(FakeHead::devices_sets)[1][0].cert_sha256, SHA_A);
    devices::revoke(&ctx, &deck.id).unwrap();
    until("the revocation", || {
        rig.head(FakeHead::devices_sets).len() == 3
    });
    assert!(rig.head(FakeHead::devices_sets)[2].is_empty());
    svc.stop().unwrap();
}
