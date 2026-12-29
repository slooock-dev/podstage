//! Peer-to-peer D-Bus for the tests: two ends of one socket pair, no bus
//! daemon, nothing of the machine's. Both ends live in the test process.

use std::os::unix::net::UnixStream;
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
