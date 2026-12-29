//! What the head tests share: certificates, a device, a launch call, the
//! head container in podman's table.

#![allow(dead_code)] // each test uses some of it

use std::sync::atomic::Ordering;

use podstage_core::auth::devices::{self, Device};
use podstage_core::session::apps;
use podstage_proto::host::{Audio, HeadLaunch, Keys, Mode};

use crate::scene::*;

/// Two certificates: PEM text and the SHA-256 of its DER bytes.
pub const CERT_A: &str = "-----BEGIN CERTIFICATE-----\n\
                          cG9kc3RhZ2UgdGVzdCBjZXJ0aWZpY2F0ZSBhIAAB/v8=\n\
                          -----END CERTIFICATE-----\n";
pub const SHA_A: &str = "5d820f7ceaf51724ebf17d8812173a4187bfbb514d76b9c909042e5a3152864f";
pub const CERT_B: &str = "-----BEGIN CERTIFICATE-----\n\
                          cG9kc3RhZ2UgdGVzdCBjZXJ0aWZpY2F0ZSBiIBAgMA==\n\
                          -----END CERTIFICATE-----\n";
pub const SHA_B: &str = "a7cc6292167fd5c4bf88131f7011266f2fa7fbb8294de8796fc35d1c2168af92";

/// The id of the head container in podman's table.
pub const HEAD_ID: &str = "4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead";

/// The streamer, the head and every init run as this process: the peer
/// pid each link reads is this process's, and podman names it as the
/// containers' init.
pub fn proven(s: &Scene) {
    let me = std::process::id();
    s.init_pid.store(me, Ordering::SeqCst);
    s.procs.add_complete(me, "fake-streamer");
}

/// The head container runs, its init this process.
pub fn head_runs(s: &Scene) {
    s.pod
        .container(&s.ctx.paths.head_container())
        .id(HEAD_ID)
        .state("running")
        .image(IMAGE)
        .head()
        .pid(std::process::id())
        .add();
}

/// The Moonlight device `steamdeck` with certificate A.
pub fn deck(s: &Scene) -> Device {
    devices::add_moonlight(&s.ctx, "steamdeck", CERT_A).unwrap()
}

/// A launch of `sandbox` by the device of certificate A at 1920x1080@60.
pub fn launch_of(sandbox: &str) -> HeadLaunch {
    HeadLaunch {
        id: 7,
        device: SHA_A.to_owned(),
        app_id: apps::app_id(&sid(sandbox)),
        mode: Mode {
            width: 1920,
            height: 1080,
            fps: 60,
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
        bitrate_kbps: Some(20000),
        peer: MOONLIGHT,
    }
}

/// The launching Moonlight client, a client elsewhere in the LAN.
pub const MOONLIGHT: podstage_proto::host::Peer = podstage_proto::host::Peer::Address(
    std::net::IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 60)),
);
