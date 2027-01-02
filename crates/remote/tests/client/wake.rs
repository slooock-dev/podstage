//! The address that wakes a host, in `client.json`.

use podstage_client::Fingerprint;
use podstage_remote::state::ClientState;
use podstage_testkit::covers;
use serde_json::json;

use super::known;

/// The address that wakes a host goes along as its certificate does. A file
/// of 0.13 has none, and 0.13 passes over the key it does not know.
#[test]
fn test_the_address_that_wakes_a_host_is_saved() {
    covers!("R-CLT-02", "F-CLT-14");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("client.json");
    let (one, two) = ("02:00:5e:10:00:01", "02:00:5e:10:00:02");
    let of = |text: &str| text.parse().ok();
    let of_0_13 = json!({
        "host": known(50).host, "token": "last", "device": "tablet", "name": "pc-50",
        "cert": Fingerprint::of(b"one").to_string(),
        "declined_versions": [], "pending_version": "", "stream": {}, "hosts": [known(51)],
    });
    std::fs::write(&path, of_0_13.to_string()).expect("write");
    let mut state = ClientState::load(&path);
    assert_eq!((&*state.token, state.wake), ("last", None));
    let written = |state: &ClientState| -> serde_json::Value {
        state.save(&path).expect("save");
        assert_eq!(&ClientState::load(&path), state);
        serde_json::from_slice(&std::fs::read(&path).expect("read")).expect("json")
    };
    assert_eq!(written(&state), of_0_13, "nothing known: the file of 0.13");
    assert!(state.set_wake(&known(50).host, of(one)));
    assert!(!state.set_wake(&known(50).host, of(one)), "no news");
    assert!(state.set_wake(&known(51).host, of(two)));
    assert!(!state.set_wake(&known(52).host, of(two)), "not known");
    let mut file = written(&state);
    assert_eq!(
        (&file["wake"], &file["hosts"][0]["wake"]),
        (&json!(one), &json!(two))
    );
    // Without the two keys it is the file of 0.13, which reads the rest.
    file.as_object_mut().expect("object").remove("wake");
    file["hosts"][0]
        .as_object_mut()
        .expect("object")
        .remove("wake");
    assert_eq!(file, of_0_13);
    // Another host becomes the one used last; a sign-in takes its own along.
    let last = state.known(&known(51).host).expect("known");
    state.use_first(last, Some("pc-50"));
    assert_eq!(
        (state.wake, state.wake_of(&known(50).host)),
        (of(two), of(one))
    );
    state.remove(&known(51).host);
    assert_eq!(state.wake, of(one));
    state.remove(&known(50).host);
    assert_eq!(state.wake, None);
    // A damaged one costs itself only.
    for bad in [json!(5), json!("ff:ff:ff:ff:ff:ff"), json!(null)] {
        let mut file = of_0_13.clone();
        (file["wake"], file["hosts"][0]["wake"]) = (bad.clone(), bad);
        std::fs::write(&path, file.to_string()).expect("write");
        let state = ClientState::load(&path);
        assert_eq!((&*state.token, state.wake), ("last", None));
        assert_eq!(state.hosts, [known(51)]);
    }
}
