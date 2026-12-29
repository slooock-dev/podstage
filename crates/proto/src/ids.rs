//! Validated identifiers. A value that parsed is safe as a path component.

use std::borrow::Cow;

use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid {kind}: {value:?}")]
pub struct IdError {
    pub kind: &'static str,
    pub value: String,
}

fn err(kind: &'static str, value: &str) -> IdError {
    IdError {
        kind,
        value: value.to_owned(),
    }
}

macro_rules! id_type {
    ($name:ident) => {
        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                Self::parse(&s).map_err(serde::de::Error::custom)
            }
        }
    };
}

/// Sandbox id. `Sid::parse` is for names a user types: `[A-Za-z0-9][A-Za-z0-9_-]*`,
/// at most 64 bytes, a trailing newline refused, `_runtime` and [`Sid::RESERVED`]
/// refused. `Deserialize` is for state files and API objects: it also accepts
/// `_runtime`, which they carry for the runtime session and which must round-trip.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct Sid(Cow<'static, str>);

impl Sid {
    /// Session id of the shared runtime container. `parse` refuses it, so no
    /// sandbox can take the name.
    pub const RUNTIME: Sid = Sid(Cow::Borrowed("_runtime"));

    /// `session` of the head's hello answer (host contract). `parse` and
    /// `Deserialize` refuse it; only that answer reads it, so no sandbox,
    /// state file or API object carries the name.
    pub const HEAD: Sid = Sid(Cow::Borrowed("_head"));

    /// Literal route segments where another route has `{sid}`: a sandbox of
    /// that name would be unreachable, its path routed to the literal.
    pub const RESERVED: &'static [&'static str] = &["adopt-check", "adoptable"];

    pub fn parse(s: &str) -> Result<Self, IdError> {
        let b = s.as_bytes();
        let ok = (1..=crate::api::limits::SANDBOX_NAME_MAX as usize).contains(&b.len())
            && b[0].is_ascii_alphanumeric()
            && b.iter()
                .all(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-')
            && !Self::RESERVED.contains(&s);
        if ok {
            Ok(Sid(Cow::Owned(s.to_owned())))
        } else {
            Err(err("sandbox name", s))
        }
    }
}

impl std::fmt::Display for Sid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Sid {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Sid {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if s == Self::RUNTIME.as_str() {
            return Ok(Self::RUNTIME);
        }
        Self::parse(&s).map_err(serde::de::Error::custom)
    }
}

/// Game id: `[a-z0-9][a-z0-9-]{0,62}`, [`GameId::RESERVED`] refused.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct GameId(String);

impl GameId {
    /// Literal route segments where another route has `{game}`: a game of
    /// that id would be unreachable, its path routed to the literal.
    pub const RESERVED: &'static [&'static str] = &["batch", "leftover", "own-add"];

    pub fn parse(s: &str) -> Result<Self, IdError> {
        let b = s.as_bytes();
        let low = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
        let ok = (1..=63).contains(&b.len())
            && low(b[0])
            && b.iter().all(|c| low(*c) || *c == b'-')
            && !Self::RESERVED.contains(&s);
        if ok {
            Ok(GameId(s.to_owned()))
        } else {
            Err(err("game id", s))
        }
    }
}
id_type!(GameId);

/// Device id: 8 lowercase hex digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct DeviceId(String);

impl DeviceId {
    pub fn parse(s: &str) -> Result<Self, IdError> {
        let ok = s.len() == 8
            && s.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
        if ok {
            Ok(DeviceId(s.to_owned()))
        } else {
            Err(err("device id", s))
        }
    }
}
id_type!(DeviceId);
