//! A host as far as moonlight-common-c needs one to stream from it: the
//! RTSP handshake and the control stream's socket, on loopback.

// Each test uses a part of it.
#![allow(dead_code)]

use std::io::Write;
use std::net::{SocketAddr, TcpListener, UdpSocket};
use std::sync::mpsc;
use std::thread;

use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::{Aes128Gcm, Tag};
use podstage_play::conn::{StreamConfig, StreamOptions};
use podstage_play::events::Codec;
use podstage_play::ticket::{self, NativeTicket};
use tokio_enet::{Event, Host, HostConfig};

use super::support::request;

const FIXTURE: &str = include_str!("../fixtures/ticket.json");
/// What a host offers in `encryptionSupported`: the control stream, the
/// picture, the sound.
pub const CONTROL: u32 = 1;
pub const VIDEO: u32 = 2;
pub const AUDIO: u32 = 4;
/// RTP header, its padding, the video header.
const HEADERS: usize = 32;
/// The host's time for a frame in its video header, in 0.1 ms.
pub const HOST_TENTHS: u16 = 25;

/// Where the streams of the session are.
#[derive(Clone, Copy)]
pub struct Ports {
    pub audio: u16,
    pub video: u16,
    pub control: u16,
}

/// Takes every handshake on `listener`. The DESCRIBE answer holds `lines`;
/// each request goes to `heard`, and an ANNOUNCE is answered with `status`.
pub fn handshake(
    listener: TcpListener,
    lines: &str,
    ports: Ports,
    heard: mpsc::Sender<String>,
    status: &str,
) {
    for conn in listener.incoming() {
        let Ok(mut conn) = conn else { return };
        let asked = request(&mut conn);
        let first = asked.lines().next().unwrap_or_default();
        let mut answer = "200 OK";
        let (headers, body) = match first.split_whitespace().next() {
            Some("DESCRIBE") => (
                String::new(),
                format!("{lines}sprop-parameter-sets=AAAAAU\n"),
            ),
            Some("SETUP") => {
                let port = match () {
                    () if first.contains("audio") => ports.audio,
                    () if first.contains("video") => ports.video,
                    () => ports.control,
                };
                let of = format!("Session: 1\r\nTransport: server_port={port}\r\n");
                (of, String::new())
            }
            Some("ANNOUNCE") => {
                answer = status;
                Default::default()
            }
            _ => Default::default(),
        };
        let _ = heard.send(asked);
        let _ = write!(conn, "RTSP/1.0 {answer}\r\n{headers}\r\n{body}");
    }
}

/// Runs `serve` on a control stream's socket, on a thread of its own, until
/// the process ends; the socket's port.
pub fn control<F>(serve: impl FnOnce(Host) -> F + Send + 'static) -> u16
where
    F: Future<Output = ()>,
{
    let (told, port) = mpsc::channel();
    thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async move {
            let any: SocketAddr = "127.0.0.1:0".parse().expect("address");
            let config = HostConfig {
                peer_count: 1,
                channel_limit: 0x30,
                ..Default::default()
            };
            let host = Host::bind(any, config).expect("a control stream");
            let _ = told.send(host.local_addr().expect("addr").port());
            serve(host).await;
        });
    });
    port.recv_timeout(podstage_testkit::wait::LIVENESS)
        .expect("a port")
}

/// The nonce of a message: its number and who sent it.
pub fn nonce(sequence: u32, from: u8) -> [u8; 12] {
    let mut n = [0; 12];
    n[..4].copy_from_slice(&sequence.to_le_bytes());
    (n[10], n[11]) = (from, b'C');
    n
}

/// The type and body of a client's message.
pub fn opened(key: &Aes128Gcm, data: &[u8]) -> (u16, Vec<u8>) {
    let short = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]);
    assert_eq!((short(0), usize::from(short(2))), (1, data.len() - 4));
    let sequence = u32::from_le_bytes(data[4..8].try_into().expect("four"));
    let mut text = data[24..].to_vec();
    key.decrypt_in_place_detached(
        &nonce(sequence, b'C').into(),
        b"",
        &mut text,
        Tag::from_slice(&data[8..24]),
    )
    .expect("sealed with the ticket's key");
    let kind = u16::from_le_bytes([text[0], text[1]]);
    (kind, text.split_off(4))
}

/// One packet of a frame that fits in one, as the stream library makes it.
#[derive(Clone, Copy)]
pub struct Packet {
    pub frame: u32,
    /// The RTP sequence number.
    pub sequence: u16,
    /// The counter of the IV of a sealed one.
    pub counter: u64,
    /// The frame's spare packet instead of its data: as many as data.
    pub spare: bool,
}

/// The first packet of a stream.
pub const FIRST: Packet = Packet {
    frame: 1,
    sequence: 0,
    counter: 0,
    spare: false,
};

