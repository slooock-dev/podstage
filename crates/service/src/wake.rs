//! How a signed-in device wakes this host once it sleeps (F-SVC-08): the MAC
//! address of the network card its connection came in on, for a magic
//! packet, and only from a card that is armed for it.
//!
//! Armed is what the kernel says in `device/power/wakeup` of the interface.
//! The driver of a wired PCI card sets it with the wake-on-LAN setting
//! (`ethtool -s <if> wol g`, NetworkManager's `wake-on-lan`), that of a
//! wireless one with a wake-on-WLAN setting (`iw`, `wake-on-wlan`). It does
//! not say which packet wakes: reading that takes root. An interface without
//! the file is not armed: a bridge, a bond, a VPN, a container's interface,
//! and a USB adapter, whose file belongs to the USB device above it.

use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use podstage_core::sys;
use podstage_proto::Mac;

/// The MAC address that wakes the host, by the address of the host a
/// connection arrived on.
pub type WakeLookup = Arc<dyn Fn(IpAddr) -> Option<Mac> + Send + Sync>;

/// The lookup over the interfaces in `net` (`/sys/class/net`). Loopback and an
/// address more than one interface holds have none.
pub fn armed_card(net: PathBuf) -> WakeLookup {
    Arc::new(move |address| {
        let name = match sys::interface_of(address) {
            Ok(name) => name?,
            Err(e) => {
                log::debug!("the network interfaces do not list: {e}");
                return None;
            }
        };
        armed(&net.join(name))
    })
}

/// The MAC address of `interface` (its folder) if it is armed.
fn armed(interface: &Path) -> Option<Mac> {
    let read = |file: &str| fs::read_to_string(interface.join(file)).ok();
    if read("device/power/wakeup")?.trim_end() != "enabled" {
        return None;
    }
    read("address")?.trim_end().parse().ok()
}

#[cfg(test)]
mod tests {
    use podstage_testkit::covers;

    use super::*;

    #[test]
    fn test_only_an_armed_card_has_an_address() {
        covers!("F-SVC-08");
        let dir = tempfile::tempdir().unwrap();
        let card = |name: &str, address: &str, wakeup: Option<&str>| {
            let card = dir.path().join(name);
            fs::create_dir_all(&card).unwrap();
            fs::write(card.join("address"), format!("{address}\n")).unwrap();
            if let Some(wakeup) = wakeup {
                fs::create_dir_all(card.join("device/power")).unwrap();
                fs::write(card.join("device/power/wakeup"), wakeup).unwrap();
            }
            armed(&card)
        };
        let mac = "02:00:5e:10:00:0f";
        assert_eq!(card("lan0", mac, Some("enabled\n")), mac.parse().ok());
        // Off, and a card that cannot wake its host.
        assert_eq!(card("lan1", mac, Some("disabled\n")), None);
        assert_eq!(card("lan2", mac, Some("\n")), None);
        // A bridge has no card of its own.
        assert_eq!(card("br0", mac, None), None);
        for bad in ["00:00:00:00:00:00", "80:00:02:08:fe:80:00:00:00:00", ""] {
            assert_eq!(card("other", bad, Some("enabled\n")), None, "{bad}");
        }
        assert_eq!(armed(&dir.path().join("gone")), None);
    }

    #[test]
    fn test_loopback_wakes_nobody() {
        covers!("F-SVC-08");
        let dir = tempfile::tempdir().unwrap();
        let lo = dir.path().join("lo");
        fs::create_dir_all(lo.join("device/power")).unwrap();
        fs::write(lo.join("device/power/wakeup"), "enabled\n").unwrap();
        fs::write(lo.join("address"), "02:00:5e:10:00:0f\n").unwrap();
        let lookup = armed_card(dir.path().to_owned());
        assert_eq!(lookup(IpAddr::from([127, 0, 0, 1])), None);
        assert_eq!(lookup(IpAddr::from([192, 0, 2, 7])), None);
    }
}
