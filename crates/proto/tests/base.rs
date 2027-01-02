use std::collections::BTreeSet;

use podstage_proto::codes::{ApiError, Code, ErrorExtra, ExtraMisfit, MisfitKind};
use podstage_proto::contract::{Contract, check_object};
use podstage_proto::host::ProbeCause;
use podstage_proto::ids::{DeviceId, GameId, Sid};
use podstage_testkit::covers;
use serde_json::{Value, json};

#[test]
fn test_every_code_round_trips_as_its_string() {
    covers!("F-SES-06", "F-SES-07", "R-GAM-01");
    let mut seen = std::collections::HashSet::new();
    for code in Code::ALL {
        let s = code.as_str();
        assert!(seen.insert(s), "duplicate string {s}");
        assert!(
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b == b'_' || b.is_ascii_digit()),
            "{s}"
        );
        let json = serde_json::to_string(code).unwrap();
        assert_eq!(json, format!("\"{s}\""));
        let back: Code = serde_json::from_str(&json).unwrap();
        assert_eq!(back, *code);
        assert_eq!(Code::from_str_code(s), Some(*code));
    }
    assert!(serde_json::from_str::<Code>("\"seat_rule\"").is_err());
    assert_eq!(Code::from_str_code("nope"), None);
    for new in [
        "max_sessions",
        "library_rw_exclusive",
        "same_account",
        "shared_rw_path",
        "no_answer",
        "gpu_unknown",
        "target_exists",
    ] {
        assert!(seen.contains(new), "{new}");
    }
}

#[test]
fn test_unknown_code_decodes_as_unknown() {
    covers!("F-QLT-04");
    let body = json!({
        "code": "blocked",
        "detail": "d",
        "blockers": [{"code": "zz_new_gate", "detail": "d", "answers": ["zz_new_answer"]}],
    });
    let error: ApiError = serde_json::from_value(body.clone()).unwrap();
    let blocker = &error.blockers.as_ref().unwrap()[0];
    assert_eq!(blocker.code.as_str(), "unknown");
    assert_eq!(blocker.code.text(), "zz_new_gate");
    assert_eq!(blocker.answers[0].text(), "zz_new_answer");
    assert!(blocker.has_unknown() && !Code::ALL.contains(&blocker.code));
    assert_eq!(serde_json::to_value(&error).unwrap(), body);
    let new: ApiError = serde_json::from_value(json!({"code": "zz_new", "detail": "d"})).unwrap();
    assert_eq!(new.to_string(), "zz_new: d");
    assert!(new.code.extras().is_empty());
    // Only an answer's field is lenient.
    assert!(serde_json::from_str::<Code>("\"zz_new\"").is_err());
    // A long value is cut at a character, never split.
    let long = format!("{}\u{e4}", "x".repeat(37));
    let cut: ApiError = serde_json::from_value(json!({"code": long, "detail": ""})).unwrap();
    assert_eq!(cut.code.text(), "x".repeat(37));
}

#[test]
fn test_status_table() {
    covers!("F-SES-07");
    assert_eq!(Code::Blocked.http_status(), 409);
    assert_eq!(Code::Busy.http_status(), 409);
    assert_eq!(Code::SandboxSteamCloseFailed.http_status(), 409);
    assert_eq!(Code::ConfirmNeeded.http_status(), 409);
    assert_eq!(Code::Invalid.http_status(), 400);
    assert_eq!(Code::Unauthorized.http_status(), 401);
    assert_eq!(Code::BadCode.http_status(), 403);
    assert_eq!(Code::NotFound.http_status(), 404);
    assert_eq!(Code::NoPreview.http_status(), 404);
    assert_eq!(Code::TooMany.http_status(), 429);
    assert_eq!(Code::Internal.http_status(), 500);
    assert_eq!(Code::ConfigInvalid.http_status(), 500);
    assert_eq!(Code::from_str_code("config_read_only"), None);
    for c in [
        Code::SourceUnreadable,
        Code::PairOutsidePrefix,
        Code::SaveConflict,
        Code::SavePending,
        Code::TargetExists,
    ] {
        assert_eq!(c.http_status(), 409, "{c:?}");
    }
    for code in Code::ALL {
        let st = code.http_status();
        assert!(
            [
                400, 401, 403, 404, 405, 408, 409, 411, 413, 415, 421, 429, 431, 500, 502
            ]
            .contains(&st),
            "{code:?} {st}"
        );
    }
}