impl Packet {
    /// The datagram that holds the H.264 key frame `picture`, sealed with
    /// `key` or plain.
    pub fn datagram(self, picture: &[u8], packet_size: usize, key: Option<&Aes128Gcm>) -> Vec<u8> {
        let mut shard = vec![0u8; 16 + packet_size];
        shard[0] = 0x90;
        shard[2..4].copy_from_slice(&self.sequence.to_be_bytes());
        let nv = &mut shard[16..32];
        nv[..4].copy_from_slice(&(u32::from(self.sequence) << 8).to_le_bytes());
        nv[4..8].copy_from_slice(&self.frame.to_le_bytes());
        nv[8] = 1 | 2 | 4;
        nv[10] = 0x10;
        // One data packet, this packet's place, one spare packet for it.
        let fec = 1 << 22 | u32::from(self.spare) << 12 | 100 << 4;
        nv[12..16].copy_from_slice(&fec.to_le_bytes());
        let payload = &mut shard[HEADERS..];
        payload[0] = 1;
        payload[1..3].copy_from_slice(&HOST_TENTHS.to_le_bytes());
        payload[3] = 2;
        payload[4..8].copy_from_slice(&((8 + picture.len()) as u32).to_le_bytes());
        payload[8..8 + picture.len()].copy_from_slice(picture);
        let Some(key) = key else {
            return shard;
        };
        let mut iv = [0u8; 12];
        iv[..8].copy_from_slice(&self.counter.to_le_bytes());
        iv[11] = b'V';
        let tag = key
            .encrypt_in_place_detached(&iv.into(), b"", &mut shard)
            .expect("sealed");
        let mut out = iv.to_vec();
        out.extend(self.frame.to_le_bytes());
        out.extend(tag);
        out.extend(shard);
        out
    }
}

/// A host on loopback that offers the ciphers `offered`, and its ticket.
pub struct FakeHost {
    pub ticket: NativeTicket,
    pub video: UdpSocket,
    _audio: UdpSocket,
    /// The RTSP and the video port, which the handshake names.
    ports: [u16; 2],
    requests: mpsc::Receiver<String>,
    /// The type and body of each control message of the client.
    pub messages: mpsc::Receiver<(u16, Vec<u8>)>,
}

impl FakeHost {
    /// `sealed`: what the ticket says of the ciphers; `None` is a host from
    /// before the key.
    pub fn start(offered: u32, sealed: Option<bool>) -> FakeHost {
        FakeHost::answering(offered, sealed, "200 OK")
    }

    /// [`FakeHost::start`] that answers the ANNOUNCE with `status`.
    pub fn answering(offered: u32, sealed: Option<bool>, status: &'static str) -> FakeHost {
        let rtsp = TcpListener::bind("127.0.0.1:0").expect("listener");
        let rtsp_port = rtsp.local_addr().expect("addr").port();
        let mut v: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture");
        v["address"] = "127.0.0.1".into();
        v["rtsp_port"] = rtsp_port.into();
        v.as_object_mut().expect("an object").remove("sealed");
        if let Some(sealed) = sealed {
            v["sealed"] = sealed.into();
        }
        let ticket = ticket::parse(v.to_string().as_bytes()).expect("ticket");
        let key = Aes128Gcm::new(&ticket.keys.key.into());
        let audio = UdpSocket::bind("127.0.0.1:0").expect("socket");
        let video = UdpSocket::bind("127.0.0.1:0").expect("socket");
        let wait = podstage_testkit::wait::LIVENESS;
        video.set_read_timeout(Some(wait)).expect("timeout");
        let port = |s: &UdpSocket| s.local_addr().expect("addr").port();
        let (told, messages) = mpsc::channel();
        let ports = Ports {
            audio: port(&audio),
            video: port(&video),
            control: control(|mut host| async move {
                while let Ok(event) = host.recv().await {
                    if let Event::Receive { packet, .. } = event {
                        let _ = told.send(opened(&key, &packet.into_data()));
                    }
                }
            }),
        };
        let (heard, requests) = mpsc::channel();
        let lines =
            format!("a=x-rl-control:0x5547\na=x-ss-general.encryptionSupported:{offered}\n");
        thread::spawn(move || handshake(rtsp, &lines, ports, heard, status));
        FakeHost {
            ticket,
            video,
            _audio: audio,
            ports: [rtsp_port, ports.video],
            requests,
            messages,
        }
    }

    /// A bitrate below the 15 Mbit/s from which the library asks for its
    /// better sound and names the host's address in its requests.
    pub fn config(&self, options: StreamOptions) -> StreamConfig {
        let options = StreamOptions {
            bitrate_kbps: options.bitrate_kbps.or(Some(11_000)),
            codec: Some(Codec::H264),
            ..options
        };
        StreamConfig::from_ticket_with(&self.ticket, &options, &Codec::ALL)
    }

    pub fn key(&self) -> Aes128Gcm {
        Aes128Gcm::new(&self.ticket.keys.key.into())
    }

    /// Every request of the handshake up to the PLAY, with this host's ports
    /// by name.
    pub fn handshake(&self) -> Vec<String> {
        let mut got: Vec<String> = Vec::new();
        while !got.last().is_some_and(|r| r.starts_with("PLAY")) {
            let wait = podstage_testkit::wait::LIVENESS;
            got.push(self.requests.recv_timeout(wait).expect("a request"));
        }
        let [rtsp, video] = self.ports;
        for r in &mut got {
            *r = r
                .replace(&format!("0.0.0.0:{rtsp} "), "0.0.0.0:RTSP ")
                .replace(&format!("m=video {video} "), "m=video VIDEO ");
        }
        got
    }
}

/// The number the client announced as `name`.
pub fn announced(handshake: &[String], name: &str) -> usize {
    handshake
        .iter()
        .find(|r| r.starts_with("ANNOUNCE"))
        .expect("an ANNOUNCE")
        .lines()
        .find_map(|l| l.strip_prefix("a=")?.strip_prefix(name)?.strip_prefix(':'))
        .unwrap_or_else(|| panic!("no {name}"))
        .trim()
        .parse()
        .expect("a number")
}

/// An H.264 key frame that no decoder has to take.
pub fn picture(of: u8) -> Vec<u8> {
    let mut nals = vec![0, 0, 0, 1, 0x67, 0x42, 0, 0x1f, 0xda];
    nals.extend([0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80]);
    nals.extend([0, 0, 0, 1, 0x65]);
    nals.extend([of; 600]);
    nals
}
