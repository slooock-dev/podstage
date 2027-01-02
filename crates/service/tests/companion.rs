//! The companion in `podstage serve`: it starts the head (identity and
//! caps first), proves and subscribes to it, tells it the lists and tells
//! it again when they change (a CLI write included), answers its calls,
//! starts it again after a loss or an image change, stops idle device
//! sessions, and stops the head with the service. The head is the
//! testkit's fake on a real socket; podman is the fake table.

#[path = "companion/lists.rs"]
mod lists;
#[path = "companion/pairing.rs"]
mod pairing;
#[path = "companion/rest.rs"]
mod rest;
#[path = "companion/sessions.rs"]
mod sessions;
#[path = "companion/streams.rs"]
mod streams;
#[path = "companion/supervise.rs"]
mod supervise;

use std::fs;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use podstage_core::auth::devices;
use podstage_core::auth::rights::Sandboxes;
use podstage_core::ops;
use podstage_core::run::{Cmd, Outcome};
use podstage_core::session::{CONTRACT_LABEL, apps, headlink::Head, state};
use podstage_proto::api::Origin;
use podstage_proto::api::PendingPairing;
use podstage_proto::host::{
    Audio, CONTRACT, HeadCall, HeadCancel, HeadLaunch, Keys, Mode, Peer, Pending, PrepareAnswer,
    StreamPhase, StreamState,
};
use podstage_service::companion::Companion;
use podstage_service::companion::calls::{self, DeviceCalls, Handler, Reply};
use podstage_service::companion::supervise::Backoff;
use podstage_service::companion::{CompanionOpts, Timing};
use podstage_service::tray::menu::Event;
use podstage_service::tray::run::{Checked, Doctor};
use podstage_service::tray::{PAIR, drive};
use podstage_service::{Running, ServeOpts};
use podstage_testkit::fake_head::waiting;
use podstage_testkit::fake_head::{FakeHead, Options, Pair};
use podstage_testkit::fake_podman::{ImageBuilder, PodmanFake};
use podstage_testkit::wait::until;
use podstage_testkit::{World, covers, logs, sid};
use serde_json::json;
use tokio::sync::mpsc;

use crate::common::tray::Recorder;
use crate::common::{Request, local, opts};

const IMAGE: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const REBUILT: &str = "2222222222222222222222222222222222222222222222222222222222222222";
const HEAD_ID: &str = "4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead";
const CERT_A: &str = "-----BEGIN CERTIFICATE-----\n\
                      cG9kc3RhZ2UgdGVzdCBjZXJ0aWZpY2F0ZSBhIAAB/v8=\n\
                      -----END CERTIFICATE-----\n";
const SHA_A: &str = "5d820f7ceaf51724ebf17d8812173a4187bfbb514d76b9c909042e5a3152864f";
const CERT_B: &str = "-----BEGIN CERTIFICATE-----\n\
                      cG9kc3RhZ2UgdGVzdCBjZXJ0aWZpY2F0ZSBiIBAgMA==\n\
                      -----END CERTIFICATE-----\n";
const SHA_B: &str = "a7cc6292167fd5c4bf88131f7011266f2fa7fbb8294de8796fc35d1c2168af92";
const CONFIG: &str = "schema = 1\n\n\
    [[sandbox]]\nname = \"stream-a\"\nsteam = false\nport_base = 52000\n";
const WAIT: Duration = podstage_testkit::wait::LIVENESS;

/// [`CONFIG`] with access from the network on.
fn lan_on() -> String {
    CONFIG.replacen("schema = 1\n", "schema = 1\n\n[web]\nlan = true\n", 1)
}