#[test]
fn test_each_extra_a_code_names_is_an_api_error_key_and_each_key_is_named() {
    covers!("F-SES-07");
    // Every field set, no `..`: a field added to ApiError or ErrorExtra
    // does not compile here until it has a value.
    let every = ApiError {
        code: Code::Blocked,
        detail: String::new(),
        blockers: Some(vec![]),
        extra: ErrorExtra {
            fields: Some(Default::default()),
            job: Some(String::new()),
            confirm: Some(vec![]),
            sandboxes: Some(vec![]),
            autostart_from_name: Some(String::new()),
            port: Some(0),
            proto: Some(String::new()),
            allow: Some(vec![]),
            path: Some(String::new()),
            container: Some(String::new()),
            in_use_by: Some(String::new()),
            probe_cause: Some(ProbeCause::Failed.into()),
            probe_detail: Some(String::new()),
            need_bytes: Some(0),
            free_bytes: Some(0),
        },
    };
    let mut keys: BTreeSet<String> = map(serde_json::to_value(every).unwrap())
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    assert!(keys.remove("code") && keys.remove("detail"));

    let mut named = BTreeSet::new();
    for code in Code::ALL {
        let extras = code.extras();
        for key in extras {
            assert!(
                keys.contains(*key),
                "{code:?} names {key}, no key of ApiError"
            );
            named.insert(key.to_string());
        }
        let once: BTreeSet<_> = extras.iter().collect();
        assert_eq!(once.len(), extras.len(), "{code:?} names a key twice");
        assert_eq!(
            extras.contains(&"blockers"),
            *code == Code::Blocked,
            "{code:?}"
        );
    }
    assert_eq!(named, keys, "a key of ApiError that no code carries");

    // A code's payload: required beside the table, and only these two.
    for code in Code::ALL {
        for key in code.required_extras() {
            assert!(
                code.extras().contains(key),
                "{code:?} requires {key}, carries no such key"
            );
        }
        let payload: &[&str] = match code {
            Code::Blocked => &["blockers"],
            Code::ConfirmNeeded => &["confirm"],
            _ => &[],
        };
        assert_eq!(code.required_extras(), payload, "{code:?}");
    }

    // The contract's note "Extras by code".
    assert_eq!(Code::Invalid.extras(), ["fields"]);
    assert_eq!(Code::Busy.extras(), ["job", "in_use_by"]);
    assert_eq!(Code::SessionRunning.extras(), ["sandboxes"]);
    assert_eq!(Code::SavePending.extras(), ["sandboxes"]);
    assert_eq!(Code::PortBusy.extras(), ["port", "proto"]);
    assert_eq!(Code::Forbidden.extras(), ["path"]);
    assert_eq!(Code::GpuUnknown.extras(), ["probe_cause", "probe_detail"]);
    for code in [
        Code::Internal,
        Code::ConfigInvalid,
        Code::StoreInvalid,
        Code::NotFound,
    ] {
        assert!(code.extras().is_empty(), "{code:?}");
    }
}

fn map(v: Value) -> serde_json::Map<String, Value> {
    v.as_object().unwrap().clone()
}

