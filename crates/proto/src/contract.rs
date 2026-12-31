//! Contract files (`contracts/*.json`) and the check of a serde object
//! against them.
//!
//! Format: `{"version": int, "objects": {Name: {"fields": {field: type},
//! "required": [..], "optional": [..], "nullable": [..], "at_least_one": [..],
//! "local_only": [..], "emitter": str, "readers": [..], "note": str, "trust":
//! str}}}` plus the
//! optional sections `notes`, `codes` (code to HTTP status), `common_codes`,
//! `blocker_codes` (code to the answers it may carry), `enums` (name to
//! values), `routes`, `limits` (name to an integer), `changes`, `messages`
//! (the socket messages of the host contract) and `trust` (name to its
//! meaning; an object's `trust` names one). Every section but `version` and
//! `objects` may be absent, so a contract without HTTP routes or messages
//! loads; an unknown key anywhere is refused, so a misspelt section is not
//! read as absent.
//!
//! A field type is a JSON kind (`string`, `integer`, `number`, `boolean`,
//! `array`, `object`), `array<T>`, `map<T>` (string keys), the name of an
//! object or an enum of the file, `Code` (a key of `codes`), or `A|B`, a
//! value of either type (`AllApps|array<integer>`: the enum's string or a
//! list). A field missing from the file but emitted fails the check; so
//! does the reverse, and so does a nested value of another type.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectSpec {
    pub fields: BTreeMap<String, String>,
    pub required: Vec<String>,
    pub optional: Vec<String>,
    #[serde(default)]
    pub nullable: Vec<String>,
    /// Optional fields of which a valid object holds at least one.
    #[serde(default)]
    pub at_least_one: Vec<String>,
    /// Optional fields only a local caller may send: a device caller that
    /// sends one is refused `local_only`, and nothing of the request is
    /// done. The surface check reads this list, never a note.
    #[serde(default)]
    pub local_only: Vec<String>,
    #[serde(default)]
    pub emitter: Option<String>,
    #[serde(default)]
    pub readers: Vec<String>,
    #[serde(default)]
    pub note: Option<String>,
    /// A key of the contract's `trust`: who writes the file and whether a
    /// process inside a session can.
    #[serde(default)]
    pub trust: Option<String>,
}

/// One route of a contract file. `lane` is `session:<sid>`, `maintenance`
/// or `checks` for a route that starts a job; `result` is then the job's
/// result object and `read` the id of the GET route that reads it.
/// `response` may name alternatives (`A|B`): the route answers one of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteSpec {
    pub id: String,
    pub method: String,
    pub path: String,
    pub caller: String,
    pub body: String,
    pub request: Option<String>,
    pub response: Option<String>,
    pub status: u16,
    pub media: String,
    pub lane: Option<String>,
    pub result: Option<String>,
    pub read: Option<String>,
    pub codes: Vec<String>,
    pub job_codes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl RouteSpec {
    /// The objects `response` names, each alternative of `A|B` apart.
    pub fn responses(&self) -> impl Iterator<Item = &str> {
        self.response.iter().flat_map(|r| r.split('|'))
    }
}

/// One line of the change list against the previous level: `level1` is the
/// old `METHOD path` (`*` every route, none for an added route), `now` the
/// route ids that carry it on. `renamed` maps an old field path to its new
/// one, `gone` lists old field paths without a successor, `retyped` old
/// field paths whose field stays (under its new name) with another JSON
/// type, null or value set (`p.*`: every field below `p`); a path joins
/// field names with `.`, `[]` is the element of a bare list. On the `*`
/// line `gone` names error extras and codes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeSpec {
    pub level1: Option<String>,
    pub change: String,
    pub now: Vec<String>,
    pub why: String,
    #[serde(default)]
    pub renamed: BTreeMap<String, String>,
    #[serde(default)]
    pub gone: Vec<String>,
    #[serde(default)]
    pub retyped: Vec<String>,
}

