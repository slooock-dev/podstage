//! The contract checker itself: nested types, enum values, route records,
//! the sections a contract may leave out.

use podstage_proto::contract::{Contract, check_object, check_sample};
use serde_json::json;

const NESTED: &str = r#"{
  "version": 1,
  "codes": {"busy": 409},
  "enums": {"Color": ["red", "blue"]},
  "objects": {
    "Outer": {
      "fields": {"items": "array<Inner>", "tags": "map<integer>", "code": "Code"},
      "required": ["items", "tags", "code"], "optional": [], "nullable": []
    },
    "Inner": {
      "fields": {"color": "Color", "note": "string"},
      "required": ["color"], "optional": ["note"], "nullable": ["note"]
    }
  }
}"#;

#[test]
fn test_checker_follows_nested_types() {
    let c = Contract::load(NESTED).unwrap();
    let good = serde_json::json!({
        "items": [{"color": "red", "note": null}], "tags": {"a": 1}, "code": "busy"
    });
    check_object(&c, "Outer", &good, &good).unwrap();
    let bad = serde_json::json!({
        "items": [{"color": "green", "size": 1}, {"note": "x"}],
        "tags": {"a": "one"},
        "code": "nope"
    });
    let e = check_object(&c, "Outer", &bad, &good).unwrap_err();
    for part in [
        "items[0].color",
        "items[0].size: emitted but not in the contract",
        "items[1].color: required in the contract but absent",
        "tags.a: contract map<integer>, emitted string",
        "code: \"nope\" is no code",
    ] {
        assert!(e.contains(part), "{part} missing in:\n{e}");
    }

    let unknown_type = NESTED.replace("array<Inner>", "array<Missing>");
    assert!(
        Contract::load(&unknown_type)
            .unwrap_err()
            .contains("Missing")
    );
    let route = |extra: &str| {
        NESTED.replacen(
            "\"objects\"",
            &format!(
                "\"routes\": [{{\"id\": \"a\", \"method\": \"GET\", \"path\": \"/a/{{x}}\", \
                 \"caller\": \"device\", \"body\": \"none\", \"request\": null, \
                 \"response\": \"Outer\", \"status\": 200, \"media\": \"json\", \"lane\": null, \
                 \"result\": null, \"read\": null, \"codes\": [\"busy\"], \"job_codes\": []{extra}}}], \
                 \"objects\""
            ),
            1,
        )
    };
    Contract::load(&route("")).unwrap();
    assert!(Contract::load(&route(", \"note\": \"n\"")).is_ok());
    assert!(Contract::load(&route(", \"extra\": 1")).is_err());
    let bad_code = route("").replace("[\"busy\"]", "[\"nope\"]");
    assert!(Contract::load(&bad_code).unwrap_err().contains("nope"));
    let bad_path = route("").replace("/a/{x}", "/a/x{y}");
    assert!(Contract::load(&bad_path).unwrap_err().contains("path"));
    let bad_object = route("").replace("\"Outer\", \"status\"", "\"Nope\", \"status\"");
    assert!(Contract::load(&bad_object).unwrap_err().contains("Nope"));
}

const UNION: &str = r#"{
  "version": 1,
  "enums": {"Every": ["all"]},
  "objects": {
    "A": {"fields": {"x": "Every|array<integer>"}, "required": ["x"], "optional": []}
  }
}"#;

#[test]
fn test_a_union_type_takes_a_value_of_any_of_its_types() {
    let c = Contract::load(UNION).unwrap();
    for good in [json!({"x": "all"}), json!({"x": []}), json!({"x": [1, 2]})] {
        check_sample(&c, "A", &good).unwrap();
    }
    for bad in [
        json!({"x": "none"}),
        json!({"x": 5}),
        json!({"x": [1.5]}),
        json!({"x": ["all"]}),
    ] {
        let e = check_sample(&c, "A", &bad).unwrap_err();
        assert!(e.contains("is none of Every|array<integer>"), "{e}");
    }
    let e = Contract::load(&UNION.replace("Every|", "Nope|")).unwrap_err();
    assert!(e.contains("Nope"), "{e}");
    let e = Contract::load(&UNION.replace("Every|array<integer>", "Every|")).unwrap_err();
    assert!(e.contains("unknown type"), "{e}");
}

#[test]
fn test_a_contract_without_http_sections_loads_and_unknown_keys_fail() {
    let bare = r#"{"version": 1, "objects": {"A": {"fields": {"x": "string"},
        "required": ["x"], "optional": [], "note": "one field"}}}"#;
    let c = Contract::load(bare).unwrap();
    assert!(c.routes.is_empty() && c.limits.is_empty() && c.changes.is_empty());
    assert!(c.common_codes.is_empty() && c.blocker_codes.is_empty());
    assert_eq!(c.objects["A"].note.as_deref(), Some("one field"));

    assert!(c.messages.is_empty());
    let section = bare.replacen("\"objects\"", "\"mesages\": [], \"objects\"", 1);
    assert!(Contract::load(&section).unwrap_err().contains("mesages"));
    let object_key = bare.replace("\"note\"", "\"notes\"");
    assert!(Contract::load(&object_key).unwrap_err().contains("notes"));
}