#[test]
fn test_error_extra_from_map_types_the_defined_keys_and_drops_the_rest() {
    covers!("F-SES-07");
    let extra = ErrorExtra::from_map(&map(json!({
        "port": 47900, "proto": "udp", "sandboxes": ["stream-a"],
        "lock": "sandbox", "offset": 12, "blockers": [],
    })))
    .unwrap();
    assert_eq!(
        extra,
        ErrorExtra {
            port: Some(47900),
            proto: Some("udp".into()),
            sandboxes: Some(vec![Sid::parse("stream-a").unwrap()]),
            ..ErrorExtra::default()
        }
    );
    assert_eq!(
        ErrorExtra::from_map(&serde_json::Map::new()).unwrap(),
        ErrorExtra::default()
    );
    // null is the absent key, as on the wire.
    assert_eq!(
        ErrorExtra::from_map(&map(json!({"port": null}))).unwrap(),
        ErrorExtra::default()
    );
}

#[test]
fn test_error_extra_from_map_names_a_defined_key_of_another_type() {
    covers!("F-SES-07");
    for (bad, key, kind) in [
        (
            json!({"port": "47900", "proto": "udp"}),
            "port",
            MisfitKind::WrongType,
        ),
        (
            json!({"port": 47900, "proto": 6}),
            "proto",
            MisfitKind::WrongType,
        ),
        (json!({"port": 70000}), "port", MisfitKind::OutOfRange),
        (
            json!({"lock": "sandbox", "sandboxes": ["adoptable"]}),
            "sandboxes",
            MisfitKind::Refused,
        ),
        (json!({"confirm": ["nope"]}), "confirm", MisfitKind::Refused),
        (
            json!({"fields": {"name": 1}, "path": "/srv/stream-a"}),
            "fields",
            MisfitKind::WrongType,
        ),
        (json!({"job": []}), "job", MisfitKind::WrongType),
    ] {
        let misfit: ExtraMisfit = ErrorExtra::from_map(&map(bad.clone())).unwrap_err();
        assert_eq!(
            misfit,
            ExtraMisfit {
                key: key.into(),
                kind
            },
            "{bad}"
        );
        assert_eq!(
            misfit.to_string(),
            format!("extra {key}: {}", kind.as_str())
        );
    }
}

/// The value of a misfit can be a path or a user's text: what a misfit
/// says is the key and a fixed word.
#[test]
fn test_an_extra_misfit_never_carries_the_value() {
    covers!("F-SES-07");
    const MARK: &str = "zq7mark";
    for bad in [
        json!({"port": "zq7mark"}),
        json!({"path": ["zq7mark"]}),
        json!({"fields": {"zq7mark": "too long", "name": 1}}),
        json!({"sandboxes": ["zq7mark/x"]}),
        json!({"confirm": ["zq7mark"]}),
    ] {
        let misfit = ErrorExtra::from_map(&map(bad.clone())).unwrap_err();
        for text in [misfit.to_string(), format!("{misfit:?}")] {
            assert!(!text.contains(MARK), "{text}");
        }
    }
}

#[test]
fn test_sid_rule() {
    covers!("R-CFG-13");
    for ok in ["stream-a", "a", "A_b-1", &"x".repeat(64)] {
        assert_eq!(Sid::parse(ok).unwrap().as_str(), ok);
    }
    for bad in [
        "",
        "_shared",
        "_runtime",
        "-a",
        "a b",
        "a\n",
        "stream-a\n",
        "a/b",
        "..",
        &"x".repeat(65),
        "\u{e4}b",
        "adoptable",
        "adopt-check",
    ] {
        assert!(Sid::parse(bad).is_err(), "{bad:?}");
    }
    assert_eq!(Sid::RUNTIME.as_str(), "_runtime");
}

#[test]
fn test_runtime_sid_round_trips_but_is_no_sandbox_name() {
    covers!("R-CFG-13");
    let json = serde_json::to_string(&Sid::RUNTIME).unwrap();
    assert_eq!(json, "\"_runtime\"");
    assert_eq!(serde_json::from_str::<Sid>(&json).unwrap(), Sid::RUNTIME);
    assert!(Sid::parse("_runtime").is_err());
    assert!(serde_json::from_str::<Sid>("\"_shared\"").is_err());
    assert!(serde_json::from_str::<Sid>("\"a b\"").is_err());
    assert!(serde_json::from_str::<Sid>("\"adoptable\"").is_err());
}

