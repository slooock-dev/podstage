//! The image's bus config in a real `dbus-daemon`: it starts, it starts
//! no program a session names in a service file, and nobody owns
//! `org.freedesktop.systemd1`. The text checks of
//! `dbus.rs` cannot see either: a config the daemon refuses leaves the
//! session without a bus, and the entrypoint only logs it.

use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::process::Child;
use std::time::{Duration, Instant};

use super::*;

const PLANTED: &str = "org.podstage.Planted";
const WAIT: Duration = podstage_testkit::wait::LIVENESS;

/// A daemon this test started; killed when dropped.
struct Daemon {
    child: Child,
    socket: PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `dbus-daemon` on `config` at `socket`, as `start_bus` runs it, with
/// `home` as HOME and `runtime` as XDG_RUNTIME_DIR. Fails with the
/// daemon's own words when it does not come up.
fn daemon(config: &Path, socket: &Path, home: &Path, runtime: &Path) -> Daemon {
    let mut child = Command::new("dbus-daemon")
        .arg(format!("--config-file={}", config.display()))
        .arg(format!("--address=unix:path={}", socket.display()))
        .args(["--nofork", "--nopidfile"])
        .env("HOME", home)
        .env("XDG_RUNTIME_DIR", runtime)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_DATA_DIRS")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("dbus-daemon: the development image has it");
    let start = Instant::now();
    while !socket.exists() {
        if let Some(status) = child.try_wait().expect("daemon status") {
            let mut said = String::new();
            if let Some(mut err) = child.stderr.take() {
                let _ = err.read_to_string(&mut said);
            }
            panic!("dbus-daemon exited with {status}: {said}");
        }
        assert!(start.elapsed() < WAIT, "no bus socket after {WAIT:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    Daemon {
        child,
        socket: socket.to_owned(),
    }
}

fn pad(buf: &mut Vec<u8>, align: usize) {
    while !buf.len().is_multiple_of(align) {
        buf.push(0);
    }
}

fn put_str(buf: &mut Vec<u8>, s: &str) {
    pad(buf, 4);
    buf.extend((s.len() as u32).to_le_bytes());
    buf.extend(s.as_bytes());
    buf.push(0);
}

fn put_sig(buf: &mut Vec<u8>, s: &str) {
    buf.push(s.len() as u8);
    buf.extend(s.as_bytes());
    buf.push(0);
}

/// One header field: code, signature, value.
fn field(buf: &mut Vec<u8>, code: u8, sig: &str, value: &str) {
    pad(buf, 8);
    buf.push(code);
    put_sig(buf, sig);
    if sig == "g" {
        put_sig(buf, value);
    } else {
        put_str(buf, value);
    }
}

/// The smallest client the test needs: EXTERNAL authentication, `Hello`,
/// then calls to the bus itself, little-endian.
struct Bus {
    stream: UnixStream,
    serial: u32,
}

impl Bus {
    fn connect(daemon: &Daemon) -> Bus {
        let mut stream = UnixStream::connect(&daemon.socket).expect("bus socket");
        stream.set_read_timeout(Some(WAIT)).expect("timeout");
        let uid = fs::metadata("/proc/self").expect("/proc/self").uid();
        let hex: String = uid
            .to_string()
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect();
        stream
            .write_all(format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes())
            .expect("auth");
        let mut line = Vec::new();
        while !line.ends_with(b"\r\n") {
            let mut byte = [0u8];
            stream.read_exact(&mut byte).expect("auth answer");
            line.push(byte[0]);
        }
        assert!(
            line.starts_with(b"OK "),
            "{}",
            String::from_utf8_lossy(&line)
        );
        stream.write_all(b"BEGIN\r\n").expect("begin");
        let mut bus = Bus { stream, serial: 0 };
        assert_eq!(bus.call("Hello", None), None, "Hello");
        bus
    }

    /// Calls `member` of `org.freedesktop.DBus`, with a string and a u32
    /// when given; the error name of its reply, None for a return.
    fn call(&mut self, member: &str, args: Option<(&str, u32)>) -> Option<String> {
        self.send(member, args);
        loop {
            let (kind, reply_to, error) = self.message();
            if reply_to == Some(self.serial) {
                return if kind == 3 { error } else { None };
            }
        }
    }

    /// Sends the call of [`Bus::call`] without waiting for its reply.
    fn send(&mut self, member: &str, args: Option<(&str, u32)>) {
        self.serial += 1;
        let mut body = Vec::new();
        if let Some((name, flags)) = args {
            put_str(&mut body, name);
            pad(&mut body, 4);
            body.extend(flags.to_le_bytes());
        }
        let mut m = vec![b'l', 1, 0, 1];
        m.extend((body.len() as u32).to_le_bytes());
        m.extend(self.serial.to_le_bytes());
        m.extend([0u8; 4]);
        field(&mut m, 1, "o", "/org/freedesktop/DBus");
        field(&mut m, 2, "s", "org.freedesktop.DBus");
        field(&mut m, 3, "s", member);
        field(&mut m, 6, "s", "org.freedesktop.DBus");
        if args.is_some() {
            field(&mut m, 8, "g", "su");
        }
        let fields = (m.len() - 16) as u32;
        m[12..16].copy_from_slice(&fields.to_le_bytes());
        pad(&mut m, 8);
        m.extend(body);
        self.stream.write_all(&m).expect("call");
    }

    /// The next message: its type, the serial it replies to, its error
    /// name.
    fn message(&mut self) -> (u8, Option<u32>, Option<String>) {
        let mut fixed = [0u8; 16];
        self.stream.read_exact(&mut fixed).expect("message");
        assert_eq!(fixed[0], b'l', "little-endian replies");
        let word = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let (body, fields) = (word(&fixed[4..8]) as usize, word(&fixed[12..16]) as usize);
        let padded = (16 + fields).div_ceil(8) * 8 - 16;
        let mut rest = vec![0u8; padded + body];
        self.stream.read_exact(&mut rest).expect("message rest");
        let (mut at, mut reply_to, mut error) = (0usize, None, None);
        // Offsets count from the message start, 16 bytes before `rest`.
        let align = |at: usize, n: usize| (16 + at).div_ceil(n) * n - 16;
        while at < fields {
            at = align(at, 8);
            let code = rest[at];
            let sig_len = rest[at + 1] as usize;
            let sig = rest[at + 2];
            at += 3 + sig_len;
            match sig {
                b's' | b'o' => {
                    at = align(at, 4);
                    let len = word(&rest[at..]) as usize;
                    let text = String::from_utf8_lossy(&rest[at + 4..at + 4 + len]).into_owned();
                    if code == 4 {
                        error = Some(text);
                    }
                    at += 4 + len + 1;
                }
                b'g' => at += rest[at] as usize + 2,
                b'u' => {
                    at = align(at, 4);
                    if code == 5 {
                        reply_to = Some(word(&rest[at..]));
                    }
                    at += 4;
                }
                other => panic!("header field type {}", other as char),
            }
        }
        (fixed[1], reply_to, error)
    }
}

/// A session's service file for [`PLANTED`] in both standard session
/// service folders of `home` and `runtime`; its program creates `marker`.
fn plant(dir: &Path, home: &Path, runtime: &Path, marker: &Path) {
    let program = dir.join("planted.sh");
    podstage_testkit::script(&program, format!("#!/bin/sh\n: > '{}'\n", marker.display()));
    for services in [
        home.join(".local/share/dbus-1/services"),
        runtime.join("dbus-1/services"),
    ] {
        fs::create_dir_all(&services).expect("services folder");
        fs::write(
            services.join(format!("{PLANTED}.service")),
            format!(
                "[D-BUS Service]\nName={PLANTED}\nExec={}\n",
                program.display()
            ),
        )
        .expect("service file");
    }
}

/// The image's bus config, as both daemons of the entrypoint read it,
/// starts the bus and answers a call to a planted service's name with
/// ServiceUnknown; its program never runs. The control, the same config
/// with the home folder's service folder added, starts the program: the
/// refusal is the config's, not the client's.
#[test]
fn test_the_daemon_on_the_bus_config_starts_no_planted_service() {
    podstage_testkit::covers!("F-IMG-03");
    let dir = tempfile::tempdir().expect("temp dir");
    let (home, runtime) = (dir.path().join("home"), dir.path().join("runtime"));
    let marker = dir.path().join("started");
    plant(dir.path(), &home, &runtime, &marker);

    let image = daemon(
        &script("session-bus.conf"),
        &dir.path().join("bus"),
        &home,
        &runtime,
    );
    let mut bus = Bus::connect(&image);
    assert_eq!(
        bus.call("StartServiceByName", Some((PLANTED, 0)))
            .as_deref(),
        Some("org.freedesktop.DBus.Error.ServiceUnknown")
    );
    assert!(!marker.exists(), "the planted program ran");
    // The name the stream library asks for the app's environment is
    // nobody's; every other name stays free to own.
    assert_eq!(
        bus.call("RequestName", Some(("org.freedesktop.systemd1", 0)))
            .as_deref(),
        Some("org.freedesktop.DBus.Error.AccessDenied")
    );
    assert_eq!(bus.call("RequestName", Some((PLANTED, 0))), None);

    let text = fs::read_to_string(script("session-bus.conf")).expect("config");
    let services = home.join(".local/share/dbus-1/services");
    let control = dir.path().join("control.conf");
    fs::write(
        &control,
        text.replace(
            "</busconfig>",
            &format!(
                "<servicedir>{}</servicedir>\n</busconfig>",
                services.display()
            ),
        ),
    )
    .expect("control config");
    let activating = daemon(&control, &dir.path().join("control-bus"), &home, &runtime);
    // The reply waits for the daemon to see its child end; the program's
    // file is the proof.
    Bus::connect(&activating).send("StartServiceByName", Some((PLANTED, 0)));
    let start = Instant::now();
    while !marker.exists() {
        assert!(start.elapsed() < WAIT, "the control started nothing");
        std::thread::sleep(Duration::from_millis(20));
    }
}
