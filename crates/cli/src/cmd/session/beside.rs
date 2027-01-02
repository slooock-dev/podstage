//! The device beside the one that plays, in `session status`.

use podstage_proto::api::SessionGuest;
use podstage_proto::host::Sends;

/// Its line; one the register does not know has no name.
pub(super) fn line(guest: &SessionGuest) -> String {
    let name = guest.device.as_deref().unwrap_or("an unnamed device");
    let does = match guest.sends.known() {
        Some(Sends::Pads) => "plays along",
        _ => "watches",
    };
    format!("second device: {name} {does}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use podstage_testkit::covers;

    #[test]
    fn test_status_names_the_second_device() {
        covers!("F-BSD-03");
        let guest = |device: Option<&str>, sends: Sends| SessionGuest {
            device: device.map(str::to_owned),
            sends: sends.into(),
        };
        let watches = guest(Some("phone"), Sends::Watch);
        assert_eq!(line(&watches), "second device: phone watches");
        let plays = guest(Some("phone"), Sends::Pads);
        assert_eq!(line(&plays), "second device: phone plays along");
        let unknown = guest(None, Sends::Watch);
        assert_eq!(line(&unknown), "second device: an unnamed device watches");
    }
}
