//! The session image and the builds an earlier rebuild left behind.

use podstage_core::run::Outcome;
use podstage_core::session::CONTRACT_LABEL;
use podstage_proto::api::CheckStatus::{Fail, Ok, Warn};
use podstage_proto::host::CONTRACT;
use podstage_testkit::covers;
use serde_json::json;

use super::world::{World, failed, ran};

const IMAGE: &str = "localhost/podstage-session:latest";
const EXISTS: &str = "podman image exists localhost/podstage-session:latest";
const INSPECT: &str = "podman image inspect --format json localhost/podstage-session:latest";
const LIST: &str = "podman images --filter label=io.podstage.image=localhost/podstage-session:latest --format json";
const PS: &str =
    "podman ps -a --filter name=^podstage-session- --filter name=^podstage-runtime$ --format json";

fn inspect_with(labels: serde_json::Value) -> Outcome {
    ran(0, &json!([{ "Config": { "Labels": labels } }]).to_string())
}

#[test]
fn test_image_missing_stale_and_current() {
    covers!("F-DOC-04");
    let w = World::new();
    // Missing: exists answers 1.
    w.sim.on(EXISTS, ran(1, ""));
    let row = w.row("image");
    assert_eq!(row.status, Fail);
    assert_eq!(row.detail, format!("{IMAGE} not built yet"));
    let fix = row.fix.unwrap();
    assert_eq!(fix.id, "image.build");
    assert!(!fix.root && !fix.all);

    // Present with a hash of other sources: stale.
    w.sim.on(EXISTS, ran(0, ""));
    let contract = CONTRACT.to_string();
    w.sim.on(
        INSPECT,
        inspect_with(json!({ "io.podstage.src-hash": "0123", CONTRACT_LABEL: contract })),
    );
    let row = w.row("image");
    assert_eq!(row.status, Warn);
    assert!(row.detail.contains("stale"), "{}", row.detail);
    assert_eq!(row.fix.unwrap().id, "image.build");

    // Without a hash label (a plain `podman build`) it is stale too.
    w.sim
        .on(INSPECT, inspect_with(json!({ CONTRACT_LABEL: contract })));
    assert_eq!(w.row("image").status, Warn);

    // The image of 0.11, or one that names no contract: every start is
    // refused on it, as without an image.
    for (labels, theirs) in [
        (
            json!({ "io.podstage.src-hash": "0123", CONTRACT_LABEL: "2" }),
            "host contract 2",
        ),
        (json!({ "io.podstage.src-hash": "0123" }), "no streamer"),
    ] {
        w.sim.on(INSPECT, inspect_with(labels));
        let row = w.row("image");
        assert_eq!(row.status, Fail, "{}", row.detail);
        assert!(row.detail.contains(theirs), "{}", row.detail);
        assert_eq!(row.fix.unwrap().id, "image.build");
    }

    // Built from the sources of this binary: current, no fix.
    let hash = podstage_core::podman::image::source_hash();
    w.sim.on(
        INSPECT,
        inspect_with(json!({ "io.podstage.src-hash": hash })),
    );
    let row = w.row("image");
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Ok, format!("{IMAGE} is current").as_str())
    );
    assert!(row.fix.is_none());

    // Its label says how the stream host got there.
    for (how, said) in [
        ("prebuilt", "stream host prebuilt"),
        ("source", "stream host compiled here"),
    ] {
        w.sim.on(
            INSPECT,
            inspect_with(json!({ "io.podstage.src-hash": hash, "io.podstage.host-build": how })),
        );
        let row = w.row("image");
        assert_eq!(
            (row.status, row.detail),
            (Ok, format!("{IMAGE} is current, {said}"))
        );
    }

    // The last build of this version failed: why, until an image is there.
    let note = |hash: &str| format!("{hash}\nthe packages did not arrive.\n");
    w.data_file("setup/image.failed", &note(&hash));
    assert_eq!(w.row("image").status, Ok);
    for (labels, status) in [
        (
            json!({ "io.podstage.src-hash": "0123", CONTRACT_LABEL: contract }),
            Warn,
        ),
        (
            json!({ "io.podstage.src-hash": "0123", CONTRACT_LABEL: "2" }),
            Fail,
        ),
    ] {
        w.sim.on(INSPECT, inspect_with(labels));
        let row = w.row("image");
        assert_eq!(row.status, status);
        assert!(
            row.detail
                .ends_with("; its last build failed: the packages did not arrive."),
            "{}",
            row.detail
        );
        assert_eq!(row.fix.unwrap().id, "image.build");
    }
    // That of another version says nothing about this one.
    w.data_file("setup/image.failed", &note("0123"));
    assert!(!w.row("image").detail.contains("failed"));

    // A development variant is never current.
    w.sim.on(
        INSPECT,
        inspect_with(json!({
            "io.podstage.src-hash": hash,
            "io.podstage.dev-variant": "fake",
            CONTRACT_LABEL: contract,
        })),
    );
    assert_eq!(w.row("image").status, Warn);
}