/// One socket message: `request` is the object the sender writes (for an
/// event, the event itself), `answer` the object of a successful answer;
/// both none for a message that is listed but not built. `codes` are the
/// codes its failure answer may carry beyond `common_codes`. `direction`
/// names the reader: a name may appear once per direction (`hello` reaches
/// the streamer and the head).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageSpec {
    pub name: String,
    pub direction: String,
    pub request: Option<String>,
    pub answer: Option<String>,
    pub codes: Vec<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    pub version: u32,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub codes: BTreeMap<String, u16>,
    #[serde(default)]
    pub common_codes: Vec<String>,
    #[serde(default)]
    pub blocker_codes: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub enums: BTreeMap<String, Vec<String>>,
    pub objects: BTreeMap<String, ObjectSpec>,
    #[serde(default)]
    pub routes: Vec<RouteSpec>,
    #[serde(default)]
    pub limits: BTreeMap<String, u64>,
    #[serde(default)]
    pub changes: Vec<ChangeSpec>,
    #[serde(default)]
    pub messages: Vec<MessageSpec>,
    #[serde(default)]
    pub trust: BTreeMap<String, String>,
}

const KINDS: &[&str] = &["string", "integer", "number", "boolean", "array", "object"];
const DIRECTIONS: &[&str] = &[
    "service_to_session",
    "session_to_service",
    "service_to_head",
    "head_to_service",
];
const METHODS: &[&str] = &["GET", "POST", "PATCH", "DELETE"];
const CALLERS: &[&str] = &["open", "device", "manage", "local", "socket"];
const BODIES: &[&str] = &["none", "json", "image"];
const MEDIA: &[&str] = &["json", "html", "png", "image", "file"];
const LANES: &[&str] = &["session:<sid>", "maintenance", "checks"];

/// A parsed field type.
enum Ty {
    Kind(String),
    Array(Box<Ty>),
    Map(Box<Ty>),
    Object(String),
    Enum(String),
    Code,
    /// A value of any of the types.
    Union(Vec<Ty>),
}

impl Ty {
    fn parse(c: &Contract, t: &str) -> Result<Ty, String> {
        let alternatives = split_union(t);
        if alternatives.len() > 1 {
            return alternatives
                .into_iter()
                .map(|a| Ty::parse(c, a))
                .collect::<Result<Vec<_>, _>>()
                .map(Ty::Union);
        }
        if let Some(inner) = t.strip_prefix("array<").and_then(|r| r.strip_suffix('>')) {
            return Ok(Ty::Array(Box::new(Ty::parse(c, inner)?)));
        }
        if let Some(inner) = t.strip_prefix("map<").and_then(|r| r.strip_suffix('>')) {
            return Ok(Ty::Map(Box::new(Ty::parse(c, inner)?)));
        }
        if KINDS.contains(&t) {
            Ok(Ty::Kind(t.to_owned()))
        } else if c.objects.contains_key(t) {
            Ok(Ty::Object(t.to_owned()))
        } else if c.enums.contains_key(t) {
            Ok(Ty::Enum(t.to_owned()))
        } else if t == "Code" && !c.codes.is_empty() {
            Ok(Ty::Code)
        } else {
            Err(format!("unknown type {t}"))
        }
    }
}

