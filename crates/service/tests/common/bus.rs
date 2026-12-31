//! D-Bus for the tests, nothing of the machine's: two ends of one socket
//! pair in the test process, or a private `dbus-daemon` for what needs a
//! bus (names and their owners).

use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use zbus::connection::Builder;
use zbus::{Connection, Guid};

/// How long a test waits for anything on a bus.
pub const WAIT: Duration = podstage_testkit::wait::LIVENESS;

/// How long a call to a peer that never answers waits: a peer with no
/// objects answers nothing, as a missing daemon does.
pub const CALL: Duration = Duration::from_millis(300);

/// The unique name of the first end: its replies and signals carry it as
/// their sender, as a peer on a bus would.
pub const PEER: &str = ":1.7";

/// Two connected ends. `serve` adds the objects the first end answers
/// with; the second end is the service under test's.
pub async fn pair(
    serve: impl FnOnce(Builder<'static>) -> Builder<'static>,
) -> (Connection, Connection) {
    let (a, b) = UnixStream::pair().expect("socket pair");
    // A test's way to give the end the sender a bus would give it.
    #[allow(deprecated)]
    let first = Builder::unix_stream(a)
        .server(Guid::generate())
        .p2p()
        .unique_name(PEER);
    let server = serve(first);
    let client = Builder::unix_stream(b).p2p().method_timeout(CALL);
    let (server, client) =
        tokio::time::timeout(WAIT, async { tokio::join!(server.build(), client.build()) })
            .await
            .expect("handshake in time");
    (server.expect("server end"), client.expect("client end"))
}

const DBUS_DAEMON: &str = "/usr/bin/dbus-daemon";

/// A `dbus-daemon` on a socket in `dir`; its address.
pub fn daemon(dir: &Path) -> (Child, String) {
    assert!(
        Path::new(DBUS_DAEMON).exists(),
        "{DBUS_DAEMON} is missing: the bus tests need it"
    );
    let mut child = Command::new(DBUS_DAEMON)
        .args(["--session", "--nofork", "--print-address=1", "--nopidfile"])
        .arg(format!("--address=unix:path={}", dir.join("bus").display()))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start dbus-daemon");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .expect("read the bus address");
    (child, line.trim().to_owned())
}
