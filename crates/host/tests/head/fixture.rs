//! A head running in the test's process: identity, caps file and socket in
//! a temporary directory, its own tokio runtime, a port pair of its own.

use std::fs;
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};

use podstage_host::head::{Head, Options};
use podstage_host::identity;

use super::moonlight::Moonlight;

pub const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// One identity and three client certificates per test binary, shared by
/// every test: each RSA key takes a moment to generate.
fn keys() -> &'static [(String, String); 4] {
    static KEYS: OnceLock<[(String, String); 4]> = OnceLock::new();
    KEYS.get_or_init(|| {
        let make = || identity::generate("podstage").unwrap();
        [make(), make(), make(), make()]
    })
}

pub fn steamdeck() -> Moonlight {
    Moonlight::new("steamdeck", &keys()[1])
}

pub fn tablet() -> Moonlight {
    Moonlight::new("tablet", &keys()[2])
}

/// A certificate no device of the register has.
pub fn stranger() -> Moonlight {
    Moonlight::new("tablet", &keys()[3])
}

/// Writes the shared identity into `dir`, as `identity new` lays it out.
pub fn write_identity(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    let (cert, key) = &keys()[0];
    fs::write(dir.join(identity::CERT), cert).unwrap();
    fs::write(dir.join(identity::KEY), key).unwrap();
    fs::write(dir.join(identity::UNIQUE_ID), "0A1B2C3D4E5F6071\n").unwrap();
}

pub fn identity_cert_pem() -> &'static str {
    &keys()[0].0
}

pub struct Fixture {
    pub dir: tempfile::TempDir,
    pub port_base: u16,
}

impl Fixture {
    pub fn new() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        write_identity(&dir.path().join("identity"));
        fs::write(
            dir.path().join("caps.json"),
            r#"{"codecs":257,"hdr":false,"pyrowave":false}"#,
        )
        .unwrap();
        Fixture {
            dir,
            port_base: free_port_pair(),
        }
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.path().join("head.sock")
    }

    pub fn options(&self) -> Options {
        Options {
            identity: self.dir.path().join("identity"),
            socket: self.socket(),
            port_base: self.port_base,
            name: "podstage".to_owned(),
            caps: self.dir.path().join("caps.json"),
        }
    }
}

/// A head on its own multi-thread runtime, stopped on drop.
pub struct TestHead {
    pub fixture: Fixture,
    pub rt: tokio::runtime::Runtime,
    head: Option<Head>,
}

impl TestHead {
    pub fn start() -> TestHead {
        TestHead::start_on(Fixture::new()).unwrap()
    }

    /// A head on `fixture`, once both of its ports answer. An error when
    /// the head ended first or right after: a port another program holds
    /// fails the head's bind a moment after the start, and the answers
    /// came from that program then.
    pub fn start_on(fixture: Fixture) -> Result<TestHead, String> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let head = rt.block_on(Head::start(fixture.options()))?;
        let t = TestHead {
            fixture,
            rt,
            head: Some(head),
        };
        t.wait_listening(t.http_port())?;
        t.wait_listening(t.https_port())?;
        t.not_stopped("after both ports answered")?;
        Ok(t)
    }

    pub fn http_port(&self) -> u16 {
        self.fixture.port_base
    }

    pub fn https_port(&self) -> u16 {
        self.fixture.port_base - 5
    }

    pub fn socket(&self) -> PathBuf {
        self.fixture.socket()
    }

    /// Waits until `port` answers. A head whose port does not bind ends
    /// through `Head::stopped`; a connect alone would reach whatever else
    /// listens there, and the test would talk to a foreign head.
    fn wait_listening(&self, port: u16) -> Result<(), String> {
        let until = podstage_testkit::wait::deadline();
        loop {
            self.not_stopped(&format!("before it listened on {port}"))?;
            if TcpStream::connect((LOOPBACK, port)).is_ok() {
                return Ok(());
            }
            if Instant::now() > until {
                return Err(format!("the head does not listen on {port}"));
            }
        }
    }

    /// An error when the head ends within 20 ms.
    fn not_stopped(&self, when: &str) -> Result<(), String> {
        let Some(head) = &self.head else {
            return Ok(());
        };
        let ended = self.rt.block_on(async {
            tokio::time::timeout(Duration::from_millis(20), head.stopped()).await
        });
        match ended {
            Ok(reason) => Err(format!("the head stopped {when}: {reason:?}")),
            Err(_) => Ok(()),
        }
    }
}

impl Drop for TestHead {
    fn drop(&mut self) {
        if let Some(head) = self.head.take() {
            self.rt.block_on(head.stop());
        }
    }
}

/// The HTTPS port of the first pair. The pairs lie below the kernel's
/// ephemeral range (32768 to 60999), from which every `bind(:0)` of a
/// sibling test, a fixture server and Chromium draws: none of those takes
/// a head port between the pick and the head's bind.
const PAIRS_FROM: u16 = 20000;
/// The highest HTTPS port a pair may take.
const PAIRS_UNTIL: u16 = 32000;
/// A head takes `p - 5` and `p`; pairs lie 10 apart.
const PAIR_STEP: u16 = 10;

static NEXT_PAIR: AtomicU16 = AtomicU16::new(PAIRS_FROM);

/// A port `p` with `p` and `p - 5` free on every address, the next pair of
/// a counter of this process: two tests never draw the same pair. A pair
/// that does not bind (another program holds a port of it) is skipped.
pub fn free_port_pair() -> u16 {
    let free = |port: u16| TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).is_ok();
    loop {
        let https = NEXT_PAIR.fetch_add(PAIR_STEP, Ordering::Relaxed);
        assert!(
            https <= PAIRS_UNTIL,
            "no free port pair below the ephemeral range"
        );
        let port = https + 5;
        if free(https) && free(port) {
            return port;
        }
    }
}

/// An address of this machine that is not loopback, if it has one. The
/// gate's container has one: there the case fails instead of passing
/// without an assertion.
pub fn lan_ip() -> Option<IpAddr> {
    let found = (|| {
        let probe = UdpSocket::bind("0.0.0.0:0").ok()?;
        probe.connect("192.0.2.1:9").ok()?;
        let ip = probe.local_addr().ok()?.ip();
        (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
    })();
    if found.is_none() && std::env::var_os("PODSTAGE_REQUIRE_LAN").is_some() {
        panic!("no LAN address, and PODSTAGE_REQUIRE_LAN is set");
    }
    found
}
