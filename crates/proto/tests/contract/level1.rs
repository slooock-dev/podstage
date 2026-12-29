//! Every level 1 route is kept, changed or dropped, every new route has its
//! change line, and every level 1 field is kept, renamed or gone.

use std::collections::{BTreeMap, BTreeSet};

use podstage_proto::contract::{ChangeSpec, Contract};
use podstage_testkit::covers;

use super::common::object_in;
use super::level1_fields::level1_fields;
use super::{contract, shape};

/// Every route of level 1 (REF, `web/routes_*.py`).
const LEVEL1: &[&str] = &[
    "GET /api/v1/hello",
    "GET /",
    "GET /login",
    "GET /i/{code}",
    "GET /i/{code}/install.sh",
    "GET /i/{code}/client",
    "GET /static/{name}",
    "GET /static/{dir}/{name}",
    "GET /static/{dir}/{sub}/{name}",
    "GET /client/podstage.AppImage",
    "GET /client/podstage-client.AppImage",
    "GET /client",
    "POST /api/v1/auth/pair",
    "POST /api/v1/auth/invite",
    "GET /api/v1/auth/devices",
    "DELETE /api/v1/auth/devices/{id}",
    "POST /api/v1/auth/logout",
    "POST /api/v1/auth/request",
    "POST /api/v1/auth/request/poll",
    "POST /api/v1/auth/request/cancel",
    "GET /api/v1/auth/requests",
    "POST /api/v1/auth/requests/{id}/allow",
    "POST /api/v1/auth/requests/{id}/deny",
    "GET /api/v1/jobs/{id}",
    "GET /api/v1/state",
    "POST /api/v1/session/check",
    "POST /api/v1/session/start",
    "POST /api/v1/session/login",
    "POST /api/v1/session/finish-login",
    "POST /api/v1/session/stop",
    "GET /api/v1/session/connect",
    "GET /api/v1/session/pairings",
    "POST /api/v1/session/pair",
    "GET /api/v1/session/preview.png",
    "POST /api/v1/session/gamepad-reconnect",
    "GET /api/v1/sandboxes",
    "POST /api/v1/sandboxes",
    "PATCH /api/v1/sandboxes/{name}",
    "POST /api/v1/sandboxes/{name}/quality",
    "GET /api/v1/logs",
    "POST /api/v1/sandboxes/{name}/web-credentials",
    "DELETE /api/v1/sandboxes/{name}",
    "POST /api/v1/sandboxes/{name}/clear-overlay",
    "GET /api/v1/sandboxes/{name}/sizes",
    "POST /api/v1/sandboxes/{name}/host-login",
    "GET /api/v1/steam/library",
    "GET /api/v1/doctor",
    "GET /api/v1/setup/plan",
    "POST /api/v1/doctor/fix",
    "POST /api/v1/doctor/fix-all",
    "POST /api/v1/doctor/applied",
    "GET /api/v1/settings",
    "PATCH /api/v1/settings",
    "POST /api/v1/image/build",
    "POST /api/v1/image/prune",
    "POST /api/v1/settings/home-root",
    "POST /api/v1/update",
    "GET /api/v1/uninstall",
    "POST /api/v1/uninstall",
    "GET /api/v1/web/status",
    "GET /api/v1/games",
    "POST /api/v1/games",
    "PATCH /api/v1/games/{id}",
    "DELETE /api/v1/games/{id}",
    "DELETE /api/v1/games/{id}/proton-change",
    "PATCH /api/v1/sandboxes/{name}/games/{id}",
    "POST /api/v1/game-sources/{source}",
    "POST /api/v1/games/batch",
    "POST /api/v1/games/{id}/prefix",
    "POST /api/v1/games/{id}/detach",
    "POST /api/v1/games/{id}/update-from-source",
    "GET /api/v1/games/{id}/backups",
    "DELETE /api/v1/games/{id}/backups/{index}",
    "GET /api/v1/sandboxes/{name}/games/{id}/saves",
    "POST /api/v1/sandboxes/{name}/games/{id}/saves",
    "POST /api/v1/sandboxes/{name}/games/{id}/save-candidates",
    "POST /api/v1/sandboxes/{name}/games/own-add",
    "POST /api/v1/sandboxes/{name}/games/{id}/own-reset",
    "GET /api/v1/sandboxes/{name}/games/{id}/own-file",
    "POST /api/v1/sandboxes/{name}/games/{id}/own-file",
    "GET /api/v1/sandboxes/{name}/mo2",
    "GET /api/v1/fs",
    "GET /api/v1/games/{id}/art/{slot}",
    "POST /api/v1/games/{id}/art/{slot}",
    "DELETE /api/v1/games/{id}/art",
];