#[test]
fn test_image_podman_failing_or_silent_is_not_missing() {
    covers!("F-DOC-04", "F-DOC-02");
    let w = World::new();
    // exit 125 is podman failing, not "no such image".
    w.sim.on(EXISTS, failed(125, "Error: boom"));
    let row = w.row("image");
    assert_eq!(row.status, Warn);
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
    assert!(
        row.fix.is_none(),
        "a build is no cure for a podman that does not answer"
    );
    w.sim.on(EXISTS, Outcome::NoAnswer);
    let row = w.row("image");
    assert_eq!(row.status, Warn);
    assert!(row.detail.contains("no answer"), "{}", row.detail);
}

fn build(id: &str, bytes: u64, tag: Option<&str>) -> serde_json::Value {
    json!({
        "Id": id,
        "Names": tag.map(|t| vec![t]),
        "Labels": { "io.podstage.image": IMAGE },
        "VirtualSize": bytes,
    })
}

#[test]
fn test_stale_images_count_and_size_of_superseded_builds() {
    covers!("F-DOC-04");
    let w = World::new();
    w.sim.on(LIST, ran(0, "[]"));
    let row = w.row("stale-images");
    assert_eq!((row.status, row.detail.as_str()), (Ok, "none"));

    // The previous image is one line, and nothing to clean up. On the
    // session image's own build the tag is no second image.
    let previous = "localhost/podstage-session:previous";
    let before = build("dddddddddddd4444", 2_000_000_000, Some(previous));
    w.sim.on(LIST, ran(0, &json!([before]).to_string()));
    let row = w.row("stale-images");
    let kept = format!("; {previous} stays as the way back, up to 2.0 GB");
    assert_eq!((row.status, row.detail), (Ok, format!("none{kept}")));
    let mut both = before.clone();
    both["Names"] = json!([IMAGE, previous]);
    w.sim.on(LIST, ran(0, &json!([both]).to_string()));
    assert_eq!(w.row("stale-images").detail, "none");

    // The build that was broken off counts as superseded.
    let next = build(
        "eeeeeeeeeeee5555",
        1_000_000_000,
        Some("localhost/podstage-session:next"),
    );
    w.sim.on(LIST, ran(0, &json!([before, next]).to_string()));
    w.sim.on(PS, ran(0, "[]"));
    let row = w.row("stale-images");
    assert_eq!(row.status, Warn);
    assert!(row.detail.starts_with("1 superseded"), "{}", row.detail);
    assert!(row.detail.ends_with(&kept), "{}", row.detail);

    let rows = json!([
        build("aaaaaaaaaaaa1111", 1_500_000_000, None),
        build("bbbbbbbbbbbb2222", 1_000_000_000, Some("<none>:<none>")),
        // A tagged image is the current one, whatever the filter listed.
        build(
            "cccccccccccc3333",
            9_000_000_000,
            Some("localhost/podstage-session:latest")
        ),
    ]);
    w.sim.on(LIST, ran(0, &rows.to_string()));
    w.sim.on(PS, ran(0, "[]"));
    let row = w.row("stale-images");
    assert_eq!(row.status, Warn);
    assert_eq!(
        row.detail,
        "2 superseded podstage build(s) from earlier rebuilds, up to 2.5 GB reclaimable"
    );
    let fix = row.fix.unwrap();
    assert_eq!(fix.id, "image.prune");
    assert!(!fix.root && !fix.all);

    // A running session holds the removal back; the check says so.
    let session = json!([{
        "Id": "d".repeat(64), "Names": ["podstage-session-stream-a"], "State": "running",
        "Labels": { "io.podstage.session": "stream-a", "io.podstage.instance": "" },
        "ImageID": "aaaaaaaaaaaa1111",
    }]);
    w.sim.on(PS, ran(0, &session.to_string()));
    let row = w.row("stale-images");
    assert_eq!(row.status, Warn);
    assert!(
        row.detail
            .ends_with("a session runs, removal waits for it)"),
        "{}",
        row.detail
    );

    // A listing that does not decode, and a silent podman: unknown.
    w.sim.on(LIST, ran(0, "not json"));
    let row = w.row("stale-images");
    assert_eq!(row.status, Warn);
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
    w.sim.on(LIST, Outcome::NoAnswer);
    assert!(w.row("stale-images").detail.starts_with("could not look"));
}

