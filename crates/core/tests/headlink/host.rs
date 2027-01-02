//! The head's side of the host: its link and proof, the identity made
//! once, the caps probed per image, what the head is told, the head's
//! port check, and a start that never needs the head.

use std::fs;
use std::os::unix::net::UnixListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use podstage_core::auth::devices;
use podstage_core::auth::rights::Sandboxes;
use podstage_core::config;
use podstage_core::ops::host;
use podstage_core::ops::idle::IdleWatch;
use podstage_core::podman::argv::{self, Listen};
use podstage_core::podman::image::{self, FACTS_AGE};
use podstage_core::run::{Cmd, Outcome};
use podstage_core::session::CONTRACT_LABEL;
use podstage_core::session::apps;
use podstage_core::session::headlink::{self, Head};
use podstage_proto::Code;
use podstage_proto::host::{
    CONTRACT, Capabilities, HeadDevice, PermittedApps, StreamPhase, StreamState,
};
use podstage_testkit::covers;
use podstage_testkit::fake_head::{FakeHead, Options};

use super::scene::*;
use super::support::*;

fn fake_head(s: &Scene) -> FakeHead {
    FakeHead::start(Options::new(&s.ctx.paths.head_socket(), CONTRACT))
}

fn args(cmd: &Cmd) -> Vec<String> {
    args_of(cmd)
}

fn ran(out: &str) -> Outcome {
    Outcome::Ran {
        status: 0,
        out: out.to_owned(),
        err: String::new(),
        truncated: false,
    }
}

#[test]
fn test_app_id_is_stable_positive_and_distinct() {
    covers!("F-HST-19");
    // The CRC32 of the name, its low 31 bits: the same on every host.
    assert_eq!(apps::app_id(&sid("stream-a")), 300_428_001);
    assert_eq!(apps::app_id(&sid("stream-b")), 148_994_907);
    assert_eq!(apps::app_id(&sid("stream-c")), 2_145_799_117);
    let all = [sid("stream-a"), sid("stream-b"), sid("stream-c")];
    for s in &all {
        assert!(apps::app_id(s) > 0);
        assert_eq!(apps::sid_of(&all, apps::app_id(s)).as_ref(), Some(s));
    }
    assert_eq!(apps::sid_of(&all, 1), None);
    // Two entries of one id: neither is picked.
    let twice = [sid("stream-a"), sid("stream-a")];
    assert_eq!(apps::sid_of(&twice, apps::app_id(&twice[0])), None);
    let listed = apps::listed(&all);
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[1], (sid("stream-b"), 148_994_907));
}

#[test]
fn test_head_proof_refuses_a_foreign_listener() {
    covers!("F-HST-20");
    let s = scene(36600);
    proven(&s);
    let head = fake_head(&s);
    // No head container: the listener is no head; only hello went out.
    let e = Head::connect(&s.ctx, Duration::from_secs(2)).err().unwrap();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    assert_eq!(head.requests(), ["hello"]);
    // The head container's init lives in another pid namespace.
    let other = 4_242_424;
    s.procs.add_complete(other, "head").ns(4_026_532_999);
    s.pod
        .container(&s.ctx.paths.head_container())
        .id(HEAD_ID)
        .state("running")
        .image(IMAGE)
        .head()
        .pid(other)
        .add();
    let e = Head::connect(&s.ctx, Duration::from_secs(2)).err().unwrap();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    assert_eq!(head.requests(), ["hello", "hello"]);
    // Proven: the device list goes out.
    s.pod.remove_container(&s.ctx.paths.head_container());
    head_runs(&s);
    let mut link = Head::connect(&s.ctx, Duration::from_secs(2)).unwrap();
    link.devices_set(Vec::new()).unwrap();
    assert_eq!(head.requests(), ["hello", "hello", "hello", "devices.set"]);
    drop(head);

    // A listener whose hello names a sandbox's session is no head.
    let mut opts = Options::new(&s.ctx.paths.head_socket(), CONTRACT);
    opts.session = sid("stream-a");
    let impostor = FakeHead::start(opts);
    let e = Head::connect(&s.ctx, Duration::from_secs(2)).err().unwrap();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    assert_eq!(impostor.requests(), ["hello"]);
    assert!(!headlink::probe(&s.ctx, Duration::ZERO));
}