/// The kept level 1 routes whose handler reads and answers no field: pages,
/// static files, the client package and bare acknowledgements.
const FIELDLESS: &[&str] = &[
    "GET /",
    "GET /login",
    "GET /i/{code}",
    "GET /static/{name}",
    "GET /static/{dir}/{name}",
    "GET /static/{dir}/{sub}/{name}",
    "GET /client/podstage.AppImage",
    "GET /i/{code}/install.sh",
    "GET /i/{code}/client",
    "GET /client/podstage-client.AppImage",
    "GET /client",
    "POST /api/v1/auth/logout",
    "DELETE /api/v1/auth/devices/{id}",
    "POST /api/v1/auth/requests/{id}/allow",
    "POST /api/v1/auth/requests/{id}/deny",
];

fn key(method: &str, path: &str) -> (String, Vec<String>) {
    (method.to_owned(), shape(path))
}

#[test]
fn test_every_level1_route_is_kept_changed_or_dropped() {
    covers!("T-API-01");
    assert_eq!(LEVEL1.len(), 85);
    let c = contract();
    bootstrap_holds(&c);
    let now: BTreeMap<(String, Vec<String>), &str> = c
        .routes
        .iter()
        .map(|r| (key(&r.method, &r.path), r.id.as_str()))
        .collect();
    let ids: BTreeSet<&str> = c.routes.iter().map(|r| r.id.as_str()).collect();
    let mut changed: BTreeMap<&str, &str> = BTreeMap::new();
    let mut named: BTreeSet<&str> = BTreeSet::new();
    for ch in &c.changes {
        for id in &ch.now {
            assert!(ids.contains(id.as_str()), "change names unknown route {id}");
            named.insert(id.as_str());
        }
        let every = ch.level1.as_deref() == Some("*");
        match ch.change.as_str() {
            "added" => assert!(ch.level1.is_none() && ch.now.len() == 1, "{ch:?}"),
            "dropped" => {
                let when = ch.why.starts_with("dropped until 0.11:") || ch.why.starts_with("gone:");
                assert!(ch.now.is_empty() && when, "{ch:?}");
            }
            "changed" => assert!(ch.now.is_empty() == every, "{ch:?}"),
            other => panic!("change kind {other}"),
        }
        if let Some(l1) = ch.level1.as_ref().filter(|_| !every) {
            assert!(LEVEL1.contains(&l1.as_str()), "{l1} is no level 1 route");
            let first = changed.insert(l1.as_str(), ch.change.as_str()).is_none();
            assert!(first, "{l1} twice");
        }
        assert!(!ch.why.is_empty());
    }
    let level1: BTreeSet<(String, Vec<String>)> = LEVEL1
        .iter()
        .map(|l| {
            let (m, p) = l.split_once(' ').unwrap();
            key(m, p)
        })
        .collect();
    for l in LEVEL1 {
        let (m, p) = l.split_once(' ').unwrap();
        let kept = now.contains_key(&key(m, p));
        match changed.get(l) {
            Some(&"dropped") => assert!(!kept, "{l} is dropped but still routed"),
            Some(_) => {}
            None => assert!(kept, "{l}: neither kept nor changed nor dropped"),
        }
    }
    for r in &c.routes {
        let old = level1.contains(&key(&r.method, &r.path));
        assert!(
            old || named.contains(r.id.as_str()),
            "{} is new but has no change line",
            r.id
        );
    }
}

/// T-API-01: the fields every 0.9 client reads before it updates, without a
/// token, keep their names and types.
fn bootstrap_holds(c: &Contract) {
    let hello = &c.objects["Hello"];
    for (field, ty) in [
        ("product", "string"),
        ("version", "string"),
        ("api", "integer"),
        ("auth", "string"),
        ("host", "string"),
        ("client", "ClientPackage"),
        ("lang", "string"),
        ("access_requests", "boolean"),
    ] {
        assert_eq!(
            hello.fields.get(field).map(String::as_str),
            Some(ty),
            "hello.{field}"
        );
        assert!(
            hello.required.iter().any(|f| f == field),
            "hello.{field} required"
        );
    }
    assert_eq!(hello.nullable, ["client", "lang"]);
    let package = &c.objects["ClientPackage"];
    for (field, ty) in [
        ("version", "string"),
        ("sha256", "string"),
        ("size", "integer"),
    ] {
        assert_eq!(
            package.fields.get(field).map(String::as_str),
            Some(ty),
            "client.{field}"
        );
    }
    for (method, path) in [
        ("GET", "/api/v1/hello"),
        ("GET", "/client/podstage.AppImage"),
        ("POST", "/api/v1/auth/request"),
        ("POST", "/api/v1/auth/request/poll"),
        ("POST", "/api/v1/auth/request/cancel"),
    ] {
        let r = c
            .routes
            .iter()
            .find(|r| r.method == method && r.path == path);
        assert_eq!(
            r.map(|r| r.caller.as_str()),
            Some("open"),
            "{method} {path}"
        );
    }
}

