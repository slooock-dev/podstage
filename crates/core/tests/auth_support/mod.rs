//! Shared by the auth tests: a clock that moves only when told, a store
//! over a temp folder, raw views of its files, short forms of the access
//! request calls, a log capture and the check that an error carries no
//! secret.

#![allow(dead_code)]

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use podstage_core::auth::requests::{self, AccessState, AccessTicket};
use podstage_core::auth::{devices, invite};
use podstage_core::config;
use podstage_core::error::Error;
use podstage_core::ops::settings::{self, SettingsPatch, WebPatch};
use podstage_core::paths::Paths;
use podstage_core::run::{Caller, Ctx};
use podstage_core::sys::Clock;
use podstage_proto::Code;
use sha2::{Digest, Sha256};

/// The fake clock's start, in Unix seconds.
pub const T0: u64 = 1_800_000_000;

/// Two peer addresses of access requests.
pub const A: &str = "192.0.2.60";
pub const B: &str = "192.0.2.61";

pub fn ask(w: &World, name: &str, address: &str) -> AccessTicket {
    requests::ask(&w.ctx, name, address).unwrap()
}

pub fn refused(w: &World, name: &str, address: &str) -> Code {
    requests::ask(&w.ctx, name, address).unwrap_err().code
}

pub fn poll(w: &World, t: &AccessTicket) -> AccessState {
    requests::poll(&w.ctx, &t.id, t.poll.as_str()).unwrap()
}

/// The token of an allowed poll; fails on any other answer.
pub fn token(state: AccessState) -> String {
    match state {
        AccessState::Allowed { token } => token.into_string(),
        other => panic!("not allowed: {other:?}"),
    }
}

/// A settings change of `[web] access_requests` alone.
pub fn switch_patch(on: bool) -> SettingsPatch {
    SettingsPatch {
        web: WebPatch {
            access_requests: Some(on),
            ..WebPatch::default()
        },
        ..SettingsPatch::default()
    }
}

/// Sets `[web] access_requests` the way every surface does.
pub fn switch(w: &World, on: bool) {
    let now = settings::patch(&w.ctx, Caller::Local, switch_patch(on)).unwrap();
    assert_eq!(now.web.access_requests, on);
}

/// Wall and monotonic time that move only through [`FakeClock::advance`]
/// and `sleep`, and the wall clock alone through [`FakeClock::set_wall`].
pub struct FakeClock {
    wall: Mutex<SystemTime>,
    mono: Mutex<Instant>,
}

impl FakeClock {
    pub fn advance(&self, d: Duration) {
        *self.wall.lock().unwrap() += d;
        *self.mono.lock().unwrap() += d;
    }

    pub fn set_wall(&self, secs: u64) {
        *self.wall.lock().unwrap() = UNIX_EPOCH + Duration::from_secs(secs);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> SystemTime {
        *self.wall.lock().unwrap()
    }

    fn monotonic(&self) -> Instant {
        *self.mono.lock().unwrap()
    }

    fn sleep(&self, d: Duration) {
        self.advance(d);
    }
}

/// A store under a temp folder with the fake clock at [`T0`].
pub struct World {
    pub dir: tempfile::TempDir,
    pub ctx: Ctx,
    pub clock: Arc<FakeClock>,
}

impl World {
    pub fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(FakeClock {
            wall: Mutex::new(UNIX_EPOCH + Duration::from_secs(T0)),
            mono: Mutex::new(Instant::now()),
        });
        let mut ctx = Ctx::system(Paths::under(dir.path()));
        ctx.clock = clock.clone();
        World { dir, ctx, clock }
    }

    /// Moves both clocks `secs` seconds on.
    pub fn advance(&self, secs: u64) {
        self.clock.advance(Duration::from_secs(secs));
    }

    pub fn web(&self) -> PathBuf {
        self.ctx.paths.state_dir().join("web")
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.web().join(name)
    }

    /// The bytes of a store file; empty when it does not exist.
    pub fn raw(&self, name: &str) -> String {
        fs::read_to_string(self.file(name)).unwrap_or_default()
    }

    pub fn json(&self, name: &str) -> serde_json::Value {
        serde_json::from_str(&self.raw(name)).unwrap()
    }

