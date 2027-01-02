//! The limits: the Rust table against the contract, and the constants the
//! web UI mirrors.

use std::collections::BTreeMap;
use std::path::Path;

use podstage_proto::api;
use podstage_testkit::covers;

use crate::contract;

#[test]
fn test_limits_equal_the_contract() {
    let c = contract();
    let rust: BTreeMap<&str, u64> = api::limits::ALL.iter().copied().collect();
    let file: BTreeMap<&str, u64> = c.limits.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    assert_eq!(rust, file);
    assert_eq!(api::limits::BODY_JSON_BYTES, 1 << 20);
    assert_eq!(api::limits::HEADERS_MAX, 64);
    assert_eq!(api::limits::LEASE_WAIT_S, 120);
}

/// The name lengths the web UI's inputs cap, each `NAME_MAX = <n>` of its
/// module: a mirror that drifts from the contract would let a page send a
/// name the host refuses, or cap one it takes, silently.
#[test]
fn test_the_web_name_limits_mirror_the_contract() {
    covers!("F-WEB-08", "F-WEB-09", "F-WEB-12");
    let web = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/js/manage");
    for (file, limit) in [
        ("util.mjs", api::limits::GAME_NAME_MAX),
        ("sandbox_dialogs.mjs", api::limits::SANDBOX_NAME_MAX),
        ("access.mjs", api::limits::SANDBOX_NAME_MAX),
        ("devices.mjs", api::limits::DEVICE_NAME_MAX),
    ] {
        let text = std::fs::read_to_string(web.join(file)).unwrap();
        let line = text
            .lines()
            .find(|l| l.contains("NAME_MAX = "))
            .unwrap_or_else(|| panic!("{file} declares NAME_MAX"));
        let value = line
            .split("NAME_MAX = ")
            .nth(1)
            .and_then(|v| v.trim_end_matches(';').trim().parse::<u64>().ok());
        assert_eq!(value, Some(limit), "{file}: {line}");
    }
}
