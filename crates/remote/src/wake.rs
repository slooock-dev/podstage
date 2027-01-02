//! Waking a PC that sleeps (F-CLT-14): the magic packet and the way it goes.
//! [`crate::screens`] decides when one is sent, always after a press.

use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};

use podstage_core::sys;
use podstage_proto::Mac;

/// Everybody on the network, at the discard port: a network card looks for
/// the packet whatever its port is.
const TO: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::BROADCAST, 9);

/// The magic packet: six bytes `ff`, then the address 16 times.
pub fn packet(mac: Mac) -> [u8; 102] {
    let mut packet = [0xff; 102];
    packet[6..].as_chunks_mut().0.fill(mac.bytes());
    packet
}

/// Sends one magic packet for `mac` into each network this device is in. A
/// broadcast leaves by the interface its sender's address belongs to, so one
/// without that would reach only the network of the default route, which is
/// not the PC's while a VPN has it. A network that fails is skipped: the
/// wait for the PC tells how it went.
pub fn send(mac: Mac) {
    let own = match sys::interface_ipv4() {
        Ok(own) => own,
        Err(e) => return log::warn!("no magic packet, the networks do not list: {e}"),
    };
    for (_, from) in own {
        if let Err(e) = send_from(from, TO, mac) {
            log::info!("no magic packet from {from}: {e}");
        }
    }
}

fn send_from(from: Ipv4Addr, to: SocketAddrV4, mac: Mac) -> io::Result<()> {
    let socket = UdpSocket::bind((from, 0))?;
    socket.set_broadcast(true)?;
    socket.send_to(&packet(mac), to).map(drop)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use podstage_testkit::covers;

    use super::*;

    const MAC: [u8; 6] = [0x02, 0x00, 0x5e, 0x10, 0x00, 0x0f];

    fn mac() -> Mac {
        "02:00:5e:10:00:0f".parse().unwrap()
    }

    #[test]
    fn test_a_magic_packet_is_six_ff_and_the_address_16_times() {
        covers!("F-CLT-14");
        let packet = packet(mac());
        assert_eq!(packet[..6], [0xff; 6]);
        assert_eq!(packet[6..], MAC.repeat(16));
    }

    #[test]
    fn test_the_packet_is_one_datagram() {
        covers!("F-CLT-14");
        let pc = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        pc.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let std::net::SocketAddr::V4(to) = pc.local_addr().unwrap() else {
            panic!("an IPv4 address");
        };
        send_from(Ipv4Addr::LOCALHOST, to, mac()).unwrap();
        let mut got = [0; 200];
        let (len, _) = pc.recv_from(&mut got).unwrap();
        assert_eq!(got[..len], packet(mac()));
    }
}
