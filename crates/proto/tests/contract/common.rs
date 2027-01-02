//! Sample registry type, id helpers, the object a field type leads to, and
//! the samples of the objects `codes.rs` holds (`ApiError`, `ErrorExtra`,
//! `Blocker`).

use std::collections::BTreeMap;
use std::fmt::Debug;

use podstage_proto::api::{Confirm, StartAnswer};
use podstage_proto::codes::{ApiError, Blocker, Code, ErrorExtra};
use podstage_proto::contract::Contract;
use podstage_proto::host::ProbeCause;
use podstage_proto::ids::{DeviceId, GameId, Sid};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

pub struct Sample {
    pub name: &'static str,
    pub full: Value,
    pub minimal: Value,
    /// Reads a JSON value as the sample's type.
    pub decode: fn(&Value) -> Result<(), String>,
}

impl Sample {
    /// Serialises both samples; each must read back into an equal value, or
    /// a field the type writes is one it cannot read.
    pub fn new<T>(name: &'static str, full: T, minimal: T) -> Sample
    where
        T: Serialize + DeserializeOwned + PartialEq + Debug,
    {
        let full_v = serde_json::to_value(&full).unwrap();
        let minimal_v = serde_json::to_value(&minimal).unwrap();
        let back: T = serde_json::from_value(full_v.clone())
            .unwrap_or_else(|e| panic!("{name} full sample does not read back: {e}"));
        assert_eq!(back, full, "{name} full sample");
        let back: T = serde_json::from_value(minimal_v.clone())
            .unwrap_or_else(|e| panic!("{name} minimal sample does not read back: {e}"));
        assert_eq!(back, minimal, "{name} minimal sample");
        Sample {
            name,
            full: full_v,
            minimal: minimal_v,
            decode: |v| {
                serde_json::from_value::<T>(v.clone())
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            },
        }
    }
}

pub fn sid(s: &str) -> Sid {
    Sid::parse(s).unwrap()
}

pub fn gid(s: &str) -> GameId {
    GameId::parse(s).unwrap()
}

pub fn did(s: &str) -> DeviceId {
    DeviceId::parse(s).unwrap()
}

/// The object a field type leads to, through arrays and maps; None for a
/// kind or an enum.
pub fn object_in<'a>(c: &Contract, ty: &'a str) -> Option<&'a str> {
    let mut t = ty;
    while let Some(inner) = t
        .strip_prefix("array<")
        .or_else(|| t.strip_prefix("map<"))
        .and_then(|r| r.strip_suffix('>'))
    {
        t = inner;
    }
    c.objects.contains_key(t).then_some(t)
}

pub fn obj(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

pub fn full_extra() -> ErrorExtra {
    ErrorExtra {
        fields: Some(BTreeMap::from([("name".into(), "already taken".into())])),
        job: Some("j1".into()),
        confirm: Some(vec![Confirm::LibraryRw]),
        sandboxes: Some(vec![sid("stream-a"), sid("stream-b")]),
        autostart_from_name: Some("Demo Racer".into()),
        port: Some(47989),
        proto: Some("udp".into()),
        allow: Some(vec!["GET".into(), "POST".into()]),
        path: Some("/srv/prefixes/example-game".into()),
        container: Some("podstage-runtime".into()),
        in_use_by: Some("steamdeck".into()),
        probe_cause: Some(ProbeCause::GpuDevice.into()),
        probe_detail: Some("Vulkan: vkCreateDevice failed: ERROR_OUT_OF_DEVICE_MEMORY".into()),
        need_bytes: Some(3 << 30),
        free_bytes: Some(1 << 30),
    }
}

pub fn min_extra() -> ErrorExtra {
    ErrorExtra::default()
}

pub fn full_error() -> ApiError {
    ApiError {
        blockers: Some(vec![full_blocker(), min_blocker()]),
        extra: full_extra(),
        ..ApiError::new(Code::Blocked, "the desktop Steam is running")
    }
}

pub fn min_error() -> ApiError {
    ApiError::new(Code::NotFound, "no sandbox 'stream-c'")
}

pub fn full_blocker() -> Blocker {
    Blocker {
        choices: Some(vec!["deck".into(), "1080p60".into()]),
        ..Blocker::new(
            Code::ResolutionNeeded,
            "sandbox 'stream-a' has no fixed resolution",
            vec![StartAnswer::Resolution],
        )
    }
}

/// A host login that waits for its Steam: `sandbox_steam_open` without answers.
pub fn min_blocker() -> Blocker {
    Blocker::new(
        Code::SandboxSteamOpen,
        "sandbox 'stream-a' waits for its host login",
        vec![],
    )
}

pub fn samples(out: &mut Vec<Sample>) {
    out.push(sample!(ApiError, full_error(), min_error()));
    out.push(sample!(ErrorExtra, full_extra(), min_extra()));
    out.push(sample!(Blocker, full_blocker(), min_blocker()));
}
