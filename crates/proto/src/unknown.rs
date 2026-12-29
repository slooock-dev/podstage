//! Enum values this build does not know. Every contract enum of the client
//! API has an `Other` variant that keeps the text, and reads it only where
//! a field says so (`deserialize_with = "crate::unknown::read"`): the
//! fields of an answer a client reads. Everywhere else (requests, state and
//! session files) an unknown value refuses the whole document. Without the
//! first a newer service's value fails an older client's whole decode;
//! without the second a request could carry a value no code decides on.

use serde::de::{Deserialize, Deserializer};

/// The most bytes of an unknown value that are kept.
pub const TEXT_MAX: usize = 38;

/// The text of an unknown value, inline so that the enums stay `Copy`; a
/// longer one is cut at a character.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Text {
    len: u8,
    bytes: [u8; TEXT_MAX],
}

impl Text {
    pub fn new(text: &str) -> Text {
        let mut end = text.len().min(TEXT_MAX);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let mut bytes = [0; TEXT_MAX];
        bytes[..end].copy_from_slice(&text.as_bytes()[..end]);
        Text {
            len: end as u8,
            bytes,
        }
    }

    pub fn as_str(&self) -> &str {
        // Cut at a character, so always text.
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }
}

impl std::fmt::Debug for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.as_str(), f)
    }
}

/// An enum with an `Other` variant.
pub trait Value: Sized {
    /// The value of a wire string this build knows.
    fn from_wire(text: &str) -> Option<Self>;
    fn other(text: Text) -> Self;
}

fn value<T: Value>(text: &str) -> T {
    T::from_wire(text).unwrap_or_else(|| T::other(Text::new(text)))
}

/// What [`read`] reads: an enum, an optional one or a list.
pub trait Lenient<'de>: Sized {
    fn lenient<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error>;
}

impl<'de, T: Value> Lenient<'de> for T {
    fn lenient<D: Deserializer<'de>>(d: D) -> Result<T, D::Error> {
        Ok(value(&String::deserialize(d)?))
    }
}

impl<'de, T: Value> Lenient<'de> for Option<T> {
    fn lenient<D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
        Ok(Option::<String>::deserialize(d)?.map(|t| value(&t)))
    }
}

impl<'de, T: Value> Lenient<'de> for Vec<T> {
    fn lenient<D: Deserializer<'de>>(d: D) -> Result<Vec<T>, D::Error> {
        Ok(Vec::<String>::deserialize(d)?
            .iter()
            .map(|t| value(t))
            .collect())
    }
}

impl<'de, T: Value> Lenient<'de> for Option<Vec<T>> {
    fn lenient<D: Deserializer<'de>>(d: D) -> Result<Option<Vec<T>>, D::Error> {
        let texts = Option::<Vec<String>>::deserialize(d)?;
        Ok(texts.map(|v| v.iter().map(|t| value(t)).collect()))
    }
}

/// The `deserialize_with` of a field a client reads.
pub fn read<'de, D: Deserializer<'de>, T: Lenient<'de>>(d: D) -> Result<T, D::Error> {
    T::lenient(d)
}

/// The serde and text half of a contract enum with variants `$variant`
/// written `$s` and an `Other(Text)`.
macro_rules! open_enum_impls {
    ($name:ident { $($variant:ident = $s:literal,)+ }) => {
        impl $name {
            /// The wire string of a known value, `unknown` for another.
            pub const fn as_str(self) -> &'static str {
                match self { $($name::$variant => $s,)+ $name::Other(_) => "unknown" }
            }

            /// The wire string, an unknown value's as it arrived.
            pub fn text(&self) -> &str {
                match self {
                    $name::Other(text) => text.as_str(),
                    known => (*known).as_str(),
                }
            }
        }

        impl $crate::unknown::Value for $name {
            fn from_wire(text: &str) -> Option<$name> {
                match text { $($s => Some($name::$variant),)+ _ => None }
            }

            fn other(text: $crate::unknown::Text) -> $name {
                $name::Other(text)
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S: ::serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.text())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            /// Strict: an unknown value is refused.
            fn deserialize<D: ::serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let text = <String as ::serde::Deserialize>::deserialize(d)?;
                <$name as $crate::unknown::Value>::from_wire(&text).ok_or_else(|| {
                    ::serde::de::Error::unknown_variant(&text, &[$($s,)+])
                })
            }
        }
    };
}
pub(crate) use open_enum_impls;
