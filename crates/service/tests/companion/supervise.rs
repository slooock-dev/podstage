//! Restarts of the head and the answers to its calls.

use super::*;
use crate::common::jobs::spec;

#[test]
fn test_head_restart_backoff() {
    covers!("F-HST-28");
    let mut b = Backoff::new(&Timing::default());
    let waits: Vec<u64> = (0..7).map(|_| b.after(Duration::ZERO).as_secs()).collect();
    assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30]);
    // A head that ran a minute: a new outage, the first wait again.
    assert_eq!(b.after(Duration::from_secs(60)), Duration::from_secs(1));
    assert_eq!(b.after(Duration::ZERO), Duration::from_secs(2));

    // A head that ends starts again; the service's stop stops it.
    let rig = Rig::new(CONFIG);
    let svc = rig.serve();
    rig.serving(&svc);
    assert_eq!(rig.head_runs.load(Ordering::SeqCst), 1);
    rig.head(FakeHead::drop_subscribed);
    until("a second head", || {
        rig.head_runs.load(Ordering::SeqCst) == 2
    });
    rig.serving(&svc);
    svc.stop().unwrap();
    let stops = rig.podman_calls("stop");
    assert!(
        stops
            .iter()
            .any(|s| s == &["stop", "-t", "3", "--", HEAD_ID]),
        "{stops:?}"
    );
}

/// The network of each head start so far.
fn networks(rig: &Rig) -> Vec<String> {
    let runs = rig.podman_calls("run");
    runs.iter()
        .filter(|a| a.iter().any(|w| w == "head"))
        .map(|a| a[a.iter().position(|w| w == "--network").unwrap() + 1].clone())
        .collect()
}

/// Moonlight's ports are open on the LAN while access from the network is
/// on or a Moonlight is paired, and closed otherwise. The head goes from one
/// to the other while the service runs on, and is announced only while its
/// ports are open.
#[test]
fn test_moonlight_ports_are_open_only_with_a_reason() {
    covers!("F-HST-33", "F-HST-29");
    let rig = Rig::new(CONFIG);
    let svc = rig.serve();
    rig.serving(&svc);
    let announced = || svc.shared().discovery.head_wanted().is_some();
    assert_eq!(networks(&rig), ["none"]);
    assert!(!announced());
    rig.world.config(&lan_on());
    until("the LAN head", || networks(&rig).len() == 2);
    rig.serving(&svc);
    until("the record", announced);
    // A Moonlight pairs: nothing moves, and it keeps the ports open when
    // access from the network goes.
    let deck = devices::add_moonlight(&rig.world.ctx(), "steamdeck", CERT_A).unwrap();
    rig.world.config(CONFIG);
    until("LAN access off", || !svc.shared().lan_bound());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(networks(&rig), ["none", "host"]);
    assert!(announced());
    // The last Moonlight goes, one comes back.
    devices::revoke(&rig.world.ctx(), &deck.id).unwrap();
    until("the closed head", || networks(&rig).len() == 3);
    rig.serving(&svc);
    assert!(!announced());
    devices::add_moonlight(&rig.world.ctx(), "steamdeck", CERT_B).unwrap();
    until("the open head", || networks(&rig).len() == 4);
    rig.serving(&svc);
    until("the record", announced);
    assert_eq!(networks(&rig), ["none", "host", "none", "host"]);
    svc.stop().unwrap();
}

#[test]
fn test_head_restarts_on_image_change() {
    covers!("F-HST-28", "F-HST-24");
    let rig = Rig::new(CONFIG);
    let svc = rig.serve();
    rig.serving(&svc);
    assert_eq!(rig.caps_runs.load(Ordering::SeqCst), 1);
    // A rebuilt session image: the head and the caps follow once the
    // image is looked at again, here by a page's read past the facts' age.
    *rig.image.lock().unwrap() = REBUILT.to_owned();
    rig.pod.remove_image(IMAGE);
    fits(
        rig.pod
            .image(REBUILT)
            .name(&rig.world.paths().session_image()),
    )
    .add();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(rig.head_runs.load(Ordering::SeqCst), 1, "nothing looked");
    rig.world.advance(Duration::from_secs(61));
    let answer = local(&svc, &Request::get("/api/v1/state"));
    assert_eq!(answer.status, 200, "{answer:?}");
    until("a second head", || {
        rig.head_runs.load(Ordering::SeqCst) == 2
    });
    rig.serving(&svc);
    assert_eq!(rig.caps_runs.load(Ordering::SeqCst), 2);
    assert_eq!(rig.head_runs.load(Ordering::SeqCst), 2);
    svc.stop().unwrap();
}