/// The kind letter of a type: `s i f b o`, `l`/`m` plus the element's.
fn letter(c: &Contract, ty: &str) -> String {
    for (wrap, l) in [("array<", "l"), ("map<", "m")] {
        if let Some(inner) = ty.strip_prefix(wrap).and_then(|r| r.strip_suffix('>')) {
            let e = letter(c, inner);
            return format!("{l}{}", &e[..1]);
        }
    }
    match ty {
        "string" | "Code" => "s",
        "integer" => "i",
        "number" => "f",
        "boolean" => "b",
        "object" => "o",
        "array" => "la",
        t if c.objects.contains_key(t) => "o",
        t if c.enums.contains_key(t) => "s",
        t => panic!("type {t}"),
    }
    .to_owned()
}

/// The kinds a level 2 field holds: its type, `n` when it is nullable or
/// optional.
fn kinds_of(c: &Contract, obj: &str, field: &str) -> BTreeSet<String> {
    let o = &c.objects[obj];
    let mut k = BTreeSet::from([letter(c, &o.fields[field])]);
    if o.nullable.iter().any(|f| f == field) || !o.required.iter().any(|f| f == field) {
        k.insert("n".to_owned());
    }
    k
}

/// `path` read from object `obj`, one field name per segment: the kinds of
/// the last field.
fn walk(c: &Contract, obj: &str, path: &[&str]) -> Option<BTreeSet<String>> {
    let ty = c.objects[obj].fields.get(path[0])?;
    if path.len() == 1 {
        return Some(kinds_of(c, obj, path[0]));
    }
    walk(c, object_in(c, ty)?, &path[1..])
}

/// The kinds `path` has in each root it resolves in.
fn resolve(c: &Contract, roots: &BTreeSet<String>, path: &str) -> Vec<BTreeSet<String>> {
    let segs: Vec<&str> = path.split('.').collect();
    roots.iter().filter_map(|r| walk(c, r, &segs)).collect()
}

/// `prefix` is `path` or a leading run of its segments.
fn leads(prefix: &str, path: &str) -> bool {
    path == prefix || path.starts_with(&format!("{prefix}."))
}

/// `path` after the longest matching rename.
fn renamed(ch: Option<&ChangeSpec>, path: &str) -> String {
    let Some(ch) = ch else {
        return path.to_owned();
    };
    let best = ch
        .renamed
        .keys()
        .filter(|k| leads(k, path))
        .max_by_key(|k| k.len());
    match best {
        Some(k) => format!("{}{}", ch.renamed[k], &path[k.len()..]),
        None => path.to_owned(),
    }
}

/// A `retyped` entry covers `path`: equal, or `p.*` for every path below `p`.
fn covers_type(entry: &str, path: &str) -> bool {
    match entry.strip_suffix(".*") {
        Some(p) => path.starts_with(&format!("{p}.")),
        None => entry == path,
    }
}

/// An entry `path:kinds` of the table.
fn split(entry: &str) -> (&str, BTreeSet<String>) {
    let (path, kinds) = entry
        .rsplit_once(':')
        .unwrap_or_else(|| panic!("{entry}: no kinds"));
    (path, kinds.split('|').map(str::to_owned).collect())
}

/// The request and the answer objects of the level 2 routes `ids`.
fn roots(c: &Contract, ids: &BTreeSet<&str>) -> [BTreeSet<String>; 2] {
    let mut out = [BTreeSet::new(), BTreeSet::new()];
    for r in c.routes.iter().filter(|r| ids.contains(r.id.as_str())) {
        out[0].extend(r.request.iter().cloned());
        out[1].extend(r.responses().map(str::to_owned).chain(r.result.clone()));
    }
    out
}