#[test]
fn test_head_link_bounds_and_probe() {
    covers!("F-HST-20", "F-HST-21");
    let s = scene(37200);
    proven(&s);
    // Nothing listens: no answer within the wait, probe false.
    let started = Instant::now();
    let e = Head::connect(&s.ctx, Duration::from_millis(200))
        .err()
        .unwrap();
    assert_eq!(e.code, Code::NoAnswer, "{e}");
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(!headlink::probe(&s.ctx, Duration::ZERO));
    // A head of another contract major: image_missing.
    let old = FakeHead::start(Options::new(&s.ctx.paths.head_socket(), CONTRACT + 1));
    let e = Head::connect(&s.ctx, Duration::from_secs(2)).err().unwrap();
    assert_eq!(e.code, Code::ImageMissing, "{e}");
    assert!(!headlink::probe(&s.ctx, Duration::ZERO));
    drop(old);
    // A head that answers: probe true, without podman.
    let head = fake_head(&s);
    let before = s.podman_calls().len();
    assert!(headlink::probe(&s.ctx, Duration::ZERO));
    assert_eq!(s.podman_calls().len(), before);
    assert_eq!(head.requests(), ["hello"]);
}

#[test]
fn test_devices_set_past_the_line_limit_is_refused() {
    covers!("F-HST-21");
    let s = scene(37800);
    proven(&s);
    head_runs(&s);
    let head = fake_head(&s);
    let device = deck(&s);
    let big: Vec<HeadDevice> = (0..64)
        .map(|_| HeadDevice {
            id: device.id.clone(),
            name: "steamdeck".to_owned(),
            cert_sha256: SHA_A.to_owned(),
            cert: "A".repeat(1200),
            apps: PermittedApps::All,
        })
        .collect();
    assert!(!headlink::devices_fit(&big));
    assert!(headlink::devices_fit(&big[..1]));
    let mut link = Head::connect(&s.ctx, Duration::from_secs(2)).unwrap();
    let e = link.devices_set(big).unwrap_err();
    assert_eq!(e.code, Code::TooMany, "{e}");
    // Nothing went out; the connection still serves.
    link.devices_set(Vec::new()).unwrap();
    assert_eq!(head.devices_sets().len(), 1);
}

#[test]
fn test_payload_names_devices_apps_and_who_streams() {
    covers!("F-HST-22");
    let s = scene(38400);
    let a = devices::add_moonlight(&s.ctx, "steamdeck", CERT_A).unwrap();
    let b = devices::add_moonlight(&s.ctx, "tablet", CERT_B).unwrap();
    devices::set_sandboxes(
        &s.ctx,
        b.id.as_str(),
        Sandboxes::Only(vec![sid("stream-b")]),
    )
    .unwrap();
    let (devices, apps) = host::payload(&s.ctx).unwrap();
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].id, a.id);
    assert_eq!(devices[0].cert_sha256, SHA_A);
    assert_eq!(devices[0].cert, CERT_A);
    assert_eq!(devices[0].apps, PermittedApps::All);
    assert_eq!(
        devices[1].apps,
        PermittedApps::Only(vec![apps::app_id(&sid("stream-b"))])
    );
    let titles: Vec<&str> = apps.iter().map(|a| a.title.as_str()).collect();
    assert_eq!(titles, ["stream-a", "stream-b"]);
    assert!(apps.iter().all(|a| !a.running && a.streaming.is_none()));
    // A running session, streamed by the tablet.
    s.plant("stream-b", "b-owner", 5, Some(&container_id(1)));
    let share = s.ctx.paths.share_dir(&sid("stream-b"));
    fs::create_dir_all(&share).unwrap();
    let state = StreamState {
        state: StreamPhase::Streaming.into(),
        device: Some(SHA_B.to_owned()),
        app_id: None,
        since: 1,
        mode: None,
        codec: None,
        lets_in: false,
        hdr: false,
        beside: None,
    };
    fs::write(
        share.join("stream.json"),
        serde_json::to_vec(&state).unwrap(),
    )
    .unwrap();
    let (_, apps) = host::payload(&s.ctx).unwrap();
    assert!(apps[1].running);
    assert_eq!(apps[1].streaming.as_deref(), Some(SHA_B));
    // Idle: nobody streams it.
    let idle = StreamState {
        state: StreamPhase::Idle.into(),
        ..state
    };
    fs::write(
        share.join("stream.json"),
        serde_json::to_vec(&idle).unwrap(),
    )
    .unwrap();
    assert_eq!(host::payload(&s.ctx).unwrap().1[1].streaming, None);
}

