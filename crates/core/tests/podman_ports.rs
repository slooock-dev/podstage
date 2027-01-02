//! What the port probe of a start makes of outgoing connections. Real
//! sockets on ports the kernel hands out; the waits by a test table.

use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use podstage_core::podman::ports::{self, Port, Proto};
use podstage_core::sys::{Procs, SystemProcs};
use podstage_proto::Code;
use podstage_testkit::{FakeProcs, Lines, covers};

/// Any program's outgoing connection may have a stream port for a while:
/// nobody listens there, so the start waits for its end.
#[test]
fn test_probe_tells_an_outgoing_connection_from_a_listener() {
    covers!("R-RUN-11");
    let procs = SystemProcs::new();
    let udp = |port| Port {
        proto: Proto::Udp,
        port,
    };
    let tcp = |port| Port {
        proto: Proto::Tcp,
        port,
    };
    let listens = UdpSocket::bind("0.0.0.0:0").unwrap();
    let asks = UdpSocket::bind("0.0.0.0:0").unwrap();
    asks.connect(("127.0.0.1", 9)).unwrap();
    let asks6 = UdpSocket::bind("[::1]:0").unwrap();
    asks6.connect(("::1", 9)).unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(server.local_addr().unwrap()).unwrap();
    let (served, _) = server.accept().unwrap();
    let left = client.local_addr().unwrap().port();
    // The side that closes first keeps the port in TIME_WAIT.
    drop(client);
    drop(served);
    // One that is open may last for hours.
    let open = TcpStream::connect(server.local_addr().unwrap()).unwrap();

    for (port, outgoing) in [
        (udp(listens.local_addr().unwrap().port()), false),
        (udp(asks.local_addr().unwrap().port()), true),
        (udp(asks6.local_addr().unwrap().port()), true),
        // Its connection is there too, and the listener counts.
        (tcp(server.local_addr().unwrap().port()), false),
        (tcp(left), true),
        (tcp(open.local_addr().unwrap().port()), false),
    ] {
        assert!(procs.port_held(port).unwrap(), "{port:?}");
        assert_eq!(procs.port_outgoing(port), outgoing, "{port:?}");
    }
    // Of the other protocol, and on a port nothing is on.
    assert!(!procs.port_outgoing(tcp(asks.local_addr().unwrap().port())));
    let free = listens.local_addr().unwrap().port();
    drop(listens);
    assert!(!procs.port_outgoing(udp(free)));
}

#[test]
fn test_a_start_waits_longer_for_outgoing_connections_only() {
    covers!("R-RUN-11");
    let port = |port| Port {
        proto: Proto::Udp,
        port,
    };
    let (asks, listens) = (port(47998), port(47999));
    let wait = Duration::from_millis(200);
    let long = Duration::from_secs(20);

    let procs = Arc::new(FakeProcs::new());
    procs.connect_from(asks);
    let ends = Arc::clone(&procs);
    let connection = thread::spawn(move || {
        thread::sleep(Duration::from_millis(900));
        ends.release_port(asks);
    });
    let lines = Lines::default();
    ports::probe_start(&*procs, &[asks, listens], wait, long, &lines).unwrap();
    connection.join().unwrap();
    assert_eq!(lines.take().len(), 1);

    // One that never ends is refused after the longer wait, with its port.
    procs.connect_from(asks);
    let e = ports::probe_start(&*procs, &[asks], wait, wait, &lines).unwrap_err();
    assert_eq!((e.code, &e.extra["port"]), (Code::PortBusy, &47998.into()));
    assert_eq!(lines.take().len(), 1);

    // Somebody listens on another stream port: that does not end.
    procs.hold_port(listens);
    let started = Instant::now();
    let e = ports::probe_start(&*procs, &[asks, listens], wait, long, &lines).unwrap_err();
    assert_eq!(e.code, Code::PortBusy);
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(lines.take(), Vec::<String>::new());
}
