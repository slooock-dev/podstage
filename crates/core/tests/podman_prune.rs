//! The prune of superseded session images: the candidate filter, the
//! check of the containers that use a candidate, the refusal while a
//! session runs.
//!
//! podman never runs here: a scripted runner (`support`) answers in its
//! place.

use std::thread;
use std::time::Duration;

use podstage_core::locks;
use podstage_core::podman::calls;
use podstage_core::podman::image::{self, KeptImage, KeptWhy, Pruned};
use podstage_core::run::Outcome;
use podstage_proto::Code;
use podstage_testkit::covers;
use podstage_testkit::fake_run::{FakeRun, failed, ran};
use serde_json::{Value, json};

use crate::fixtures::{IMAGE, IMAGE_DEV, PS, code, ps_json, ps_row, scene, scene_of, session_row};

/// The listing of every container prune reads before a removal.
const USERS: &[&str] = &["podman", "ps", "-a", "--format", "json"];

/// Ends a scene: prune never forces but for the LAN switch, so no other
/// call of it in this file carries `-f` or `--force`; then every expected
/// call came.
fn done(fake: &FakeRun) {
    for call in fake.calls() {
        assert!(
            !call.args.iter().any(|a| a == "-f" || a == "--force")
                || call.args.last().is_some_and(|a| a == "podstage-lan-id"),
            "{}",
            call.display()
        );
    }
    fake.finish();
}

#[test]
fn test_null_listing_is_the_empty_list() {
    covers!("R-RUN-05");
    let s = scene();
    s.fake.expect(PS, ran(0, "null\n"));
    assert!(calls::ps_sessions(&s.ctx).unwrap().is_empty());
    s.fake.expect(PS, ran(0, "null"));
    s.fake.expect(&strs(&images_argv(IMAGE)), ran(0, "null"));
    assert_eq!(image::prune(&s.ctx).unwrap(), Pruned::default());
    done(&s.fake);

    // Only the literal null: an empty output, another document, a failure
    // and silence stay what they are.
    for (answer, want) in [
        (ran(0, ""), Code::Internal),
        (ran(0, "{}"), Code::Internal),
        (ran(0, "[null]"), Code::Internal),
        (ran(125, "null"), Code::Internal),
        (Outcome::NoAnswer, Code::NoAnswer),
    ] {
        s.fake.expect(PS, answer);
        assert_eq!(code(calls::ps_sessions(&s.ctx).unwrap_err()), want);
    }
    done(&s.fake);
}

fn image_row(id: &str, names: &[&str], labels: Value, size: i64) -> Value {
    json!({
        "Id": id,
        "ParentId": "",
        "RepoTags": null,
        "RepoDigests": [],
        "Size": size,
        "SharedSize": 0,
        "VirtualSize": size,
        "Labels": labels,
        "Containers": 0,
        "Names": if names.is_empty() { Value::Null } else { json!(names) },
        "Digest": "sha256:0",
        "Created": 981173106,
        "CreatedAt": "2001-02-03T04:05:06Z",
    })
}