#[test]
fn test_encoder_row_from_healthcheck_output() {
    covers!("F-DOC-13");
    use podstage_proto::api::CheckStatus::Info;
    let w = World::new();
    // No image: nothing encodes yet.
    w.sim.on(EXISTS, ran(1, ""));
    let row = w.row("stream-encoder");
    assert_eq!(row.status, Info);
    assert_eq!(row.detail, format!("not checked, {IMAGE} not built yet"));

    // An image no probe has looked at yet, or a probe of another build:
    // nothing is said of this build's encoder.
    w.sim.on(EXISTS, ran(0, ""));
    w.sim.on(
        INSPECT,
        ran(
            0,
            &json!([{ "Id": "sha256:ABC123", "Config": { "Labels": {} } }]).to_string(),
        ),
    );
    let row = w.row("stream-encoder");
    assert_eq!(row.status, Info);
    assert!(row.detail.starts_with("not probed yet"), "{}", row.detail);
    let caps = r#"{"codecs":257,"hdr":true,"pyrowave":false}"#;
    w.data_file("host/caps.json", caps);
    w.data_file("host/caps.image", "def456\n");
    assert!(w.row("stream-encoder").detail.starts_with("not probed yet"));

    // This build's probe: the row the image's healthcheck prints for the
    // same encoder line, word for word.
    w.data_file("host/caps.image", "abc123\n");
    let row = w.row("stream-encoder");
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Ok, "Vulkan Video: H.264, HEVC; HDR")
    );
    let (status, detail) = podstage_core::runner::encoder_row(caps);
    assert_eq!(status, podstage_core::runner::Status::Ok);
    assert_eq!(detail, row.detail);
    // No codec: Moonlight would get no stream.
    w.data_file(
        "host/caps.json",
        r#"{"codecs":0,"hdr":false,"pyrowave":false}"#,
    );
    let row = w.row("stream-encoder");
    assert_eq!(row.status, Fail);
    assert_eq!(
        row.detail,
        "Vulkan Video: the stream host encodes no codec on this GPU"
    );
    assert!(row.fix.is_none());
    // An unreadable probe fails as the image's row does.
    w.data_file("host/caps.json", "{");
    assert_eq!(w.row("stream-encoder").status, Fail);
    // The doctor probes nothing itself: two podman questions, no container.
    w.sim.clear();
    w.row("stream-encoder");
    let calls: Vec<String> = w.sim.calls().iter().map(|c| c.display()).collect();
    assert_eq!(calls, [EXISTS, INSPECT]);
    // Silent podman: could not look.
    w.sim.on(EXISTS, Outcome::NoAnswer);
    let row = w.row("stream-encoder");
    assert_eq!(row.status, Warn);
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
}
