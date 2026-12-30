//! The machine's LAN address and the sockets of the stand-ins.

use std::fs;
use std::net::{IpAddr, UdpSocket};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::Path;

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