#[test]
fn test_every_level1_field_is_kept_renamed_or_gone() {
    let c = contract();
    let changes: BTreeMap<&str, &ChangeSpec> = c
        .changes
        .iter()
        .filter_map(|ch| ch.level1.as_deref().map(|l| (l, ch)))
        .collect();
    let table = level1_fields();
    let (mut missing, mut retyped) = (Vec::new(), Vec::new());
    let mut rows = BTreeSet::new();
    for row in &table {
        let l1 = row.route;
        assert!(LEVEL1.contains(&l1), "{l1} is no level 1 route");
        assert!(rows.insert(l1), "{l1}: two rows");
        let ch = changes.get(l1).copied();
        assert!(
            ch.is_none_or(|ch| ch.change != "dropped"),
            "{l1} is dropped"
        );
        // The level 2 routes of `l1`: the one on its path and the change's.
        let (m, p) = l1.split_once(' ').unwrap();
        let mut ids: BTreeSet<&str> = c
            .routes
            .iter()
            .filter(|r| key(&r.method, &r.path) == key(m, p))
            .map(|r| r.id.as_str())
            .collect();
        ids.extend(ch.iter().flat_map(|ch| ch.now.iter().map(String::as_str)));
        let [req, ans] = roots(&c, &ids);
        let dropped_field = |entry: &str| {
            let (path, _) = split(entry);
            ch.is_some_and(|ch| ch.gone.iter().any(|g| leads(g, path)))
        };
        if req.is_empty() && !row.req.iter().all(|e| dropped_field(e)) {
            missing.push(format!("{l1}: no level 2 request object"));
        }
        let mut paths = BTreeSet::new();
        for (entries, roots) in [(&row.req, &req), (&row.ans, &ans)] {
            for entry in entries {
                let (path, k1) = split(entry);
                paths.insert(path);
                if ch.is_some_and(|ch| ch.gone.iter().any(|g| leads(g, path))) {
                    continue;
                }
                let found = resolve(&c, roots, &renamed(ch, path));
                let typed = ch.is_some_and(|ch| ch.retyped.iter().any(|t| covers_type(t, path)));
                if found.is_empty() {
                    missing.push(format!("{l1}: {path}"));
                } else if !typed && !found.contains(&k1) {
                    retyped.push(format!("{l1}: {path} {k1:?} -> {:?}", found[0]));
                }
            }
        }
        // Every rename, gone and retyped path names a level 1 field of the row.
        if let Some(ch) = ch {
            for old in ch.renamed.keys().chain(&ch.gone) {
                assert!(
                    paths.iter().any(|p| leads(old, p)),
                    "{l1}: {old} is no level 1 field"
                );
            }
            for t in &ch.retyped {
                assert!(
                    paths.iter().any(|p| covers_type(t, p)),
                    "{l1}: retyped {t} is no level 1 field"
                );
                assert!(!ch.gone.iter().any(|g| leads(g, t)), "{l1}: {t} is gone");
            }
            let all: BTreeSet<String> = req.union(&ans).cloned().collect();
            for new in ch.renamed.values() {
                let ok = !resolve(&c, &all, new).is_empty();
                assert!(ok, "{l1}: {new} is no level 2 field");
            }
        }
    }
    // Every kept or changed level 1 route has a row or reads and answers no
    // field, so a deleted row fails here.
    let dropped: BTreeSet<&str> = c
        .changes
        .iter()
        .filter(|ch| ch.change == "dropped")
        .filter_map(|ch| ch.level1.as_deref())
        .collect();
    let kept: BTreeSet<&str> = LEVEL1
        .iter()
        .copied()
        .filter(|l| !dropped.contains(l))
        .collect();
    let fieldless: BTreeSet<&str> = FIELDLESS.iter().copied().collect();
    assert!(rows.is_disjoint(&fieldless), "a field-less route has a row");
    let covered: BTreeSet<&str> = rows.union(&fieldless).copied().collect();
    let without: Vec<_> = kept.difference(&covered).collect();
    let stray: Vec<_> = covered.difference(&kept).collect();
    assert!(
        without.is_empty() && stray.is_empty(),
        "kept routes without a row: {without:?}; listed but not kept: {stray:?}"
    );
    assert_eq!((rows.len(), fieldless.len()), (67, 15));
    assert!(
        missing.is_empty(),
        "level 1 fields gone without a change line:\n  {}",
        missing.join("\n  ")
    );
    assert!(
        retyped.is_empty(),
        "level 1 fields of another kind without a retyped entry:\n  {}",
        retyped.join("\n  ")
    );

    // Change lines with field maps belong to a row of the table, or to `*`,
    // whose `gone` names error extras and codes level 2 no longer has.
    for ch in &c.changes {
        let l1 = ch.level1.as_deref().unwrap_or("");
        if l1 == "*" {
            assert!(ch.renamed.is_empty() && ch.retyped.is_empty());
            let error = BTreeSet::from(["ApiError".to_owned()]);
            for g in &ch.gone {
                assert!(resolve(&c, &error, g).is_empty(), "error.{g} is not gone");
                assert!(!c.codes.contains_key(g), "code {g} is not gone");
            }
        } else if !ch.renamed.is_empty() || !ch.gone.is_empty() || !ch.retyped.is_empty() {
            assert!(rows.contains(l1), "{l1}: field map without a table row");
        }
    }
}