    pub fn put(&self, name: &str, text: &str) {
        fs::create_dir_all(self.web()).unwrap();
        fs::write(self.file(name), text).unwrap();
    }

    /// `tries` of the live invite.
    pub fn tries(&self) -> u64 {
        self.json("invite.json")["tries"].as_u64().unwrap()
    }

    /// A new device named `name` through an invite: the device and its
    /// token.
    pub fn sign_in(&self, name: &str) -> (devices::Device, String) {
        let inv = invite::create(&self.ctx, None).unwrap();
        let token = invite::redeem(&self.ctx, inv.code.as_str(), name)
            .unwrap()
            .into_string();
        let device = devices::verify(&self.ctx, &token).unwrap().unwrap();
        (device, token)
    }

    /// `e` with this store's temp folder written `<root>` in the detail
    /// and every extra: its random name may hold any two digits, a check
    /// number among them.
    pub fn scrub(&self, e: &Error) -> Error {
        let root = self.dir.path().to_string_lossy().into_owned();
        let extra = serde_json::to_string(&e.extra)
            .unwrap()
            .replace(&root, "<root>");
        let mut out = e.clone();
        out.detail = e.detail.replace(&root, "<root>");
        out.extra = serde_json::from_str(&extra).unwrap();
        out
    }

    pub fn set_access_requests(&self, on: bool) {
        config::update(&self.ctx, |c| {
            c.web.access_requests = on;
            Ok(())
        })
        .unwrap();
    }
}

/// An invite code of the right shape that is not `code`.
pub fn other_code(code: &str) -> String {
    let first = if code.starts_with('A') { 'B' } else { 'A' };
    format!("{first}{}", &code[1..])
}

/// The SHA-256 of `secret` as lowercase hex, as the store holds it.
pub fn sha256_hex(secret: &str) -> String {
    Sha256::digest(secret.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Everything an error shows: code, detail and extras.
pub fn shown(e: &Error) -> String {
    format!("{e} {e:?} {}", serde_json::Value::Object(e.extra.clone()))
}

/// Fails when the error or any captured log line names one of `secrets`.
/// An empty secret is skipped.
pub fn assert_no_secret(e: &Error, secrets: &[&str]) {
    let text = shown(e);
    for s in secrets.iter().filter(|s| !s.is_empty()) {
        assert!(!text.contains(s), "{s:?} in {text}");
    }
    assert_no_secret_logged(secrets);
}

pub fn assert_no_secret_logged(secrets: &[&str]) {
    for line in log_lines() {
        for s in secrets.iter().filter(|s| !s.is_empty()) {
            assert!(!line.contains(s), "{s:?} logged: {line}");
        }
    }
}

/// The numbers an error shows on their own in its detail and extras.
/// Read them from a [`World::scrub`]bed error: the temp folder's random
/// name may hold any two digits.
fn numbers(e: &Error) -> Vec<String> {
    format!(
        "{} {}",
        e.detail,
        serde_json::Value::Object(e.extra.clone())
    )
    .split(|c: char| !c.is_ascii_digit())
    .filter(|n| !n.is_empty())
    .map(str::to_owned)
    .collect()
}

/// Fails when error `a` shows `check` as a number of its own and `b`, the
/// same refusal from a run whose ticket drew `other`, shows `other`: a
/// number that follows the ticket. A fixed number of a detail (the 40 of
/// the name rule) stays the same in both runs and never fails; a leaked
/// check number fails every run. Both errors come scrubbed of their
/// store's temp folder ([`World::scrub`]).
pub fn assert_no_check(a: &Error, check: u8, b: &Error, other: u8) {
    assert_ne!(check, other, "two runs need two check numbers");
    assert_eq!(a.code, b.code, "{a:?} against {b:?}");
    let shows = |e: &Error, n: u8| numbers(e).contains(&n.to_string());
    assert!(
        !(shows(a, check) && shows(b, other)),
        "check number in {:?} and {:?}",
        a.detail,
        b.detail
    );
}

/// Every line logged in this test process.
pub fn log_lines() -> Vec<String> {
    podstage_testkit::logs::capture();
    podstage_testkit::logs::lines()
}

/// Keeps every line logged from here on.
pub fn capture_logs() {
    podstage_testkit::logs::capture();
}