fn args_of(cmd: &Cmd) -> Vec<String> {
    cmd.args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

fn ran(out: &str) -> Outcome {
    Outcome::Ran {
        status: 0,
        out: out.to_owned(),
        err: String::new(),
        truncated: false,
    }
}

fn fast() -> Timing {
    Timing {
        tick: Duration::from_millis(50),
        first_backoff: Duration::from_millis(50),
        max_backoff: Duration::from_millis(400),
        // Real time, past every wait of a test: no head runs this long.
        steady: Duration::from_secs(600),
        // On the world's clock: a test steps past it.
        image_check: Duration::from_secs(60),
        image_poll: Duration::from_secs(30),
        connect: Duration::from_secs(5),
        answer: Duration::from_secs(110),
    }
}

/// An image whose streamer and head this build can talk to.
fn fits(image: ImageBuilder<'_>) -> ImageBuilder<'_> {
    image.label(CONTRACT_LABEL, &CONTRACT.to_string())
}

/// A world whose `podman run` makes the identity, prints the caps, or
/// starts a fake head with its container in the table.
struct Rig {
    world: World,
    pod: PodmanFake,
    /// The head the last run started; an earlier one is dropped first.
    head: Arc<Mutex<Option<FakeHead>>>,
    head_runs: Arc<AtomicU32>,
    caps_runs: Arc<AtomicU32>,
    /// A test that holds it keeps the caps probe from ending.
    caps_gate: Arc<Mutex<()>>,
    image: Arc<Mutex<String>>,
}

impl Rig {
    fn new(config: &str) -> Rig {
        let world = World::new();
        world.config(config);
        let pod = world.run().podman();
        fits(pod.image(IMAGE).name(&world.paths().session_image())).add();
        world.procs().add_complete(std::process::id(), "head");
        let rig = Rig {
            world,
            pod,
            head: Arc::default(),
            head_runs: Arc::default(),
            caps_runs: Arc::default(),
            caps_gate: Arc::default(),
            image: Arc::new(Mutex::new(IMAGE.to_owned())),
        };
        let (paths, pod) = (rig.world.paths(), rig.pod.clone());
        let gate = rig.caps_gate.clone();
        let (head, heads, caps, image) = (
            rig.head.clone(),
            rig.head_runs.clone(),
            rig.caps_runs.clone(),
            rig.image.clone(),
        );
        rig.world
            .run()
            .on("podman", ["run"])
            .answer_with(move |cmd| {
                let a = args_of(cmd);
                if a.iter().any(|w| w == "identity") {
                    fs::write(paths.identity_dir().join("cert.pem"), "made").unwrap();
                    return ran("");
                }
                if a.last().map(String::as_str) == Some("caps") {
                    caps.fetch_add(1, Ordering::SeqCst);
                    drop(gate.lock().unwrap());
                    return ran("{\"codecs\":3,\"hdr\":false,\"pyrowave\":false}\n");
                }
                let mut head = head.lock().unwrap();
                drop(head.take());
                *head = Some(FakeHead::start(Options::new(
                    &paths.head_socket(),
                    CONTRACT,
                )));
                pod.container(&paths.head_container())
                    .id(HEAD_ID)
                    .state("running")
                    .image(&image.lock().unwrap())
                    .head()
                    .pid(std::process::id())
                    .add();
                heads.fetch_add(1, Ordering::SeqCst);
                ran(&format!("{HEAD_ID}\n"))
            });
        rig
    }

    fn serve(&self) -> Running {
        let opts = ServeOpts {
            companion: Some(CompanionOpts {
                lang: "en".to_owned(),
                timing: fast(),
            }),
            ..opts()
        };
        // The caps probe reads the GPU vendor; pinned, so the host's own
        // card plays no part.
        let mut ctx = self.world.ctx();
        ctx.paths.gpu_vendor_override = Some("amd".to_owned());
        podstage_service::start(ctx, opts).expect("start the service")
    }

    /// Runs `f` on the head the last run started.
    fn head<T>(&self, f: impl FnOnce(&FakeHead) -> T) -> T {
        f(self.head.lock().unwrap().as_ref().expect("a head runs"))
    }

    /// Waits until the head is subscribed and was told the lists.
    fn serving(&self, svc: &Running) {
        until("a head", || self.head.lock().unwrap().is_some());
        assert!(self.head(|h| h.wait_subscribed(WAIT)));
        until("the lists", || self.head(|h| !h.apps_sets().is_empty()));
        until("up", || svc.shared().companion.up());
    }

    fn podman_calls(&self, first: &str) -> Vec<Vec<String>> {
        self.world
            .run()
            .calls()
            .iter()
            .filter(|c| c.program == "podman")
            .map(args_of)
            .filter(|a| a.first().map(String::as_str) == Some(first))
            .collect()
    }
}

fn launch(id: u64, device: &str, app_id: i32) -> HeadCall {
    HeadCall::Launch(HeadLaunch {
        id,
        device: device.to_owned(),
        app_id,
        mode: Mode {
            width: 1920,
            height: 1080,
            fps: 60,
            fps_millihz: None,
        },
        keys: Keys {
            key: "00112233445566778899aabbccddeeff".to_owned(),
            key_id: 1,
        },
        audio: Audio {
            channels: 2,
            mask: 3,
        },
        hdr: false,
        bitrate_kbps: None,
        peer: Peer::Address([192, 0, 2, 60].into()),
    })
}