#[test]
fn test_identity_is_created_once_and_never_replaced() {
    covers!("F-HST-23");
    let s = scene(39000);
    let dir = s.ctx.paths.identity_dir();
    let made = dir.clone();
    s.w.run().on("podman", ["run"]).answer_with(move |cmd| {
        let a = args_of(cmd);
        assert!(a.iter().any(|w| w == "identity"), "{a:?}");
        fs::write(made.join("cert.pem"), "made").unwrap();
        ran("")
    });
    host::ensure_identity(&s.ctx).unwrap();
    host::ensure_identity(&s.ctx).unwrap();
    let runs = s
        .podman_calls()
        .into_iter()
        .filter(|c| c[0] == "run")
        .count();
    assert_eq!(runs, 1);
    assert_eq!(fs::read_to_string(dir.join("cert.pem")).unwrap(), "made");
    // A folder with files but no certificate is a finding, never remade.
    fs::remove_file(dir.join("cert.pem")).unwrap();
    fs::write(dir.join("key.pem"), "kept").unwrap();
    let e = host::ensure_identity(&s.ctx).unwrap_err();
    assert_eq!(e.code, Code::StoreInvalid, "{e}");
    assert!(e.detail.contains("pairs again"), "{e}");
    let runs = s
        .podman_calls()
        .into_iter()
        .filter(|c| c[0] == "run")
        .count();
    assert_eq!(runs, 1);
    assert_eq!(fs::read_to_string(dir.join("key.pem")).unwrap(), "kept");
}

/// One head start with the identity made: the caps it offers, as the caps
/// file holds them after the start.
fn start_caps(s: &Scene) -> podstage_core::error::Result<Capabilities> {
    let dir = s.ctx.paths.identity_dir();
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("cert.pem"), "made").unwrap();
    host::start_head(&s.ctx, &image::Cache::new(FACTS_AGE), Listen::Lan)?;
    let file = fs::read_to_string(s.ctx.paths.caps_file()).unwrap();
    Ok(serde_json::from_str(&file).unwrap())
}

#[test]
fn test_caps_refresh_on_image_change() {
    covers!("F-HST-24");
    let s = scene(39600);
    let probes = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let seen = probes.clone();
    let head = s.ctx.paths.head_container();
    s.w.run().on("podman", ["run"]).answer_with(move |cmd| {
        let a = args(cmd);
        if a.last().map(String::as_str) != Some("caps") {
            // Every other run is the head's start.
            assert!(
                a.windows(2).any(|w| w[0] == "--name" && w[1] == head),
                "{a:?}"
            );
            return ran("head-id\n");
        }
        seen.fetch_add(1, Ordering::SeqCst);
        ran("{\"codecs\":3,\"hdr\":false,\"pyrowave\":false}\n")
    });
    let caps = start_caps(&s).unwrap();
    assert_eq!(caps.codecs, 3);
    assert_eq!(probes.load(Ordering::SeqCst), 1);
    let file = fs::read_to_string(s.ctx.paths.caps_file()).unwrap();
    assert!(file.contains("\"codecs\":3"), "{file}");
    // The same image: the file stands.
    start_caps(&s).unwrap();
    assert_eq!(probes.load(Ordering::SeqCst), 1);
    // A rebuilt image probes again.
    s.pod.remove_image(IMAGE);
    let rebuilt = "2222222222222222222222222222222222222222222222222222222222222222";
    s.pod
        .image(rebuilt)
        .name(&s.ctx.paths.session_image())
        .label(CONTRACT_LABEL, &CONTRACT.to_string())
        .add();
    start_caps(&s).unwrap();
    assert_eq!(probes.load(Ordering::SeqCst), 2);
    // Without the image: image_missing, no probe.
    s.pod.remove_image(rebuilt);
    let e = start_caps(&s).unwrap_err();
    assert_eq!(e.code, Code::ImageMissing);
    assert_eq!(probes.load(Ordering::SeqCst), 2);
}

