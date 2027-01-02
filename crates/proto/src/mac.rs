//! The hardware address a magic packet is for.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

/// A MAC address of one network card, written `aa:bb:cc:dd:ee:ff`. Zero and
/// group addresses (broadcast is one) do not parse: a magic packet for such
/// an address means no PC, or many.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mac([u8; 6]);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not the MAC address of a network card")]
pub struct NotAMac;

impl Mac {
    pub fn bytes(self) -> [u8; 6] {
        self.0
    }
}

impl FromStr for Mac {
    type Err = NotAMac;

    fn from_str(text: &str) -> Result<Mac, NotAMac> {
        let mut bytes = [0; 6];
        let mut parts = text.split(':');
        for byte in &mut bytes {
            let part = parts.next().ok_or(NotAMac)?;
            if part.len() != 2 || !part.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err(NotAMac);
            }
            *byte = u8::from_str_radix(part, 16).map_err(|_| NotAMac)?;
        }
        let group = bytes[0] & 1 == 1;
        if parts.next().is_some() || group || bytes == [0; 6] {
            return Err(NotAMac);
        }
        Ok(Mac(bytes))
    }
}

impl fmt::Display for Mac {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{g:02x}")
    }
}

impl Serialize for Mac {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// The `deserialize_with` of an optional address: whatever is none reads as
/// absent, so a bad one never costs the object it is in.
pub fn read<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Mac>, D::Error> {
    let value = Value::deserialize(d)?;
    Ok(value.as_str().and_then(|text| text.parse().ok()))
}

#[cfg(test)]
mod tests {
    use podstage_testkit::covers;
    use serde_json::json;

    use super::*;

    #[test]
    fn test_an_address_of_one_card_is_read_and_written() {
        covers!("F-CLT-14");
        let mac: Mac = "02:00:5E:10:00:0f".parse().unwrap();
        assert_eq!(mac.bytes(), [2, 0, 0x5e, 0x10, 0, 0x0f]);
        assert_eq!(json!(mac), "02:00:5e:10:00:0f");
    }

    #[test]
    fn test_anything_but_one_cards_address_is_none() {
        covers!("F-CLT-14");
        #[derive(Deserialize)]
        struct Object {
            #[serde(default, deserialize_with = "read")]
            wake: Option<Mac>,
        }
        for bad in [
            json!(null),
            json!(5),
            json!(["02:00:5e:10:00:0f"]),
            json!(""),
            json!("02:00:5e:10:00"),
            json!("02:00:5e:10:00:0f:01"),
            json!("02:00:5e:10:00:+f"),
            json!("2:0:5e:10:0:f"),
            json!("02-00-5e-10-00-0f"),
            json!("02:00:5e:10:00:0f\n"),
            // Nobody, everybody, a multicast group.
            json!("00:00:00:00:00:00"),
            json!("ff:ff:ff:ff:ff:ff"),
            json!("01:00:5e:10:00:0f"),
        ] {
            let object: Object = serde_json::from_value(json!({ "wake": bad })).unwrap();
            assert_eq!(object.wake, None, "{bad}");
        }
    }
}