/// The graphics libraries podstage fetched arrived: the head runs with
/// what the GPU encoded without them, so it starts again with a new probe.
#[test]
fn test_head_restarts_when_the_gpu_is_to_be_probed_again() {
    covers!("F-HST-28", "F-SET-15");
    let rig = Rig::new(CONFIG);
    let svc = rig.serve();
    rig.serving(&svc);
    assert_eq!(rig.caps_runs.load(Ordering::SeqCst), 1);
    ops::host::forget_probe(&rig.world.ctx());
    until("a second head", || {
        rig.head_runs.load(Ordering::SeqCst) == 2
    });
    rig.serving(&svc);
    assert_eq!(rig.caps_runs.load(Ordering::SeqCst), 2);
    // Probed once: it does not start again for it.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(rig.head_runs.load(Ordering::SeqCst), 2);
    svc.stop().unwrap();
}

#[test]
fn test_handler_error_answers_and_keeps_the_loop() {
    covers!("F-HST-28", "F-HST-16");
    let rig = Rig::new(CONFIG);
    let svc = rig.serve();
    rig.serving(&svc);
    let app = apps::app_id(&sid("stream-a"));
    let runs = rig.podman_calls("run").len();
    // A device the register does not know: refused, no start.
    rig.head(|h| h.call(&launch(7, SHA_A, app)));
    let answer = rig.head(|h| h.answer(7, WAIT)).expect("an answer");
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(answer["error"]["code"], "launch_failed");
    assert_eq!(answer["error"]["status"], 403);
    assert_eq!(
        answer["error"]["text"],
        "This device may not open stream-a."
    );
    assert_eq!(rig.head_runs.load(Ordering::SeqCst), 1);
    assert_eq!(rig.podman_calls("run").len(), runs, "nothing started");
    // The next call is served.
    let cancel = HeadCall::Cancel(HeadCancel {
        id: 8,
        device: SHA_A.to_owned(),
    });
    rig.head(|h| h.call(&cancel));
    let answer = rig.head(|h| h.answer(8, WAIT)).expect("an answer");
    assert_eq!(answer["ok"], true, "{answer}");
    svc.stop().unwrap();
}

/// `head.launch` and `head.resume` name the client's address: the prepare
/// arms the streamer's RTSP gate for it alone, and without one there is
/// nothing to arm it for. A call without it does not read: `bad_request`
/// with its id, nothing starts, and the next call is served.
#[test]
fn test_a_launch_or_resume_without_a_peer_is_bad_request() {
    covers!("F-HST-28", "F-HST-16");
    let rig = Rig::new(CONFIG);
    let svc = rig.serve();
    rig.serving(&svc);
    let app = apps::app_id(&sid("stream-a"));
    let runs = rig.podman_calls("run").len();
    let launch = serde_json::to_value(launch(7, SHA_A, app)).unwrap();
    let resume = json!({
        "id": 8, "type": "head.resume", "device": SHA_A, "app_id": app,
        "keys": launch["keys"], "audio": launch["audio"], "peer": launch["peer"],
    });
    for mut call in [launch, resume] {
        let id = call["id"].as_u64().unwrap();
        call.as_object_mut().unwrap().remove("peer");
        rig.head(|h| h.send_raw(call.to_string().as_bytes()));
        let answer = rig.head(|h| h.answer(id, WAIT)).expect("an answer");
        assert_eq!(answer["ok"], false, "{answer}");
        assert_eq!(answer["error"]["code"], "bad_request", "{answer}");
    }
    assert_eq!(rig.podman_calls("run").len(), runs, "nothing started");
    let cancel = HeadCall::Cancel(HeadCancel {
        id: 9,
        device: SHA_A.to_owned(),
    });
    rig.head(|h| h.call(&cancel));
    let answer = rig.head(|h| h.answer(9, WAIT)).expect("an answer");
    assert_eq!(answer["ok"], true, "{answer}");
    svc.stop().unwrap();
}

/// Panics, or sleeps past the wait, or answers.
struct Odd;