#[test]
fn test_caps_without_a_codec_are_probed_again() {
    covers!("F-HST-24", "F-SES-01");
    let s = scene(48800);
    let probes = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let seen = probes.clone();
    let head = s.ctx.paths.head_container();
    s.w.run().on("podman", ["run"]).answer_with(move |cmd| {
        let a = args(cmd);
        if a.last().map(String::as_str) != Some("caps") {
            // Every other run is the head's start.
            assert!(
                a.windows(2).any(|w| w[0] == "--name" && w[1] == head),
                "{a:?}"
            );
            return ran("head-id\n");
        }
        // The first probe while another program holds the GPU's memory.
        if seen.fetch_add(1, Ordering::SeqCst) == 0 {
            ran("{\"codecs\":0,\"hdr\":false,\"pyrowave\":false}\n")
        } else {
            ran("{\"codecs\":3,\"hdr\":false,\"pyrowave\":false}\n")
        }
    });
    assert_eq!(start_caps(&s).unwrap().codecs, 0);
    // The doctor still reads that probe of this image.
    let stored = host::probed_caps(&s.ctx, IMAGE).unwrap();
    assert!(stored.contains("\"codecs\":0"), "{stored}");
    // The next start of the same image probes again and keeps a codec.
    assert_eq!(start_caps(&s).unwrap().codecs, 3);
    assert_eq!(probes.load(Ordering::SeqCst), 2);
    assert_eq!(start_caps(&s).unwrap().codecs, 3);
    assert_eq!(probes.load(Ordering::SeqCst), 2);
}

#[test]
fn test_head_start_refuses_a_port_base_in_a_sandbox_block() {
    covers!("F-HST-25");
    let s = scene(40200);
    fs::create_dir_all(s.ctx.paths.identity_dir()).unwrap();
    put(s.ctx.paths.caps_file(), b"{}");
    for tail in [
        "[host]\nport_base = 40221\n".to_owned(),
        "[web]\nport = 41000\n[host]\nport_base = 41005\n".to_owned(),
    ] {
        s.config_with("", "", &tail);
        let cfg = config::load(&s.ctx).unwrap();
        let e = argv::head(&s.ctx, &cfg, true, Listen::Lan).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{e}");
        assert!(e.extra["fields"]["host.port_base"].is_string(), "{e:?}");
    }
    // Clear of every block: the arguments, the name as Moonlight lists it.
    s.config_with("", "", "[host]\nname = \"podstage\"\nport_base = 47989\n");
    let cfg = config::load(&s.ctx).unwrap();
    let a = argv::head(&s.ctx, &cfg, true, Listen::Lan).unwrap();
    let at = a.iter().position(|w| w == "--name").unwrap();
    assert_eq!(a[at + 1], s.ctx.paths.head_container());
    let at = a.iter().rposition(|w| w == "--name").unwrap();
    assert_eq!(a[at + 1], "podstage");
    // The defaults: the head and the first sandbox share 47989.
    let s = scene(47989);
    fs::create_dir_all(s.ctx.paths.identity_dir()).unwrap();
    put(s.ctx.paths.caps_file(), b"{}");
    s.config("", "");
    let cfg = config::load(&s.ctx).unwrap();
    assert_eq!(cfg.host.port_base, 47989);
    argv::head(&s.ctx, &cfg, true, Listen::Lan).unwrap();
}

