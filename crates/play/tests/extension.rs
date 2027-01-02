//! Control messages of an extension through moonlight-common-c, as its
//! patches carry them: sent sealed and only where the host lists the type,
//! received whole and only where the library has no use for the type itself.
//! The host is a handshake and a control stream on loopback. One test: the
//! library has one stream per process.

use std::net::{TcpListener, UdpSocket};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use aes_gcm::Aes128Gcm;
use aes_gcm::aead::{AeadInPlace, KeyInit};
use podstage_play::conn::StreamConfig;
use podstage_play::cursor::{ASK, LOOK, MAX_BODY, REQUEST, STATE};
use podstage_play::ffi::{self, Callbacks, OpusConfig, Unit};
use podstage_play::ticket;
use podstage_testkit::covers;
use tokio_enet::{Event, Host, Packet, PacketMode};

#[path = "support/host.rs"]
mod host;
mod support;

use host::{Ports, nonce, opened};

const FIXTURE: &str = include_str!("fixtures/ticket.json");
const WAIT: Duration = podstage_testkit::wait::LIVENESS;
/// One the library handles itself.
const RUMBLE: u16 = 0x010b;

fn sealed(key: &Aes128Gcm, sequence: u32, kind: u16, body: &[u8]) -> Vec<u8> {
    let mut text = kind.to_le_bytes().to_vec();
    text.extend((body.len() as u16).to_le_bytes());
    text.extend(body);
    let tag = key
        .encrypt_in_place_detached(&nonce(sequence, b'H').into(), b"", &mut text)
        .expect("sealed");
    let length = 4 + tag.len() + text.len();
    let mut out = 1u16.to_le_bytes().to_vec();
    out.extend(u16::try_from(length).expect("fits").to_le_bytes());
    out.extend(sequence.to_le_bytes());
    out.extend(tag);
    out.extend(text);
    out
}

/// Answers [`REQUEST`] with `answers`, once; its body goes to `asked`.
async fn control(
    mut host: Host,
    key: Aes128Gcm,
    asked: mpsc::Sender<Vec<u8>>,
    answers: Vec<(u16, Vec<u8>)>,
) {
    while let Ok(event) = host.recv().await {
        let Event::Receive {
            peer_id, packet, ..
        } = event
        else {
            continue;
        };
        let (kind, body) = opened(&key, &packet.into_data());
        if kind != REQUEST {
            continue;
        }
        let _ = asked.send(body);
        for (at, (kind, body)) in answers.iter().enumerate() {
            let data = sealed(&key, at as u32, *kind, body);
            let peer = host.peer_mut(peer_id).expect("the client");
            peer.send(0, Packet::new(data, PacketMode::ReliableSequenced))
                .expect("queued");
        }
    }
}

/// Decodes nothing and passes on what comes.
struct Receiver(mpsc::Sender<(u16, Vec<u8>)>);

impl Callbacks for Receiver {
    fn peak(&self, _: u32) {}
    fn video_setup(&self, _: i32, _: i32, _: i32, _: i32) -> bool {
        true
    }
    fn video_submit(&self, _: Unit) -> bool {
        true
    }
    fn video_cleanup(&self) {}
    fn audio_init(&self, _: &OpusConfig) -> bool {
        true
    }
    fn audio_sample(&self, _: Option<&[u8]>) {}
    fn audio_cleanup(&self) {}
    fn unsealed(&self) {}
    fn stage_failed(&self, _: &str, _: i32) {}
    fn started(&self) {}
    fn terminated(&self, _: i32) {}
    fn rumble(&self, _: u16, _: u16, _: u16) {
        let _ = self.0.send((RUMBLE, Vec::new()));
    }
    fn motion(&self, _: u16, _: u8, _: u16) {}
    fn extension(&self, kind: u16, body: &[u8]) {
        let _ = self.0.send((kind, body.to_vec()));
    }
    fn arrived(&self, _: u16, _: u64) {}
}

#[test]
fn test_extension_messages_go_both_ways() {
    covers!("F-PLY-13");
    let mut v: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture");
    let rtsp = TcpListener::bind("127.0.0.1:0").expect("listener");
    v["address"] = "127.0.0.1".into();
    v["rtsp_port"] = rtsp.local_addr().expect("addr").port().into();
    let ticket = ticket::parse(v.to_string().as_bytes()).expect("ticket");
    let key = Aes128Gcm::new(&ticket.keys.key.into());

    // The longest body a host may send, an empty one, one that is no
    // message of the cursor, and a type of the library's own in between.
    let long: Vec<u8> = (0..MAX_BODY).map(|n| n as u8).collect();
    let answers = vec![
        (LOOK, long.clone()),
        (RUMBLE, vec![0; 10]),
        (STATE, Vec::new()),
        (0x7777, vec![1, 2, 3]),
    ];
    let quiet = UdpSocket::bind("127.0.0.1:0").expect("socket");
    let silent = quiet.local_addr().expect("addr").port();
    let (asked, asks) = mpsc::channel();
    let ports = Ports {
        audio: silent,
        video: silent,
        control: host::control(move |host| control(host, key, asked, answers)),
    };
    let (heard, _requests) = mpsc::channel();
    let lines = "a=x-rl-control:0x5532,0x5540\na=x-ss-general.encryptionSupported:7\n";
    std::thread::spawn(move || host::handshake(rtsp, lines, ports, heard, "200 OK"));

    let (heard, hears) = mpsc::channel();
    ffi::start(
        &StreamConfig::from_ticket(&ticket),
        Arc::new(Receiver(heard)),
    )
    .expect("the stream");
    assert_eq!(ffi::send_extension(0x5530, &[1], true), Some(false));
    assert_eq!(ffi::send_extension(REQUEST, &ASK, true), Some(true));
    assert_eq!(asks.recv_timeout(WAIT).expect("the request"), ASK);
    // The rumble comes on a thread of its own, at any place.
    let mut got: Vec<(u16, Vec<u8>)> = (0..4)
        .map(|_| hears.recv_timeout(WAIT).expect("a message"))
        .collect();
    let rumbled = got.iter().position(|(kind, _)| *kind == RUMBLE);
    got.remove(rumbled.expect("the library's own"));
    assert_eq!(
        got,
        [(LOOK, long), (STATE, Vec::new()), (0x7777, vec![1, 2, 3])]
    );
    ffi::stop().expect("the stream ran");
    assert_eq!(ffi::send_extension(REQUEST, &ASK, true), None);
}