const MESSAGES: &str = r#"{
  "version": 1,
  "codes": {"busy": 409},
  "objects": {"Req": {"fields": {"id": "integer"}, "required": ["id"], "optional": []}},
  "messages": [
    {"name": "ping", "direction": "service_to_session", "request": "Req", "answer": "Req",
     "codes": ["busy"], "note": "n"},
    {"name": "later", "direction": "session_to_service", "request": null, "answer": null,
     "codes": []},
    {"name": "ping", "direction": "service_to_head", "request": "Req", "answer": "Req",
     "codes": []},
    {"name": "call", "direction": "head_to_service", "request": "Req", "answer": "Req",
     "codes": []}
  ]
}"#;

#[test]
fn test_messages_section_names_known_objects_codes_and_directions() {
    let c = Contract::load(MESSAGES).unwrap();
    assert_eq!(c.messages.len(), 4);
    assert_eq!(c.messages[0].name, "ping");
    assert_eq!(c.messages[0].request.as_deref(), Some("Req"));
    assert_eq!(c.messages[1].answer, None);
    assert_eq!(c.messages[1].note, None);

    let bad = |from: &str, to: &str| Contract::load(&MESSAGES.replacen(from, to, 1)).unwrap_err();
    assert!(bad("\"service_to_session\"", "\"sideways\"").contains("direction"));
    assert!(bad("\"answer\": \"Req\"", "\"answer\": \"Nope\"").contains("Nope"));
    assert!(bad("[\"busy\"]", "[\"nope\"]").contains("nope"));
    // One name may run on two peers (hello and subscribe reach the streamer
    // and the head); twice in one direction is refused.
    Contract::load(&MESSAGES.replacen("\"call\"", "\"ping\"", 1)).unwrap();
    let call = "\"name\": \"call\", \"direction\": \"head_to_service\"";
    let ping = "\"name\": \"ping\", \"direction\": \"service_to_head\"";
    assert!(bad(call, ping).contains("twice"));
    assert!(bad("\"name\": \"ping\"", "\"name\": \"\"").contains("name"));
    assert!(bad("\"note\": \"n\"", "\"notes\": \"n\"").contains("notes"));
}

const TRUST: &str = r#"{
  "version": 1,
  "trust": {"session": "a game can write it", "service": "the host writes it"},
  "objects": {
    "AFile": {"fields": {"a": "string"}, "required": ["a"], "optional": [], "trust": "session"},
    "Part": {"fields": {"b": "string"}, "required": ["b"], "optional": []}
  }
}"#;

#[test]
fn test_trust_values_are_defined_in_the_head() {
    let c = Contract::load(TRUST).unwrap();
    assert_eq!(c.trust.len(), 2);
    assert_eq!(c.objects["AFile"].trust.as_deref(), Some("session"));
    assert_eq!(c.objects["Part"].trust, None);
    let e = Contract::load(&TRUST.replacen("\"trust\": \"session\"", "\"trust\": \"game\"", 1))
        .unwrap_err();
    assert!(e.contains("AFile") && e.contains("game"), "{e}");
    let e = Contract::load(&TRUST.replacen("\"trust\": {", "\"trusts\": {", 1)).unwrap_err();
    assert!(e.contains("trusts"), "{e}");
    assert!(Contract::load(MESSAGES).unwrap().trust.is_empty());
}

const ONE_OF: &str = r#"{
  "version": 1,
  "objects": {
    "Ref": {
      "fields": {"key": "string", "folder": "string", "target": "string"},
      "required": [], "optional": ["key", "folder", "target"],
      "at_least_one": ["key", "folder", "target"]
    },
    "Row": {"fields": {"ref": "Ref"}, "required": ["ref"], "optional": []}
  }
}"#;

#[test]
fn test_at_least_one_needs_one_of_its_keys() {
    let c = Contract::load(ONE_OF).unwrap();
    assert_eq!(c.objects["Ref"].at_least_one, ["key", "folder", "target"]);
    let full = serde_json::json!({"key": "a", "folder": "/srv/a", "target": "/srv/a/b"});
    let one = serde_json::json!({"key": "a"});
    check_object(&c, "Ref", &full, &one).unwrap();
    let e = check_object(&c, "Ref", &full, &serde_json::json!({})).unwrap_err();
    assert!(e.contains("at_least_one"), "{e}");
    let two = serde_json::json!({"key": "a", "folder": "/srv/a"});
    let e = check_object(&c, "Ref", &full, &two).unwrap_err();
    assert!(e.contains("folder"), "{e}");
    let row = serde_json::json!({"ref": {}});
    let e = check_object(&c, "Row", &row, &row).unwrap_err();
    assert!(e.contains("ref: none of at_least_one"), "{e}");

    let required = ONE_OF.replacen("\"required\": []", "\"required\": [\"key\"]", 1);
    let required = required.replacen("\"optional\": [\"key\", ", "\"optional\": [", 1);
    assert!(
        Contract::load(&required)
            .unwrap_err()
            .contains("at_least_one")
    );
    let unknown = ONE_OF.replace("\"target\"]\n", "\"size\"]\n");
    assert!(
        Contract::load(&unknown)
            .unwrap_err()
            .contains("at_least_one")
    );
}