/// `t` split at each `|` outside `<...>`.
fn split_union(t: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0usize, 0);
    for (i, ch) in t.char_indices() {
        match ch {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            '|' if depth == 0 => {
                out.push(&t[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&t[start..]);
    out
}

impl Contract {
    /// Parses a contract file and checks it is consistent with itself: every
    /// field is required xor optional and has a known type, `nullable` names
    /// fields, enums and objects do not share a name, routes name known
    /// objects, codes and routes.
    pub fn load(json: &str) -> Result<Contract, String> {
        let c: Contract = serde_json::from_str(json).map_err(|e| e.to_string())?;
        for (name, values) in &c.enums {
            if c.objects.contains_key(name) || KINDS.contains(&name.as_str()) || name == "Code" {
                return Err(format!("{name}: an enum shares the name of another type"));
            }
            let unique: BTreeSet<&String> = values.iter().collect();
            if unique.is_empty() || unique.len() != values.len() {
                return Err(format!("{name}: enum values empty or listed twice"));
            }
        }
        for (name, o) in &c.objects {
            check_spec(&c, name, o)?;
        }
        check_routes(&c)?;
        check_messages(&c)?;
        check_trust(&c)?;
        if let Some(code) = c
            .common_codes
            .iter()
            .chain(c.blocker_codes.keys())
            .find(|k| !c.codes.contains_key(*k))
        {
            return Err(format!("unknown code {code}"));
        }
        let ids: BTreeSet<&str> = c.routes.iter().map(|r| r.id.as_str()).collect();
        for ch in &c.changes {
            if let Some(id) = ch.now.iter().find(|id| !ids.contains(id.as_str())) {
                return Err(format!("change names unknown route {id}"));
            }
        }
        Ok(c)
    }
}

fn check_spec(c: &Contract, name: &str, o: &ObjectSpec) -> Result<(), String> {
    let mut listed: Vec<&String> = o.required.iter().chain(&o.optional).collect();
    listed.sort();
    if let Some(w) = listed.windows(2).find(|w| w[0] == w[1]) {
        return Err(format!(
            "{name}: {} is listed twice in required and optional",
            w[0]
        ));
    }
    let fields: Vec<&String> = o.fields.keys().collect();
    if listed != fields {
        return Err(format!("{name}: required plus optional must equal fields"));
    }
    for (f, t) in &o.fields {
        Ty::parse(c, t).map_err(|e| format!("{name}.{f}: {e}"))?;
    }
    if let Some(n) = o.nullable.iter().find(|n| !o.fields.contains_key(*n)) {
        return Err(format!("{name}: nullable names unknown field {n}"));
    }
    if let Some(n) = o.at_least_one.iter().find(|n| !o.optional.contains(n)) {
        return Err(format!("{name}: at_least_one names {n}, no optional field"));
    }
    if let Some(n) = o.local_only.iter().find(|n| !o.optional.contains(n)) {
        return Err(format!("{name}: local_only names {n}, no optional field"));
    }
    Ok(())
}

/// The keys of `map` that `spec.at_least_one` names.
fn picked<'a>(spec: &ObjectSpec, map: &'a Map<String, Value>) -> Vec<&'a String> {
    map.keys()
        .filter(|k| spec.at_least_one.contains(k))
        .collect()
}

fn check_routes(c: &Contract) -> Result<(), String> {
    let ids: BTreeSet<&str> = c.routes.iter().map(|r| r.id.as_str()).collect();
    if ids.len() != c.routes.len() {
        return Err("a route id is listed twice".to_owned());
    }
    for r in &c.routes {
        let fail = |what: String| Err(format!("{}: {what}", r.id));
        if !METHODS.contains(&r.method.as_str()) || !CALLERS.contains(&r.caller.as_str()) {
            return fail("unknown method or caller".to_owned());
        }
        if !BODIES.contains(&r.body.as_str()) || !MEDIA.contains(&r.media.as_str()) {
            return fail("unknown body or media".to_owned());
        }
        if r.lane.as_deref().is_some_and(|l| !LANES.contains(&l)) {
            return fail("unknown lane".to_owned());
        }
        if !path_ok(&r.path) {
            return fail("path must be literals and whole {capture} segments".to_owned());
        }
        let objects = [&r.request, &r.result].into_iter().flatten();
        if let Some(o) = objects
            .map(String::as_str)
            .chain(r.responses())
            .find(|o| !c.objects.contains_key(*o))
        {
            return fail(format!("unknown object {o}"));
        }
        if let Some(read) = r.read.as_deref().filter(|id| !ids.contains(id)) {
            return fail(format!("read names unknown route {read}"));
        }
        let codes = r.codes.iter().chain(&r.job_codes);
        if let Some(code) = codes.into_iter().find(|k| !c.codes.contains_key(*k)) {
            return fail(format!("unknown code {code}"));
        }
    }
    Ok(())
}

fn check_messages(c: &Contract) -> Result<(), String> {
    let keys: BTreeSet<(&str, &str)> = c
        .messages
        .iter()
        .map(|m| (m.name.as_str(), m.direction.as_str()))
        .collect();
    if keys.len() != c.messages.len() {
        return Err("a message name is listed twice in one direction".to_owned());
    }
    for m in &c.messages {
        let fail = |what: String| Err(format!("message {}: {what}", m.name));
        if m.name.is_empty() {
            return fail("empty name".to_owned());
        }
        if !DIRECTIONS.contains(&m.direction.as_str()) {
            return fail(format!("unknown direction {}", m.direction));
        }
        let objects = [&m.request, &m.answer];
        if let Some(o) = objects
            .into_iter()
            .flatten()
            .find(|o| !c.objects.contains_key(*o))
        {
            return fail(format!("unknown object {o}"));
        }
        if let Some(code) = m.codes.iter().find(|k| !c.codes.contains_key(*k)) {
            return fail(format!("unknown code {code}"));
        }
    }
    Ok(())
}

fn check_trust(c: &Contract) -> Result<(), String> {
    for (name, o) in &c.objects {
        if let Some(t) = o.trust.as_deref().filter(|t| !c.trust.contains_key(*t)) {
            return Err(format!("object {name}: unknown trust {t}"));
        }
    }
    Ok(())
}

fn path_ok(path: &str) -> bool {
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    rest.is_empty()
        || rest.split('/').all(
            |s| match s.strip_prefix('{').and_then(|n| n.strip_suffix('}')) {
                Some(name) => !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase()),
                None => !s.is_empty() && !s.contains(['{', '}']),
            },
        )
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Checks a non-null `v` against field type `want`; `at` names the value in
/// the diff lines.
fn check_value(c: &Contract, want: &str, v: &Value, at: &str, diff: &mut Vec<String>) {
    match Ty::parse(c, want) {
        Ok(ty) => check_ty(c, &ty, want, v, at, diff),
        Err(e) => diff.push(format!("{at}: {e}")),
    }
}

fn check_ty(c: &Contract, ty: &Ty, want: &str, v: &Value, at: &str, diff: &mut Vec<String>) {
    let got = kind(v);
    let mismatch = || format!("{at}: contract {want}, emitted {got}");
    match ty {
        Ty::Kind(k) => {
            if got != k && !(k == "number" && got == "integer") {
                diff.push(mismatch());
            }
        }
        Ty::Array(inner) => match v.as_array() {
            Some(items) => {
                for (i, item) in items.iter().enumerate() {
                    check_ty(c, inner, want, item, &format!("{at}[{i}]"), diff);
                }
            }
            None => diff.push(mismatch()),
        },
        Ty::Map(inner) => match v.as_object() {
            Some(map) => {
                for (k, item) in map {
                    check_ty(c, inner, want, item, &format!("{at}.{k}"), diff);
                }
            }
            None => diff.push(mismatch()),
        },
        Ty::Enum(name) => {
            if !v
                .as_str()
                .is_some_and(|s| c.enums[name].iter().any(|e| e == s))
            {
                diff.push(format!("{at}: {v} is no value of {name}"));
            }
        }
        Ty::Code => {
            if !v.as_str().is_some_and(|s| c.codes.contains_key(s)) {
                diff.push(format!("{at}: {v} is no code"));
            }
        }
        Ty::Object(name) => match v.as_object() {
            Some(map) => check_fields(c, &c.objects[name], map, at, diff),
            None => diff.push(mismatch()),
        },
        Ty::Union(alternatives) => {
            let fits = alternatives.iter().any(|ty| {
                let mut scratch = Vec::new();
                check_ty(c, ty, want, v, at, &mut scratch);
                scratch.is_empty()
            });
            if !fits {
                diff.push(format!("{at}: {v} is none of {want}"));
            }
        }
    }
}

/// The keys of a nested object: known, required present, values typed.
fn check_fields(
    c: &Contract,
    spec: &ObjectSpec,
    map: &Map<String, Value>,
    at: &str,
    diff: &mut Vec<String>,
) {
    for key in map.keys().filter(|k| !spec.fields.contains_key(*k)) {
        diff.push(format!("{at}.{key}: emitted but not in the contract"));
    }
    for key in spec.required.iter().filter(|k| !map.contains_key(*k)) {
        diff.push(format!("{at}.{key}: required in the contract but absent"));
    }
    if !spec.at_least_one.is_empty() && picked(spec, map).is_empty() {
        diff.push(format!("{at}: none of at_least_one"));
    }
    for (key, value) in map {
        check_field(c, spec, key, value, &format!("{at}.{key}"), diff);
    }
}

/// One field value: null only where the contract allows it, else typed.
fn check_field(
    c: &Contract,
    spec: &ObjectSpec,
    key: &str,
    value: &Value,
    at: &str,
    diff: &mut Vec<String>,
) {
    let Some(want) = spec.fields.get(key) else {
        return;
    };
    if !value.is_null() {
        check_value(c, want, value, at, diff);
    } else if !spec.nullable.iter().any(|n| n == key) {
        diff.push(format!(
            "{at}: emitted null, contract {want} is not nullable"
        ));
    }
}

/// Checks one serialised object against the file. `full` has every field
/// set, `minimal` only the required ones, plus one field of `at_least_one`
/// where the object has one; the values of both are checked against their
/// types, nested objects included. Returns the diff as text.
pub fn check_object(
    c: &Contract,
    object: &str,
    full: &Value,
    minimal: &Value,
) -> Result<(), String> {
    let Some(spec) = c.objects.get(object) else {
        return Err(format!("{object}: not in the contract"));
    };
    let (Some(full), Some(minimal)) = (full.as_object(), minimal.as_object()) else {
        return Err(format!("{object}: samples must be JSON objects"));
    };
    let mut diff = Vec::new();
    for key in full.keys().filter(|k| !spec.fields.contains_key(*k)) {
        diff.push(format!("emitted but not in the contract: {key}"));
    }
    for key in spec.fields.keys().filter(|k| !full.contains_key(*k)) {
        diff.push(format!("in the contract but not emitted: {key}"));
    }
    let one = picked(spec, minimal);
    if !spec.at_least_one.is_empty() && one.len() != 1 {
        diff.push("the minimal object holds one field of at_least_one".to_owned());
    }
    let extra = |k: &&String| !spec.required.contains(k) && !(one.len() == 1 && one[0] == *k);
    for key in minimal.keys().filter(extra) {
        diff.push(format!(
            "emitted as required but not required in the contract: {key}"
        ));
    }
    for key in spec.required.iter().filter(|k| !minimal.contains_key(*k)) {
        diff.push(format!(
            "required in the contract but absent from the minimal object: {key}"
        ));
    }
    for sample in [full, minimal] {
        for (key, value) in sample {
            check_field(c, spec, key, value, key, &mut diff);
        }
    }
    diff.sort();
    diff.dedup();
    if diff.is_empty() {
        Ok(())
    } else {
        Err(format!("{object}:\n  {}", diff.join("\n  ")))
    }
}

/// Checks one recorded value of `object` (a fixture, a captured answer):
/// every key known, every required key present, null only where nullable,
/// nested values typed. Unlike [`check_object`] it needs no minimal
/// sample, so optional fields may be present or absent. Returns the diff
/// as text.
pub fn check_sample(c: &Contract, object: &str, value: &Value) -> Result<(), String> {
    let Some(spec) = c.objects.get(object) else {
        return Err(format!("{object}: not in the contract"));
    };
    let Some(map) = value.as_object() else {
        return Err(format!("{object}: the sample must be a JSON object"));
    };
    let mut diff = Vec::new();
    check_fields(c, spec, map, object, &mut diff);
    diff.sort();
    diff.dedup();
    if diff.is_empty() {
        Ok(())
    } else {
        Err(format!("{object}:\n  {}", diff.join("\n  ")))
    }
}
