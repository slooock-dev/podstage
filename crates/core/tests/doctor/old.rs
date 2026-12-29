//! What an older version left: its unit and its images.

use podstage_core::run::Outcome;
use podstage_proto::api::CheckStatus::{Info, Ok, Warn};
use podstage_testkit::covers;
use serde_json::json;

use crate::world::{World, failed, ran};

const SHOW: &str =
    "systemctl --user show podstage-web.service --property=LoadState,ActiveState,UnitFileState";
const LIST: &str = "podman images --filter label=io.podstage.src-hash --format json";

fn unit(load: &str, active: &str, file: &str) -> Outcome {
    ran(
        0,
        &format!("LoadState={load}\nActiveState={active}\nUnitFileState={file}\n"),
    )
}

#[test]
fn test_old_unit_named_when_enabled() {
    covers!("F-DOC-08");
    let w = World::new();
    w.config(|c| c.web.lan = Some(true));
    // Not there at all.
    w.sim.on(SHOW, unit("not-found", "inactive", ""));
    let row = w.row("old-unit");
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Ok, "no podstage-web.service")
    );

    // Enabled: it starts at login, maybe on this version's web port.
    w.sim.on(SHOW, unit("loaded", "inactive", "enabled"));
    let row = w.row("old-unit");
    assert_eq!(row.status, Warn);
    assert!(
        row.detail
            .starts_with("podstage-web.service of an older version is enabled"),
        "{}",
        row.detail
    );
    // The port it takes is not measured here: the conflict is a condition,
    // never a fact.
    assert!(
        row.detail.contains("if that is this version's port"),
        "{}",
        row.detail
    );
    assert!(!row.detail.contains("on this version's port it keeps"));
    let fix = row.fix.unwrap();
    assert_eq!(fix.id, "old-unit.disable");
    assert!(!fix.root, "a user unit");
    assert!(
        !fix.all,
        "what touches an older version is never part of fix all"
    );

    // Running without being enabled, its port not readable: named, no
    // claim of a conflict.
    w.sim.on(SHOW, unit("loaded", "active", "disabled"));
    let row = w.row("old-unit");
    assert_eq!(row.status, Warn);
    assert!(row.detail.contains("running"), "{}", row.detail);
    assert!(!row.detail.contains("cannot listen"), "{}", row.detail);

    // Installed but neither: nothing holds anything.
    w.sim.on(SHOW, unit("loaded", "inactive", "disabled"));
    let row = w.row("old-unit");
    assert_eq!(row.status, Ok);
    assert!(row.fix.is_none());

    // No answer is not "no unit".
    w.sim.on(SHOW, Outcome::NoAnswer);
    let row = w.row("old-unit");
    assert_eq!(row.status, Warn);
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
    w.sim.on(SHOW, failed(1, "Failed to connect to bus"));
    assert!(w.row("old-unit").detail.starts_with("could not look"));
}

const CGROUP: &str = "systemctl --user show podstage-web.service --property=ControlGroup";
const UNIT_CGROUP: &str =
    "/user.slice/user-1000.slice/user@1000.service/app.slice/podstage-web.service";
const SS: &str = "ss -Hltnp sport = :47900";

fn listener(pid: u32) -> Outcome {
    ran(
        0,
        &format!("LISTEN 0 128 0.0.0.0:47900 0.0.0.0:* users:((\"podstage\",pid={pid},fd=7))\n"),
    )
}

#[test]
fn test_old_unit_conflicts_only_when_it_holds_this_versions_web_port() {
    covers!("F-DOC-08");
    let w = World::new();
    w.config(|c| {
        c.web.lan = Some(true);
        c.web.port = 47900;
    });
    w.sim.on(SHOW, unit("loaded", "active", "enabled"));
    w.sim
        .on(CGROUP, ran(0, &format!("ControlGroup={UNIT_CGROUP}\n")));
    w.system_file(
        &format!("/sys/fs/cgroup{UNIT_CGROUP}/cgroup.procs"),
        "4321\n4322\n",
    );
    // This version's web service holds its port: the old unit runs
    // beside it, on a port of its own.
    for answer in [listener(43_221), ran(0, "")] {
        w.sim.on(SS, answer);
        let row = w.row("old-unit");
        assert_eq!(row.status, Info, "{}", row.detail);
        assert!(row.detail.contains("beside"), "{}", row.detail);
        assert!(!row.detail.contains("cannot listen"), "{}", row.detail);
        assert_eq!(row.fix.unwrap().id, "old-unit.disable");
    }
    // A process of the old unit holds it: this version cannot listen.
    w.sim.on(SS, listener(4322));
    let row = w.row("old-unit");
    assert_eq!(row.status, Warn);
    assert!(row.detail.contains("holds port 47900"), "{}", row.detail);
    assert!(row.detail.contains("cannot listen"), "{}", row.detail);
    assert_eq!(row.fix.unwrap().id, "old-unit.disable");
    // The unit's processes not readable: no claim either way.
    w.sim.on(CGROUP, Outcome::NoAnswer);
    let row = w.row("old-unit");
    assert_eq!(row.status, Warn);
    assert!(row.detail.contains("could not be read"), "{}", row.detail);
    assert!(!row.detail.contains("cannot listen"), "{}", row.detail);
    // Without LAN access this version listens on no TCP port.
    w.config(|c| c.web.lan = Some(false));
    let row = w.row("old-unit");
    assert_eq!(row.status, Info);
    assert!(row.detail.contains("beside"), "{}", row.detail);
}