#[test]
fn test_cli_start_never_waits_on_the_companion() {
    covers!("F-HST-26");
    let s = scene(40800);
    proven(&s);
    s.runs();
    // A listener on the head socket that never accepts: a start that
    // asked the head would wait on it.
    let socket = s.ctx.paths.head_socket();
    fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    // The companion's tick runs beside the start, a reap round included:
    // the first look that finds the state reaps, the last one finds it.
    let done = Arc::new(AtomicBool::new(false));
    let tick = {
        let (ctx, done) = (s.ctx.clone(), done.clone());
        std::thread::spawn(move || {
            let mut watch = IdleWatch::default();
            let mut looks = 0;
            loop {
                let last = done.load(Ordering::SeqCst);
                watch.look(&ctx, &|_| false);
                host::payload(&ctx).unwrap();
                looks += 1;
                if last {
                    return looks;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        })
    };
    let started = Instant::now();
    s.start("stream-a").unwrap();
    assert!(started.elapsed() < Duration::from_secs(20));
    done.store(true, Ordering::SeqCst);
    assert!(tick.join().unwrap() >= 2);
    // Nobody connected to the head: neither the start nor the tick.
    match listener.accept() {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!("something connected to the head: {other:?}"),
    }
    assert!(
        s.podman_calls()
            .iter()
            .all(|c| !c.iter().any(|w| w.contains("io.podstage.head"))),
        "the start asked about the head"
    );
    assert!(s.record("stream-a").is_some());
}

#[test]
fn test_a_head_start_names_the_slice_only_under_the_systemd_cgroup_manager() {
    covers!("F-HST-23");
    for (manager, want) in [("systemd\n", true), ("cgroupfs\n", false)] {
        let s = scene(41600);
        s.w.run()
            .on("podman", ["info", "--format", "{{.Host.CgroupManager}}"])
            .ok(manager);
        let cert = s.ctx.paths.identity_dir();
        s.w.run().on("podman", ["run"]).answer_with(move |cmd| {
            let a = args(cmd);
            if a.iter().any(|w| w == "identity") {
                fs::write(cert.join("cert.pem"), "made").unwrap();
                ran("")
            } else if a.last().map(String::as_str) == Some("caps") {
                ran("{\"codecs\":3,\"hdr\":false,\"pyrowave\":false}\n")
            } else {
                ran("head-id\n")
            }
        });
        host::start_head(&s.ctx, &image::Cache::new(FACTS_AGE), Listen::Lan).unwrap();
        let head = s
            .podman_calls()
            .into_iter()
            .find(|c| c.starts_with(&["run".to_owned(), "-d".to_owned()]))
            .unwrap();
        let parent = head.iter().position(|a| a == "--cgroup-parent");
        assert_eq!(
            parent.map(|at| head[at + 1].as_str()),
            want.then_some("podstage.slice"),
            "{manager}"
        );
        assert_eq!(head.iter().any(|a| a == "--cgroups=enabled"), want);
    }
}

/// No image, and the image of 0.11, whose head this build cannot talk to:
/// started, it would be started again for good.
#[test]
fn test_start_head_refuses_without_a_fitting_image_and_runs_no_podman() {
    covers!("F-HST-23", "F-HST-24");
    let s = scene(41600);
    for contract in [None, Some("2")] {
        s.pod.remove_image(IMAGE);
        if let Some(contract) = contract {
            s.pod
                .image(IMAGE)
                .name(&s.ctx.paths.session_image())
                .label(CONTRACT_LABEL, contract)
                .add();
        }
        let e = host::start_head(&s.ctx, &image::Cache::new(FACTS_AGE), Listen::Lan).unwrap_err();
        assert_eq!(e.code, Code::ImageMissing, "{contract:?}: {e}");
        assert!(e.detail.contains("podstage runtime build"), "{e}");
        // Only the look at the image: nothing runs, stops or removes.
        let calls = s.podman_calls();
        assert!(calls.iter().all(|c| c[0] == "image"), "{calls:?}");
    }
}
