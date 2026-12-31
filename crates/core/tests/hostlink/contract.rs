//! An image or a streamer of another version: the label gate refuses before
//! any run, a `hello` of another contract ends the start, and a session of
//! the version before is still stopped.

use std::fs;

use podstage_core::session::{CONTRACT_LABEL, LAUNCHER_LABEL, lifecycle};
use podstage_proto::Code;
use podstage_proto::host::CONTRACT;
use podstage_testkit::covers;
use podstage_testkit::fake_streamer::{Options, Streamer};
use serde_json::{Value, json};

use super::scene::*;
use super::start::{blocker_codes, calls_of, proven};

/// The image without the contract label, or with `contract`.
pub fn image_with(s: &Scene, contract: Option<&str>) {
    s.pod.remove_image(IMAGE);
    let mut image = s
        .pod
        .image(IMAGE)
        .name(&s.ctx.paths.session_image())
        .label(LAUNCHER_LABEL, "1");
    if let Some(c) = contract {
        image = image.label(CONTRACT_LABEL, c);
    }
    image.add();
}

#[test]
fn test_image_without_the_label_is_image_missing_before_any_run() {
    covers!("F-SES-06", "R-RUN-01");
    // "2": the image of 0.11, whose streamer runs an app without its
    // compositor's Steam integration, silently.
    for label in [None, Some("2"), Some("")] {
        let s = scene(41100);
        image_with(&s, label);
        s.runs();
        let e = s.start("stream-a").unwrap_err();
        assert_eq!(blocker_codes(&e), [Code::ImageMissing], "{label:?}");
        assert!(calls_of(&s, "run").is_empty());
        assert!(s.record("stream-a").is_none());
        assert!(s.streamers.lock().unwrap().is_empty());
    }
}

#[test]
fn test_other_contract_in_hello_stops_the_container() {
    covers!("R-RUN-01", "R-RUN-04");
    let s = scene(41200);
    s.plan(Plan::Speaks(CONTRACT + 1));
    s.runs();
    let e = s.start("stream-a").unwrap_err();
    assert_eq!(e.code, Code::ImageMissing, "{e}");
    assert!(e.detail.contains(&format!("{}", CONTRACT + 1)), "{e}");
    let id = container_id(1);
    assert_eq!(
        calls_of(&s, "stop"),
        [["stop", "-t", "20", "--", id.as_str()]]
    );
    let name = s.ctx.paths.container_name(&sid("stream-a"));
    assert_eq!(s.pod.state_of(&name).as_deref(), Some("exited"));
    assert!(s.record("stream-a").is_none());
    assert_eq!(s.streamer_requests(0), ["hello"]);
}

/// An update leaves the sessions of the version before running. The state
/// 0.11 wrote reads, its streamer refuses this build's `hello`, and podman
/// stops the container.
#[test]
fn test_a_session_of_the_version_before_is_stopped() {
    covers!("F-SES-04", "R-RUN-04", "R-RUN-10");
    let s = scene(41550);
    proven(&s);
    s.runs();
    let started = s.start("stream-a").unwrap();
    let id = container_id(1);
    let state = json!({
        "owner": "0123456789abcdef",
        "started": started.since,
        "origin": "surface",
        "kind": "play",
        "surface": "podstage",
        "resolution": "1920x1080@60",
        "container": id,
        "home": s.record("stream-a").unwrap().home,
        "library_rw": false,
        "writes": [],
        "prefixes": [],
        "kept": [],
    });
    let written = |state: &Value| {
        fs::write(s.state_file("stream-a"), state.to_string()).unwrap();
        s.record("stream-a")
    };
    let read = written(&state).expect("a state of 0.11");
    // A key only builds between the two versions wrote.
    let mut more = state.clone();
    more["direct_start"] = true.into();
    assert_eq!(written(&more), Some(read));
    let share = s.ctx.paths.share_dir(&sid("stream-a"));
    {
        let mut streamers = s.streamers.lock().unwrap();
        streamers.clear();
        streamers.push(Streamer::start(Options::new(&share, 2)));
    }

    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(started.since)).unwrap());
    assert_eq!(s.streamer_requests(0), ["hello"]);
    assert_eq!(
        calls_of(&s, "stop"),
        [["stop", "-t", "20", "--", id.as_str()]]
    );
    assert!(s.record("stream-a").is_none());
}