#[test]
fn test_game_id_rule() {
    covers!("R-GAM-01", "T-GAM-33");
    for ok in ["a", "0", "example-game", &format!("a{}", "b".repeat(62))] {
        assert_eq!(GameId::parse(ok).unwrap().as_str(), ok);
    }
    for bad in [
        "",
        "-a",
        "A",
        "a_b",
        "a b",
        "a\n",
        &format!("a{}", "b".repeat(63)),
        "_shared",
        "leftover",
        "batch",
        "own-add",
    ] {
        assert!(GameId::parse(bad).is_err(), "{bad:?}");
    }
    assert_eq!(DeviceId::parse("0123abcd").unwrap().as_str(), "0123abcd");
    for bad in ["", "0123ABCD", "0123abc", "0123abcde", "0123abcg"] {
        assert!(DeviceId::parse(bad).is_err(), "{bad:?}");
    }
}

const CONTRACT: &str = r#"{
  "version": 2,
  "objects": {
    "Thing": {
      "fields": {"name": "string", "size": "integer", "note": "string", "tags": "array"},
      "required": ["name", "size"],
      "optional": ["note", "tags"],
      "nullable": ["note"],
      "emitter": "service",
      "readers": ["client"]
    }
  },
  "routes": [{"id": "x.get", "method": "GET", "path": "/x", "caller": "open", "body": "none",
              "request": null, "response": "Thing", "status": 200, "media": "json", "lane": null,
              "result": null, "read": null, "codes": [], "job_codes": []}]
}"#;

fn full() -> Value {
    json!({"name": "a", "size": 1, "note": null, "tags": []})
}
fn minimal() -> Value {
    json!({"name": "a", "size": 1})
}

#[test]
fn test_check_object_reports_missing_extra_and_retyped_fields() {
    let c = Contract::load(CONTRACT).unwrap();
    assert_eq!(c.version, 2);
    assert_eq!(c.routes.len(), 1);
    check_object(&c, "Thing", &full(), &minimal()).unwrap();

    let mut f = full();
    f["extra"] = json!(1);
    let e = check_object(&c, "Thing", &f, &minimal()).unwrap_err();
    assert!(e.contains("extra"), "{e}");

    let mut f = full();
    f.as_object_mut().unwrap().remove("tags");
    let e = check_object(&c, "Thing", &f, &minimal()).unwrap_err();
    assert!(e.contains("tags"), "{e}");

    let mut f = full();
    f["size"] = json!("big");
    let e = check_object(&c, "Thing", &f, &minimal()).unwrap_err();
    assert!(
        e.contains("size") && e.contains("integer") && e.contains("string"),
        "{e}"
    );

    let mut f = full();
    f["name"] = Value::Null;
    let e = check_object(&c, "Thing", &f, &minimal()).unwrap_err();
    assert!(e.contains("name") && e.contains("null"), "{e}");

    let m = json!({"name": "a"});
    let e = check_object(&c, "Thing", &full(), &m).unwrap_err();
    assert!(e.contains("size") && e.contains("required"), "{e}");

    let e = check_object(&c, "Nope", &full(), &minimal()).unwrap_err();
    assert!(e.contains("Nope"), "{e}");

    assert!(Contract::load("{").is_err());
    let dup = r#"{"version":1,"objects":{"A":{"fields":{"a":"string"},"required":["a"],"optional":["a"]}},"routes":[]}"#;
    assert!(Contract::load(dup).unwrap_err().contains("twice"));
    assert!(Contract::load(r#"{"version":1,"objects":{"A":{"fields":{"a":"string"},"required":["b"],"optional":[]}},"routes":[]}"#).is_err());
}
