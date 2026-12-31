//! The machine's LAN address and the sockets of the stand-ins.

use std::fs;
use std::net::{IpAddr, Ipv4Addr, TcpListener, UdpSocket};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::atomic::{AtomicU16, Ordering};

/// An address of this machine that is not loopback, if it has one. Under
/// `PODSTAGE_REQUIRE_LAN` (the gate's container has a LAN address) a
/// machine without one fails the test instead of letting a case that needs
/// one pass without an assertion.
pub fn lan_ip() -> Option<IpAddr> {
    let found = (|| {
        let probe = UdpSocket::bind("0.0.0.0:0").ok()?;
        probe.connect("192.0.2.1:9").ok()?;
        let ip = probe.local_addr().ok()?.ip();
        (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
    })();
    if found.is_none() && std::env::var_os("PODSTAGE_REQUIRE_LAN").is_some() {
        crate::fail("no LAN address, and PODSTAGE_REQUIRE_LAN is set");
    }
    found
}

/// Binds `path` with mode 0600, non-blocking; a socket left there by a
/// stand-in that died is removed first.
pub(crate) fn bind(path: &Path) -> Result<UnixListener, String> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket()) {
        let _ = fs::remove_file(path);
    }
    let listener = UnixListener::bind(path).map_err(|e| format!("bind {}: {e}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .and_then(|()| listener.set_nonblocking(true))
        .map_err(|e| format!("set up {}: {e}", path.display()))?;
    Ok(listener)
}

/// The ports [`free_port`] hands out: below the kernel's ephemeral range
/// (from 32768 on) and below the pairs of the head's tests (from 20000 on).
const FREE_FROM: u16 = 12_000;
const FREE_COUNT: u16 = 8_000;

static DRAWN: AtomicU16 = AtomicU16::new(0);

/// A TCP port for a program that binds it later: the next free one of a
/// counter that starts elsewhere in each process. A port the kernel picks
/// (`:0`) does not do: once let go, another test's listener or connection
/// may get it, and the program ends with a port in use.
pub fn free_port() -> u16 {
    let start = (std::process::id() % 800) as u16 * 10;
    loop {
        let drawn = DRAWN.fetch_add(1, Ordering::Relaxed);
        assert!(drawn < FREE_COUNT, "no free port below the ephemeral range");
        let port = FREE_FROM + (start + drawn) % FREE_COUNT;
        if TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).is_ok() {
            return port;
        }
    }
}
