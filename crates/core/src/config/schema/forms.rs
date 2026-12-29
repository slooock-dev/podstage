//! The serde forms of config fields whose file form is not their type's.

/// `Option<GameId>` stored as a string, `""` for None.
pub(super) mod optional_game {
    use podstage_proto::GameId;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(id: &Option<GameId>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(id.as_ref().map_or("", GameId::as_str))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<GameId>, D::Error> {
        let id = String::deserialize(d)?;
        if id.is_empty() {
            return Ok(None);
        }
        GameId::parse(&id)
            .map(Some)
            .map_err(serde::de::Error::custom)
    }
}

/// `[experimental]` as a set of enabled keys: a table of bools in the
/// file. A key outside [`EXPERIMENTAL`](crate::config::schema::EXPERIMENTAL) is refused as it is read, with its
/// path, also when its value is `false`.
pub(super) mod flags {
    use std::collections::BTreeSet;
    use std::fmt;

    use serde::de::{DeserializeSeed, MapAccess, Visitor};
    use serde::ser::SerializeMap;
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::config::schema::EXPERIMENTAL;

    pub fn serialize<S: Serializer>(on: &BTreeSet<String>, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(on.len()))?;
        for key in on {
            map.serialize_entry(key, &true)?;
        }
        map.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeSet<String>, D::Error> {
        d.deserialize_map(Table)
    }

    struct Table;

    impl<'de> Visitor<'de> for Table {
        type Value = BTreeSet<String>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a table of experimental features")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut on = BTreeSet::new();
            while let Some(key) = map.next_key_seed(Known)? {
                if map.next_value::<bool>()? {
                    on.insert(key);
                }
            }
            Ok(on)
        }
    }

    /// A key of [`EXPERIMENTAL`](crate::config::schema::EXPERIMENTAL). Refused while the key is read, so the
    /// error's path ends in the key.
    struct Known;

    impl<'de> DeserializeSeed<'de> for Known {
        type Value = String;

        fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<String, D::Error> {
            let key = String::deserialize(d)?;
            if EXPERIMENTAL.iter().any(|e| e.key == key) {
                Ok(key)
            } else {
                Err(serde::de::Error::custom(format!(
                    "unknown experimental feature `{key}`"
                )))
            }
        }
    }
}
