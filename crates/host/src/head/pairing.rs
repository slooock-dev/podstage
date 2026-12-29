//! `pair.pin` and `pair.pending`: the PIN reaches a Moonlight pairing only
//! through `head.sock` (the stream library's PIN page is off) and only the
//! request it names, and the paired certificate goes back to the service,
//! which stores it and sends `devices.set`. The head keeps nothing.

use std::time::{Duration, UNIX_EPOCH};

use moonshine::clients::{ClientManager, PairingRequest, PinError, is_valid_pin};
use podstage_proto::host::{ErrorAnswer, HostCode, PairDone, Pending, PendingAnswer};

use super::link::to_line;

/// How long a pairing may take from the PIN to the client's last step.
/// Moonlight runs the steps back to back; the caller waits longer
/// (60 s), so it reads the head's answer, never its own timeout.
const HANDSHAKE_WAIT: Duration = Duration::from_secs(30);

/// A paired certificate larger than this is refused: the answer line
/// would not fit the contract's line limit, and no Moonlight sends one.
const MAX_CERT_BYTES: usize = 16 * 1024;

/// Characters of the name a client gave that the head passes on.
const MAX_NAME_CHARS: usize = 64;

/// Hands `pin` to the pairing `request` (its [`Pending::request`]) and
/// answers the line for request `id` once the handshake ended. No other
/// request gets it, also when it is the only one waiting: it may be a
/// device that raced the user's, and nothing would show it.
pub async fn pin(clients: &ClientManager, id: u64, request: &str, pin: &str) -> String {
    if !is_valid_pin(pin) {
        return refuse(id, HostCode::BadRequest, "the PIN is four digits");
    }
    match clients.pair_with_pin(request, pin, HANDSHAKE_WAIT).await {
        Ok(paired) if paired.pem.len() > MAX_CERT_BYTES => refuse(
            id,
            HostCode::PairFailed,
            "the client certificate is larger than 16 KiB",
        ),
        Ok(paired) => to_line(&PairDone::new(
            id,
            paired.pem,
            paired.fingerprint,
            name(&paired.name),
        )),
        Err(PinError::NoPending) => {
            refuse(id, HostCode::NoPending, "This pairing request is gone.")
        }
        Err(PinError::Failed(why)) => refuse(id, HostCode::PairFailed, &why),
    }
}

/// The pairings that wait for a PIN.
pub fn pending(clients: &ClientManager, id: u64) -> PendingAnswer {
    let pending = clients
        .pairing_requests()
        .into_iter()
        .filter_map(listed)
        .collect();
    PendingAnswer::new(id, pending)
}

/// A waiting request as `pair.pending` lists it: the stream library's id
/// for it, the name it gave and the address its `getservercert` came from,
/// an IPv4-mapped one as IPv4. Without an address it is not listed: the
/// address is what tells the user's device from another, and none is made
/// up.
fn listed(request: PairingRequest) -> Option<Pending> {
    Some(Pending {
        address: request.address?.to_canonical(),
        request: request.request,
        name: name(&request.name),
        since: request
            .since
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
    })
}

/// The name a client gave, as the user sees it: printable characters only,
/// at most 64. The client chooses it freely.
fn name(given: &str) -> String {
    given
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn refuse(id: u64, code: HostCode, text: &str) -> String {
    to_line(&ErrorAnswer::new(id, code, text))
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;

    use super::*;

    #[test]
    fn a_request_is_listed_with_its_id_and_the_address_it_came_from() {
        podstage_testkit::covers!("F-HST-03");
        let request = |address: Option<IpAddr>| PairingRequest {
            id: "0123456789ABCDEF".to_owned(),
            request: "r1".to_owned(),
            since: UNIX_EPOCH + Duration::from_secs(1_800_000_000),
            name: "steam\u{7}deck".to_owned(),
            address,
        };
        let shown = |address: &str| {
            listed(request(Some(address.parse().unwrap()))).map(|p| p.address.to_string())
        };
        assert_eq!(
            listed(request(Some("192.168.1.50".parse().unwrap()))),
            Some(Pending {
                request: "r1".to_owned(),
                name: "steamdeck".to_owned(),
                address: "192.168.1.50".parse().unwrap(),
                since: 1_800_000_000,
            })
        );
        assert_eq!(
            shown("::ffff:192.168.1.50").as_deref(),
            Some("192.168.1.50")
        );
        assert_eq!(shown("fd00::50").as_deref(), Some("fd00::50"));
        assert_eq!(listed(request(None)), None);
    }

    #[test]
    fn a_client_name_keeps_printable_characters_only() {
        podstage_testkit::covers!("F-HST-03");
        assert_eq!(name("steam\u{7}deck\n"), "steamdeck");
        assert_eq!(name(&"t".repeat(100)).len(), MAX_NAME_CHARS);
        assert_eq!(name("  tablet "), "tablet");
    }
}