#[test]
fn test_old_images_listed_with_size() {
    covers!("F-DOC-04");
    let w = World::new();
    w.sim.on(LIST, ran(0, "[]"));
    let row = w.row("old-images");
    assert_eq!((row.status, row.detail.as_str()), (Ok, "none"));
    w.sim.on(LIST, ran(0, "null"));
    assert_eq!(w.row("old-images").detail, "none");

    // The older build stamps the source hash and no recipe label; this
    // version's recipe stamps the recipe label itself, so a hand build of
    // it (no image label) is not an older version's.
    let old = |name: &str, bytes: u64| {
        json!({ "Id": "e".repeat(64), "Names": [name], "VirtualSize": bytes, "Size": bytes / 2,
                "Labels": { "io.podstage.src-hash": "abc" } })
    };
    let hand_build = json!({ "Id": "f".repeat(64), "Names": ["localhost/podstage-session-dev:latest"],
        "VirtualSize": 9_000_000_000u64,
        "Labels": { "io.podstage.src-hash": "abc", "io.podstage.recipe": "session" } });
    let current = json!({ "Id": "b".repeat(64), "Names": ["localhost/podstage-session:latest"],
        "VirtualSize": 9_000_000_000u64,
        "Labels": { "io.podstage.src-hash": "abc", "io.podstage.recipe": "session",
                    "io.podstage.image": "localhost/podstage-session:latest" } });
    let with_launcher = json!({ "Id": "a".repeat(64), "Names": ["localhost/podstage-launcher:latest"],
        "VirtualSize": 1_000_000_000u64,
        "Labels": { "io.podstage.src-hash": "abc", "io.podstage.launcher": "1" } });
    let untagged = json!({ "Id": "d".repeat(64), "Names": null, "VirtualSize": 5,
        "Labels": { "io.podstage.src-hash": "abc" } });
    let unlabeled = json!({ "Id": "c".repeat(64), "Names": ["docker.io/library/alpine:latest"],
        "VirtualSize": 7, "Labels": null });
    w.sim.on(
        LIST,
        ran(
            0,
            &json!([
                current,
                hand_build,
                untagged,
                unlabeled,
                old("localhost/podstage-runtime:latest", 4_200_000_000u64)
            ])
            .to_string(),
        ),
    );
    let row = w.row("old-images");
    assert_eq!(row.status, Warn);
    assert_eq!(
        row.detail,
        "images of an older version: localhost/podstage-runtime:latest 4.2 GB. Remove them once nothing uses them"
    );
    let fix = row.fix.expect("a fix of its own");
    assert_eq!(fix.id, "old-images.remove");
    assert!(!fix.root && !fix.all);

    w.sim.on(
        LIST,
        ran(
            0,
            &json!([
                old("localhost/podstage-runtime:latest", 4_200_000_000u64),
                old("localhost/podstage-legacy:latest", 600_000_000u64)
            ])
            .to_string(),
        ),
    );
    let row = w.row("old-images");
    assert!(
        row.detail
            .contains("localhost/podstage-runtime:latest 4.2 GB"),
        "{}",
        row.detail
    );
    assert!(
        row.detail
            .contains("localhost/podstage-legacy:latest 600 MB"),
        "{}",
        row.detail
    );
    assert!(row.detail.contains("4.8 GB in all"), "{}", row.detail);

    // The rule that lists an image by its labels also lists one with the
    // launcher label, and one image with two names counts once.
    let two_names = json!({ "Id": "9".repeat(64),
        "Names": ["localhost/podstage-runtime:latest", "localhost/podstage-runtime:v1"],
        "VirtualSize": 4_200_000_000u64, "Labels": { "io.podstage.src-hash": "abc" } });
    w.sim
        .on(LIST, ran(0, &json!([two_names, with_launcher]).to_string()));
    let row = w.row("old-images");
    assert_eq!(
        row.detail,
        "images of an older version: localhost/podstage-runtime:latest, localhost/podstage-runtime:v1 4.2 GB, localhost/podstage-launcher:latest 1.0 GB (5.2 GB in all). Remove them once nothing uses them"
    );

    w.sim.on(LIST, Outcome::NoAnswer);
    let row = w.row("old-images");
    assert_eq!(row.status, Warn);
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
    assert!(row.fix.is_none());
}