impl Handler for Odd {
    fn handle(&self, call: HeadCall) -> Reply {
        match call.id() {
            1 => panic!("a handler defect"),
            2 => {
                std::thread::sleep(Duration::from_millis(400));
                Reply::Prepared(Ok(PrepareAnswer {
                    id: 2,
                    ok: true,
                    rtsp_port: 1,
                    resumed: false,
                }))
            }
            _ => Reply::Done(Ok(())),
        }
    }

    fn late(&self, _: &HeadCall) -> Reply {
        Reply::Prepared(Err(podstage_proto::host::Failure::new(
            podstage_proto::host::HostCode::LaunchFailed,
            "late",
        )))
    }

    fn failed(&self, _: &HeadCall) -> Reply {
        Reply::Prepared(Err(podstage_proto::host::Failure::new(
            podstage_proto::host::HostCode::Internal,
            "failed",
        )))
    }
}

#[test]
fn test_a_panic_or_a_late_handler_still_answers() {
    covers!("F-HST-28", "F-HST-14");
    let w = World::new();
    w.config(CONFIG);
    let pod = w.run().podman();
    pod.image(IMAGE).name(&w.paths().session_image()).add();
    w.procs().add_complete(std::process::id(), "head");
    pod.container(&w.paths().head_container())
        .id(HEAD_ID)
        .state("running")
        .image(IMAGE)
        .head()
        .pid(std::process::id())
        .add();
    let head = FakeHead::start(Options::new(&w.paths().head_socket(), CONTRACT));
    let ctx = w.ctx();
    let calls = Head::connect(&ctx, WAIT).unwrap().subscribe().unwrap();
    let replier = calls.replier();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let handler: Arc<dyn Handler> = Arc::new(Odd);
    let wait = Duration::from_millis(100);
    rt.block_on(async {
        for id in [1, 2, 3] {
            let call = launch(id, SHA_A, 1);
            calls::answer(handler.clone(), replier.clone(), call, wait).await;
        }
    });
    let failed = head.answer(1, WAIT).unwrap();
    assert_eq!(failed["error"]["code"], "internal", "{failed}");
    let late = head.answer(2, WAIT).unwrap();
    assert_eq!(late["error"]["text"], "late", "{late}");
    let ok = head.answer(3, WAIT).unwrap();
    assert_eq!(ok["ok"], true, "{ok}");
    // One answer per call: the late job's own answer is dropped.
    std::thread::sleep(Duration::from_millis(500));
    drop(calls);
}

/// Held by each test whose head waits for the image: the log is the
/// process's, so two of them at once count each other's line.
static IMAGE_WAIT: Mutex<()> = Mutex::new(());

fn head_waits() -> usize {
    logs::lines()
        .iter()
        .filter(|l| l.contains("the head waits"))
        .count()
}

/// Without the session image nothing runs; the look for it is at most one
/// in 30 s of the world's clock, and one line says why.
#[test]
fn test_the_supervisor_waits_for_the_image_and_starts_the_head_when_it_appears() {
    covers!("F-HST-28", "F-HST-24");
    logs::capture();
    let _alone = IMAGE_WAIT.lock().unwrap_or_else(|e| e.into_inner());
    let waited = head_waits();
    let rig = Rig::new(CONFIG);
    rig.pod.remove_image(IMAGE);
    let svc = rig.serve();
    until("the wait", || svc.shared().companion.image_missing());
    let looks = || rig.podman_calls("image").len();
    let before = looks();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(looks(), before, "no look before 30 s of the clock");
    rig.world.advance(Duration::from_secs(31));
    until("a look", || looks() > before);
    std::thread::sleep(Duration::from_millis(200));
    let looked = looks();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(looks(), looked, "the next look is 30 s after this one");
    assert!(svc.shared().companion.image_missing());
    assert!(rig.podman_calls("run").is_empty(), "nothing runs");
    assert_eq!(head_waits() - waited, 1);

    fits(
        rig.pod
            .image(IMAGE)
            .name(&rig.world.paths().session_image()),
    )
    .add();
    rig.world.advance(Duration::from_secs(31));
    until("a head", || rig.head_runs.load(Ordering::SeqCst) == 1);
    rig.serving(&svc);
    assert!(!svc.shared().companion.image_missing());
    svc.stop().unwrap();
}