fn images_argv(image: &str) -> Vec<String> {
    [
        "podman",
        "images",
        "--filter",
        &format!("label=io.podstage.image={image}"),
        "--format",
        "json",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect()
}

fn strs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

#[test]
fn test_prune_removes_only_this_instances_superseded_images() {
    covers!("T-RUN-22", "F-RUN-05");
    let s = scene();
    let list = images_argv(IMAGE);
    // podman answers as if it ignored both filters: every kind is listed,
    // and only this instance's untagged builds may go.
    let mixed = json!([
        // This instance's superseded build and a layer of it.
        image_row(
            "own-old",
            &[],
            json!({ "io.podstage.image": IMAGE, "io.podstage.src-hash": "a1" }),
            100
        ),
        image_row("own-layer", &[], json!({ "io.podstage.image": IMAGE }), 10),
        // Another instance's superseded build.
        image_row(
            "dev-old",
            &[],
            json!({ "io.podstage.image": IMAGE_DEV, "io.podstage.src-hash": "b2" }),
            1000
        ),
        // An image of 0.10: its build label, no image label.
        image_row(
            "v010-old",
            &[],
            json!({ "io.podstage.src-hash": "c3" }),
            1000
        ),
        // Another program's untagged images.
        image_row("other", &[], json!({ "maintainer": "someone" }), 1000),
        image_row("bare", &[], Value::Null, 1000),
        // This instance's current image, and the one before.
        image_row(
            "own-now",
            &[IMAGE],
            json!({ "io.podstage.image": IMAGE, "io.podstage.src-hash": "d4" }),
            1000
        ),
        image_row(
            "own-before",
            &["localhost/podstage-session:previous"],
            json!({ "io.podstage.image": IMAGE, "io.podstage.src-hash": "e5" }),
            1000
        ),
        // A development variant on top of this instance's image.
        image_row(
            "variant",
            &[],
            json!({ "io.podstage.image": IMAGE, "io.podstage.dev-variant": "1" }),
            1000
        ),
    ]);
    s.fake.expect(PS, ran(0, "[]"));
    s.fake.expect(&strs(&list), ran(0, &mixed.to_string()));
    s.fake.expect(USERS, ran(0, "[]"));
    s.fake
        .expect(&["podman", "image", "rm", "--", "own-old"], ran(0, ""));
    s.fake
        .expect(&["podman", "image", "rm", "--", "own-layer"], ran(0, ""));
    s.fake.expect(&strs(&list), ran(0, "[]"));
    let pruned = image::prune(&s.ctx).unwrap();
    assert_eq!(
        pruned,
        Pruned {
            count: 2,
            freed: 110,
            kept: vec![]
        }
    );
    done(&s.fake);

    // Another instance prunes its own only.
    let d = scene_of("dev");
    let list_dev = images_argv(IMAGE_DEV);
    d.fake.expect(PS, ran(0, "[]"));
    d.fake.expect(&strs(&list_dev), ran(0, &mixed.to_string()));
    d.fake.expect(USERS, ran(0, "[]"));
    d.fake
        .expect(&["podman", "image", "rm", "--", "dev-old"], ran(0, ""));
    d.fake.expect(&strs(&list_dev), ran(0, "[]"));
    assert_eq!(
        image::prune(&d.ctx).unwrap(),
        Pruned {
            count: 1,
            freed: 1000,
            kept: vec![]
        }
    );
    done(&d.fake);

    // A podman that keeps listing a removed image stops after 8 rounds.
    let one = json!([image_row(
        "own-old",
        &[],
        json!({ "io.podstage.image": IMAGE }),
        5
    )]);
    s.fake.expect(PS, ran(0, "[]"));
    for _ in 0..8 {
        s.fake.expect(&strs(&list), ran(0, &one.to_string()));
        s.fake.expect(USERS, ran(0, "[]"));
        s.fake
            .expect(&["podman", "image", "rm", "--", "own-old"], ran(0, ""));
    }
    image::prune(&s.ctx).unwrap();
    let rms = s
        .fake
        .calls()
        .iter()
        .filter(|c| c.args[0] == "image" && c.args[1] == "rm")
        .count();
    assert_eq!(rms, 8);
    done(&s.fake);

    // A refused or unanswered removal keeps the image and is no count; a
    // round that removed nothing is the last.
    for answer in [failed(2, "Error: image is in use"), Outcome::NoAnswer] {
        s.fake.expect(PS, ran(0, "[]"));
        s.fake.expect(&strs(&list), ran(0, &one.to_string()));
        s.fake.expect(USERS, ran(0, "[]"));
        s.fake
            .expect(&["podman", "image", "rm", "--", "own-old"], answer.clone());
        let refused = KeptImage {
            id: "own-old".into(),
            why: KeptWhy::Refused,
        };
        let want = Pruned {
            count: 0,
            freed: 0,
            kept: vec![refused],
        };
        assert_eq!(image::prune(&s.ctx).unwrap(), want, "{answer:?}");
        done(&s.fake);
    }
    // A listing that does not decode removes nothing.
    s.fake.expect(PS, ran(0, "[]"));
    s.fake.expect(&strs(&list), ran(0, "[{\"Id\": 1}]"));
    assert!(image::prune(&s.ctx).is_err());
    done(&s.fake);
}

#[test]
fn test_prune_refused_while_a_session_runs() {
    covers!("F-RUN-05");
    let s = scene();
    let running = ps_json(&[session_row(
        "aaa",
        "podstage-session-stream-a",
        "running",
        "stream-a",
        "",
    )]);
    // A session of this instance: refused before any image is listed.
    s.fake.expect(PS, ran(0, &running));
    let e = image::prune(&s.ctx).unwrap_err();
    assert_eq!(e.code, Code::SessionRunning, "{e}");
    done(&s.fake);
    // A podman that does not answer counts as a running session.
    s.fake.expect(PS, Outcome::NoAnswer);
    assert_eq!(code(image::prune(&s.ctx).unwrap_err()), Code::NoAnswer);
    done(&s.fake);

    // Sessions of another instance and of 0.10 run on images this prune
    // never touches: they do not refuse it.
    let others = ps_json(&[
        session_row(
            "ccc",
            "podstage-session-stream-c-dev",
            "running",
            "stream-c",
            "dev",
        ),
        ps_row("eee", "podstage-runtime", "running", json!({})),
    ]);
    s.fake.expect(PS, ran(0, &others));
    s.fake.expect(&strs(&images_argv(IMAGE)), ran(0, "[]"));
    assert_eq!(image::prune(&s.ctx).unwrap(), Pruned::default());
    done(&s.fake);

    // Inside a caller that holds the global lock exclusive the prune runs;
    // while another holder has it, the prune is refused.
    {
        let _held = locks::global(&s.ctx, locks::Mode::Exclusive, Duration::ZERO).unwrap();
        s.fake.expect(PS, ran(0, "[]"));
        s.fake.expect(&strs(&images_argv(IMAGE)), ran(0, "[]"));
        image::prune(&s.ctx).unwrap();
        done(&s.fake);
    }
    let ctx2 = s.ctx.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let holder = thread::spawn(move || {
        let _held = locks::global(&ctx2, locks::Mode::Shared, Duration::ZERO).unwrap();
        tx.send(()).unwrap();
        done_rx.recv().unwrap();
    });
    rx.recv().unwrap();
    assert_eq!(code(image::prune(&s.ctx).unwrap_err()), Code::Busy);
    done_tx.send(()).unwrap();
    holder.join().unwrap();
    done(&s.fake);
}

/// One row of `podman ps -a --format json` as the users listing reads it.
fn user_row(name: &str, image_id: &str, state: &str, labels: Value) -> Value {
    json!({
        "Id": format!("{name}-id"),
        "Names": [name],
        "Image": "localhost/whatever:latest",
        "ImageID": image_id,
        "State": state,
        "Labels": labels,
        "Status": "",
    })
}

#[test]
fn test_prune_keeps_images_in_use() {
    covers!("T-RUN-22", "F-RUN-05");
    let s = scene();
    let list = images_argv(IMAGE);
    let id = |c: char| c.to_string().repeat(64);
    let own = |c: char| image_row(&id(c), &[], json!({ "io.podstage.image": IMAGE }), 1);
    // Five superseded builds of this instance.
    let listing = json!([own('1'), own('2'), own('3'), own('4'), own('5')]).to_string();
    let session = |sid: &str, instance: &str| json!({ "io.podstage.session": sid, "io.podstage.instance": instance });
    let users = json!([
        // A debug shell of the user on build 1, with podman's id prefix.
        user_row(
            "debug-shell",
            &format!("sha256:{}", id('1')),
            "running",
            Value::Null
        ),
        // Build 2: only dead and never started sessions of this instance.
        user_row(
            "podstage-session-stream-a",
            &id('2'),
            "exited",
            session("stream-a", "")
        ),
        user_row(
            "podstage-session-stream-b",
            &id('2'),
            "created",
            session("stream-b", "")
        ),
        // Build 3: a dead session of another instance.
        user_row(
            "podstage-session-stream-c-dev",
            &id('3'),
            "exited",
            session("stream-c", "dev")
        ),
        // Build 5: a stopped container of another program, by short id.
        user_row("someone-else", &id('5')[..12], "exited", Value::Null),
    ])
    .to_string();
    s.fake.expect(PS, ran(0, "[]"));
    s.fake.expect(&strs(&list), ran(0, &listing));
    s.fake.expect(USERS, ran(0, &users));
    // Build 2: its dead sessions go first, by id, then the image.
    s.fake.expect(
        &["podman", "rm", "--", "podstage-session-stream-a-id"],
        ran(0, ""),
    );
    s.fake.expect(
        &["podman", "rm", "--", "podstage-session-stream-b-id"],
        ran(0, ""),
    );
    s.fake
        .expect(&["podman", "image", "rm", "--", &id('2')], ran(0, ""));
    s.fake
        .expect(&["podman", "image", "rm", "--", &id('4')], ran(0, ""));
    // The next listing names the kept ones again: nothing more to do.
    let left = json!([own('1'), own('3'), own('5')]).to_string();
    s.fake.expect(&strs(&list), ran(0, &left));
    let pruned = image::prune(&s.ctx).unwrap();
    let in_use = |c: char, container: &str| KeptImage {
        id: id(c),
        why: KeptWhy::InUse {
            container: container.to_owned(),
        },
    };
    assert_eq!(
        pruned,
        Pruned {
            count: 2,
            freed: 2,
            kept: vec![
                in_use('1', "debug-shell"),
                in_use('3', "podstage-session-stream-c-dev"),
                in_use('5', "someone-else"),
            ]
        }
    );
    // No call names a kept image or the containers on them.
    for call in s.fake.calls() {
        let args: Vec<String> = call
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        for kept in [id('1'), id('3'), id('5')] {
            assert!(!args.contains(&kept), "{args:?}");
        }
        assert!(!args.iter().any(|a| a.contains("debug-shell")), "{args:?}");
    }
    done(&s.fake);

    // A users listing that does not answer or does not decode keeps every
    // candidate: no answer is never "nobody uses it".
    let no_image_id = json!([{ "Id": "x", "Names": ["x"], "State": "running" }]).to_string();
    let bad_id =
        |image_id: &str| json!([user_row("x", image_id, "running", Value::Null)]).to_string();
    for answer in [
        Outcome::NoAnswer,
        ran(0, "not json"),
        ran(0, &no_image_id),
        ran(0, &bad_id("abc123")),
        ran(0, &bad_id("not-an-image-id")),
    ] {
        s.fake.expect(PS, ran(0, "[]"));
        s.fake
            .expect(&strs(&list), ran(0, &json!([own('1')]).to_string()));
        s.fake.expect(USERS, answer.clone());
        let pruned = image::prune(&s.ctx).unwrap();
        let unknown = KeptImage {
            id: id('1'),
            why: KeptWhy::UsersUnknown,
        };
        assert_eq!(
            (pruned.count, pruned.kept),
            (0, vec![unknown]),
            "{answer:?}"
        );
        done(&s.fake);
    }
}

#[test]
fn test_prune_removes_dead_sessions_first_and_never_forces() {
    covers!("T-RUN-22", "F-RUN-05");
    let s = scene();
    let list = images_argv(IMAGE);
    let id = |c: char| c.to_string().repeat(64);
    let own = |c: char| image_row(&id(c), &[], json!({ "io.podstage.image": IMAGE }), 1);
    let one = |c: char| json!([own(c)]).to_string();
    let session = json!({ "io.podstage.session": "stream-a", "io.podstage.instance": "" });
    let dead = json!([user_row(
        "podstage-session-stream-a",
        &id('2'),
        "exited",
        session
    )])
    .to_string();
    let rm_container = ["podman", "rm", "--", "podstage-session-stream-a-id"];
    let start = || {
        s.fake.expect(PS, ran(0, "[]"));
    };

    // Used only by a dead session of this instance: the container goes,
    // then the image, in that order.
    start();
    s.fake.expect(&strs(&list), ran(0, &one('2')));
    s.fake.expect(USERS, ran(0, &dead));
    s.fake.expect(&rm_container, ran(0, ""));
    s.fake
        .expect(&["podman", "image", "rm", "--", &id('2')], ran(0, ""));
    s.fake.expect(&strs(&list), ran(0, "[]"));
    let pruned = image::prune(&s.ctx).unwrap();
    assert_eq!((pruned.count, pruned.kept), (1, vec![]));
    done(&s.fake);

    // The container removal fails: the image stays, no image removal, and
    // the round removed nothing, so no second listing.
    start();
    s.fake.expect(&strs(&list), ran(0, &one('2')));
    s.fake.expect(USERS, ran(0, &dead));
    s.fake
        .expect(&rm_container, failed(2, "Error: container is in use"));
    let pruned = image::prune(&s.ctx).unwrap();
    let in_use = KeptWhy::InUse {
        container: "podstage-session-stream-a".into(),
    };
    assert_eq!(
        (pruned.count, pruned.kept),
        (
            0,
            vec![KeptImage {
                id: id('2'),
                why: in_use
            }]
        )
    );
    done(&s.fake);

    // podman refuses one image (a container the listing does not show):
    // it stays as refused and is not tried in round two; the other goes.
    start();
    s.fake.expect(
        &strs(&list),
        ran(0, &json!([own('1'), own('4')]).to_string()),
    );
    s.fake.expect(USERS, ran(0, "[]"));
    s.fake.expect(
        &["podman", "image", "rm", "--", &id('1')],
        failed(2, "Error: image is in use by a container"),
    );
    s.fake
        .expect(&["podman", "image", "rm", "--", &id('4')], ran(0, ""));
    s.fake.expect(&strs(&list), ran(0, &one('1')));
    let pruned = image::prune(&s.ctx).unwrap();
    let refused = KeptImage {
        id: id('1'),
        why: KeptWhy::Refused,
    };
    assert_eq!((pruned.count, pruned.kept), (1, vec![refused]));
    done(&s.fake);
}

/// The switch of the session LAN runs some seconds past the last session:
/// it is no user that keeps an old image. Another instance's is.
#[test]
fn test_prune_takes_an_idle_lan_switch_off_an_old_image() {
    covers!("F-SES-10", "F-RUN-05");
    let s = scene();
    let list = images_argv(IMAGE);
    let id = "2".repeat(64);
    let old = json!([image_row(
        &id,
        &[],
        json!({ "io.podstage.image": IMAGE }),
        1
    )])
    .to_string();
    let switch = |name: &str, instance: &str| {
        let labels = json!({ "io.podstage.lan": "1", "io.podstage.instance": instance });
        json!([user_row(name, &id, "running", labels)]).to_string()
    };
    s.fake.expect(PS, ran(0, "[]"));
    s.fake.expect(&strs(&list), ran(0, &old));
    s.fake.expect(USERS, ran(0, &switch("podstage-lan", "")));
    s.fake.expect(
        &["podman", "rm", "-f", "-t", "0", "--", "podstage-lan-id"],
        ran(0, ""),
    );
    s.fake
        .expect(&["podman", "image", "rm", "--", &id], ran(0, ""));
    s.fake.expect(&strs(&list), ran(0, "[]"));
    let pruned = image::prune(&s.ctx).unwrap();
    assert_eq!((pruned.count, pruned.kept), (1, vec![]));
    done(&s.fake);

    s.fake.expect(PS, ran(0, "[]"));
    s.fake.expect(&strs(&list), ran(0, &old));
    s.fake
        .expect(USERS, ran(0, &switch("podstage-lan-dev", "dev")));
    let pruned = image::prune(&s.ctx).unwrap();
    let container = "podstage-lan-dev".into();
    assert_eq!(pruned.kept[0].why, KeptWhy::InUse { container });
    done(&s.fake);
}
