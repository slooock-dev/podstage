//! Rules the routes table implies: the reserved names of the id types and
//! the query parameters every route declares.

use std::collections::{BTreeMap, BTreeSet};

use podstage_proto::api::Empty;
use podstage_proto::contract::Contract;
use podstage_proto::ids::{DeviceId, GameId, Sid};
use serde_json::json;

use super::contract;

/// `literal` is refused by the id type of path parameter `param`.
fn refused(param: &str, literal: &str) -> bool {
    match param {
        "sid" => Sid::parse(literal).is_err(),
        "game" => GameId::parse(literal).is_err(),
        "device" => DeviceId::parse(literal).is_err(),
        other => panic!("{literal} sits beside {{{other}}}, which has no id type"),
    }
}

fn is_param(segment: &str) -> bool {
    segment.starts_with('{')
}

/// Per path parameter: the literal segments of any route (any method) that
/// sit where that parameter sits, after segments one request path could
/// match in both.
fn beside(c: &Contract) -> BTreeMap<String, BTreeSet<String>> {
    let paths: Vec<Vec<&str>> = c
        .routes
        .iter()
        .map(|r| r.path.split('/').collect())
        .collect();
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for a in &paths {
        for (i, seg) in a.iter().enumerate().filter(|(_, s)| is_param(s)) {
            let param = seg.trim_matches(['{', '}']);
            for b in &paths {
                let Some(lit) = b.get(i).filter(|s| !is_param(s)) else {
                    continue;
                };
                let lead = a[..i]
                    .iter()
                    .zip(&b[..i])
                    .all(|(x, y)| x == y || is_param(x) || is_param(y));
                if lead {
                    out.entry(param.to_owned())
                        .or_default()
                        .insert((*lit).to_owned());
                }
            }
        }
    }
    out
}

#[test]
fn test_a_literal_beside_an_id_is_a_reserved_name() {
    let c = contract();
    let found = beside(&c);
    for (param, literals) in &found {
        for l in literals {
            assert!(refused(param, l), "{l} parses as a {{{param}}}");
        }
    }
    let set = |names: &[&str]| names.iter().map(|s| (*s).to_owned()).collect();
    let want: BTreeMap<String, BTreeSet<String>> = BTreeMap::from([
        // A device id is eight hex digits: neither word can be one.
        ("device".to_owned(), set(&["pair", "pending"])),
        ("game".to_owned(), set(GameId::RESERVED)),
        ("sid".to_owned(), set(Sid::RESERVED)),
    ]);
    assert_eq!(
        found, want,
        "the reserved names are the literals beside an id"
    );
    let notes = c.notes.join(" ");
    for name in Sid::RESERVED.iter().chain(GameId::RESERVED) {
        assert!(notes.contains(name), "the notes name {name}");
    }
}

/// The query parameters the reference web UI (`web/js`) and client
/// (`client/api.py`) send, by the level 2 route that declares them.
const SENT: &[(&str, &str)] = &[
    ("play.preview", "sandbox"),
    ("play.logs", "cursor"),
    ("play.logs", "limit"),
    ("games.fs", "path"),
    ("games.fs", "kind"),
    ("games.mo2", "target"),
    ("games.mo2", "args"),
    ("games.own_read", "path"),
    ("games.backups", "measure"),
    ("games.art", "v"),
];

#[test]
fn test_every_route_declares_its_query_parameters() {
    let c = contract();
    let scalar = |t: &str| {
        ["string", "integer", "number", "boolean"].contains(&t) || c.enums.contains_key(t)
    };
    for r in c.routes.iter().filter(|r| r.path.starts_with("/api/")) {
        assert!(r.codes.iter().any(|k| k == "invalid"), "{}: invalid", r.id);
        if r.method != "GET" {
            continue;
        }
        // Without a request object the query decodes into Empty: no parameter.
        let Some(name) = &r.request else {
            continue;
        };
        let o = &c.objects[name];
        assert_eq!(o.emitter.as_deref(), Some("client"), "{}: {name}", r.id);
        for (field, ty) in &o.fields {
            assert!(scalar(ty), "{}: query {field} is {ty}", r.id);
        }
    }
    let extra = serde_json::from_value::<Empty>(json!({"sandbox": "stream-a"}));
    assert!(extra.is_err(), "Empty takes no parameter");
    for (id, param) in SENT {
        let r = c.routes.iter().find(|r| r.id == *id).unwrap();
        assert_eq!(r.method, "GET", "{id}");
        let req = r
            .request
            .as_deref()
            .unwrap_or_else(|| panic!("{id}: no query"));
        assert!(c.objects[req].fields.contains_key(*param), "{id}: {param}");
    }
}