/// The image of 0.11 after an update: as good as none. Its head would
/// refuse this build and be started again for good, and the tray would not
/// ask for the build.
#[test]
fn test_the_supervisor_waits_for_an_image_of_this_version() {
    covers!("F-HST-28", "F-HST-24", "F-TRY-01");
    let _alone = IMAGE_WAIT.lock().unwrap_or_else(|e| e.into_inner());
    let rig = Rig::new(CONFIG);
    rig.pod.remove_image(IMAGE);
    let name = rig.world.paths().session_image();
    let old = rig.pod.image(IMAGE).name(&name);
    old.label(CONTRACT_LABEL, "2").add();
    let svc = rig.serve();
    until("the wait", || svc.shared().companion.image_missing());
    let looks = || rig.podman_calls("image").len();
    let before = looks();
    rig.world.advance(Duration::from_secs(31));
    until("a look", || looks() > before);
    std::thread::sleep(Duration::from_millis(300));
    assert!(svc.shared().companion.image_missing());
    assert!(rig.podman_calls("run").is_empty(), "nothing runs");

    rig.pod.remove_image(IMAGE);
    *rig.image.lock().unwrap() = REBUILT.to_owned();
    fits(rig.pod.image(REBUILT).name(&name)).add();
    rig.world.advance(Duration::from_secs(31));
    until("a head", || rig.head_runs.load(Ordering::SeqCst) == 1);
    rig.serving(&svc);
    assert!(!svc.shared().companion.image_missing());
    svc.stop().unwrap();
}

/// A build through podstage ends a job: the keeper looks at once, without
/// the clock moving, and the image is no longer told as missing while the
/// head of it starts.
#[test]
fn test_a_job_wakes_the_wait_for_the_image() {
    covers!("F-HST-28", "F-HST-24", "F-TRY-01");
    let _alone = IMAGE_WAIT.lock().unwrap_or_else(|e| e.into_inner());
    let rig = Rig::new(CONFIG);
    rig.pod.remove_image(IMAGE);
    let svc = rig.serve();
    until("the wait", || svc.shared().companion.image_missing());
    let gate = rig.caps_gate.lock().unwrap();
    fits(
        rig.pod
            .image(IMAGE)
            .name(&rig.world.paths().session_image()),
    )
    .add();
    svc.shared()
        .jobs
        .start(
            spec("play.stop", Some("stream-a")),
            || Ok(()),
            |_| Ok(json!({})),
        )
        .unwrap();
    until("the caps probe", || {
        rig.caps_runs.load(Ordering::SeqCst) == 1
    });
    assert!(!svc.shared().companion.image_missing());
    assert_eq!(rig.head_runs.load(Ordering::SeqCst), 0);
    drop(gate);
    rig.serving(&svc);
    svc.stop().unwrap();
}

/// A build that ends while the look for the image is under way: its start
/// and its end are one change by then, and the answer that comes after it
/// is an old one. The keeper looks again all the same, without the clock
/// moving.
#[test]
fn test_a_job_during_the_look_wakes_the_wait_for_the_image() {
    covers!("F-HST-28", "F-HST-24", "F-TRY-01");
    let _alone = IMAGE_WAIT.lock().unwrap_or_else(|e| e.into_inner());
    let rig = Rig::new(CONFIG);
    let looking = Arc::new(AtomicU32::new(0));
    let answer = Arc::new(Mutex::new(()));
    let held = answer.lock().unwrap();
    {
        let (looking, answer) = (looking.clone(), answer.clone());
        rig.world
            .run()
            .on("podman", ["image", "exists"])
            .once()
            .answer_with(move |_| {
                looking.fetch_add(1, Ordering::SeqCst);
                drop(answer.lock().unwrap());
                Outcome::Ran {
                    status: 1,
                    out: String::new(),
                    err: String::new(),
                    truncated: false,
                }
            });
    }
    let svc = rig.serve();
    until("the look", || looking.load(Ordering::SeqCst) == 1);
    let jobs = &svc.shared().jobs;
    let before = jobs.generation();
    jobs.start(
        spec("play.stop", Some("stream-a")),
        || Ok(()),
        |_| Ok(json!({})),
    )
    .unwrap();
    until("the job's end", || jobs.generation() == before + 2);
    drop(held);
    rig.serving(&svc);
    assert!(!svc.shared().companion.image_missing());
    svc.stop().unwrap();
}
