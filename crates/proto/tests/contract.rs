//! `contracts/client-v2.json` against the Rust side: every object through a
//! full and a minimal sample, the routes table, the codes, the enums, the
//! limits and the changes against level 1.

use std::collections::{BTreeMap, BTreeSet};

use podstage_proto::api::{self, ROUTES};
use podstage_proto::codes::Code;
use podstage_proto::contract::{Contract, RouteSpec, check_object};
use podstage_proto::host;
use podstage_testkit::covers;
use serde_json::{Value, to_value};

/// One registry entry: an object name and its two serialised samples.
macro_rules! sample {
    ($ty:ident, $full:expr, $minimal:expr) => {
        $crate::common::Sample::new::<$ty>(stringify!($ty), $full, $minimal)
    };
}

/// An enum's contract name and its values in declaration order.
macro_rules! enum_values {
    ($($ty:ident),+ $(,)?) => {
        vec![$((stringify!($ty), serde_json::to_value(api::$ty::ALL).unwrap()),)+]
    };
}

// The samples live beside this file, one module per api area.
#[path = "contract/auth.rs"]
mod auth;
#[path = "contract/checker.rs"]
mod checker;
#[path = "contract/common.rs"]
mod common;
#[path = "contract/devices.rs"]
mod devices;
#[path = "contract/games.rs"]
mod games;
#[path = "contract/games_files.rs"]
mod games_files;
#[path = "contract/games_sources.rs"]
mod games_sources;
#[path = "contract/jobs.rs"]
mod jobs;
#[path = "contract/level1.rs"]
mod level1;
#[path = "contract/level1_fields.rs"]
mod level1_fields;
#[path = "contract/level1_fields_games.rs"]
mod level1_fields_games;
#[path = "contract/level1_fields_manage.rs"]
mod level1_fields_manage;
#[path = "contract/limits.rs"]
mod limits;
#[path = "contract/open.rs"]
mod open;
#[path = "contract/play.rs"]
mod play;
#[path = "contract/play_stream.rs"]
mod play_stream;
#[path = "contract/route_rules.rs"]
mod route_rules;
#[path = "contract/sandboxes.rs"]
mod sandboxes;
#[path = "contract/saves.rs"]
mod saves;
#[path = "contract/settings.rs"]
mod settings;
#[path = "contract/setup.rs"]
mod setup;

const CONTRACT: &str = include_str!("../../../contracts/client-v2.json");

pub(crate) fn contract() -> Contract {
    Contract::load(CONTRACT).unwrap()
}

fn all_samples() -> Vec<common::Sample> {
    let mut out = Vec::new();
    common::samples(&mut out);
    auth::samples(&mut out);
    devices::samples(&mut out);
    games::samples(&mut out);
    games_files::samples(&mut out);
    games_sources::samples(&mut out);
    jobs::samples(&mut out);
    open::samples(&mut out);
    play::samples(&mut out);
    play_stream::samples(&mut out);
    sandboxes::samples(&mut out);
    saves::samples(&mut out);
    settings::samples(&mut out);
    setup::samples(&mut out);
    out
}

#[test]
fn test_every_object_matches_the_contract() {
    let c = contract();
    assert_eq!(c.version, 2);
    assert_eq!(api::API_LEVEL, 2);
    let samples = all_samples();
    let mut seen = BTreeSet::new();
    for s in &samples {
        assert!(seen.insert(s.name), "two samples for {}", s.name);
    }
    let want: BTreeSet<&str> = c.objects.keys().map(String::as_str).collect();
    let missing: Vec<_> = want.difference(&seen).collect();
    let extra: Vec<_> = seen.difference(&want).collect();
    assert!(missing.is_empty(), "objects without a sample: {missing:?}");
    assert!(extra.is_empty(), "samples of no contract object: {extra:?}");
    let errors: Vec<String> = samples
        .iter()
        .filter_map(|s| check_object(&c, s.name, &s.full, &s.minimal).err())
        .collect();
    assert!(errors.is_empty(), "{}", errors.join("\n"));

    // ApiError carries blockers and ErrorExtra flat, all optional; a job
    // carries its blockers in Job.blockers, so Job.extra has none.
    let api = &c.objects["ApiError"];
    let extra = &c.objects["ErrorExtra"];
    assert_eq!(api.required, ["code", "detail"]);
    assert_eq!(api.optional[0], "blockers");
    assert_eq!(api.optional[1..], extra.optional);
    assert!(extra.required.is_empty() && !extra.fields.contains_key("blockers"));
    for (k, t) in &extra.fields {
        assert_eq!(api.fields.get(k), Some(t), "ApiError.{k}");
    }
    let job = &c.objects["Job"];
    assert_eq!(job.fields["extra"], "ErrorExtra");
    assert_eq!(job.fields["blockers"], "array<Blocker>");
}

/// SourceRow.prefix is the default among prefix_choices, null exactly when
/// there is no choice (a native or a blocked row).
#[test]
fn test_source_row_prefix_pairs_with_its_choices() {
    let samples = all_samples();
    let row = samples.iter().find(|s| s.name == "SourceRow").unwrap();
    for v in [&row.full, &row.minimal] {
        let choices = v["prefix_choices"].as_array().unwrap();
        let prefix = &v["prefix"];
        assert_eq!(choices.is_empty(), prefix.is_null(), "{v}");
        assert!(prefix.is_null() || choices.contains(prefix), "{v}");
    }
    let c = contract();
    let spec = &c.objects["SourceRow"];
    assert!(spec.nullable.iter().any(|f| f == "prefix"));
}

#[test]
fn test_client_objects_refuse_unknown_keys() {
    let c = contract();
    let mut checked = 0;
    for s in all_samples() {
        let emitter = c.objects[s.name].emitter.as_deref();
        if !matches!(emitter, Some("client" | "both")) {
            continue;
        }
        for v in [&s.full, &s.minimal] {
            (s.decode)(v).unwrap_or_else(|e| panic!("{}: {e}", s.name));
            let mut more = v.clone();
            more.as_object_mut()
                .unwrap()
                .insert("zz_unknown".into(), Value::from(1));
            assert!(
                (s.decode)(&more).is_err(),
                "{} reads an unknown key",
                s.name
            );
        }
        checked += 1;
    }
    assert!(checked > 40, "{checked} client objects");
}

/// A field a client reads takes a value of a newer service and keeps the
/// text; a request refuses it. Walks every enum field of every object.
#[test]
fn test_every_enum_field_a_client_reads_takes_an_unknown_value() {
    covers!("F-QLT-04");
    let c = contract();
    let mut read = 0;
    let mut refused = 0;
    for s in all_samples() {
        let object = &c.objects[s.name];
        let request = matches!(object.emitter.as_deref(), Some("client" | "both"));
        let client = object.readers.iter().any(|r| r == "client");
        for (field, ty) in &object.fields {
            let inner = ty.strip_prefix("array<").and_then(|t| t.strip_suffix('>'));
            let name = inner.unwrap_or(ty);
            // A request's confirm list is read item by item as text, and
            // an item that is none answers invalid (R-GAM-26).
            let text = request && field == "confirm";
            if !(c.enums.contains_key(name) || name == "Code") || text {
                continue;
            }
            let new = Value::from("zz_new_value");
            let mut v = s.full.clone();
            v[field] = if inner.is_some() {
                Value::Array(vec![new])
            } else {
                new
            };
            let got = (s.decode)(&v);
            if request {
                assert!(got.is_err(), "{}.{field} takes an unknown value", s.name);
                refused += 1;
            } else if client {
                assert_eq!(got, Ok(()), "{}.{field}", s.name);
                read += 1;
            }
        }
    }
    assert!(read > 40 && refused > 10, "{read} {refused}");
}

#[test]
fn test_every_enum_matches_the_contract() {
    let rust: BTreeMap<&str, Value> = enum_values!(
        AccessState,
        AppImageState,
        ArtSlot,
        CallerKind,
        CheckGroup,
        CheckStatus,
        Confirm,
        DeviceKind,
        EntryStatus,
        FsKind,
        GameKind,
        GameSource,
        Hint,
        JobKind,
        JobState,
        LoginStart,
        LoginState,
        MoveHow,
        NoteCode,
        Origin,
        OwnSource,
        PlaceLeft,
        PlayStatus,
        PrefixMode,
        PreviewState,
        SaveAction,
        SaveScope,
        SessionKind,
        SessionStatus,
        Side,
        StartAnswer,
        StreamKind,
        Surface,
        TrayLoad,
        UninstallKey,
        UninstallState,
        UninstallWhy,
        VaultStatus,
        WebPage,
    )
    .into_iter()
    // The stream's, shared with the host contract.
    .chain([
        ("Codec", to_value(host::Codec::ALL).unwrap()),
        ("ProbeCause", to_value(host::ProbeCause::ALL).unwrap()),
        ("StreamPhase", to_value(host::StreamPhase::ALL).unwrap()),
        // The launch helper's, shared with the session files contract.
        (
            "LaunchState",
            serde_json::to_value(podstage_proto::session_files::LaunchState::ALL).unwrap(),
        ),
    ])
    .collect();
    let c = contract();
    let file: BTreeMap<&str, Value> = c
        .enums
        .iter()
        .map(|(k, v)| (k.as_str(), serde_json::to_value(v).unwrap()))
        .collect();
    assert_eq!(rust, file);
}

fn rust_routes() -> Vec<RouteSpec> {
    ROUTES
        .iter()
        .map(|r| serde_json::from_value(serde_json::to_value(r).unwrap()).unwrap())
        .collect()
}

/// Path segments with every capture as `{}`.
pub(crate) fn shape(path: &str) -> Vec<String> {
    path.split('/')
        .map(|s| {
            if s.starts_with('{') {
                "{}".to_owned()
            } else {
                s.to_owned()
            }
        })
        .collect()
}

/// Two patterns of one method that one request path could match.
fn overlap(a: &str, b: &str) -> bool {
    let (a, b) = (shape(a), shape(b));
    a.len() == b.len()
        && a.iter()
            .zip(&b)
            .all(|(x, y)| x == y || x == "{}" || y == "{}")
}

#[test]
fn test_routes_table_equals_the_contract() {
    covers!("T-API-24", "T-AUT-01", "T-API-22");
    let c = contract();
    let file: Vec<RouteSpec> = c
        .routes
        .iter()
        .cloned()
        .map(|mut r| {
            r.note = None;
            r
        })
        .collect();
    let rust = rust_routes();
    for (i, (f, r)) in file.iter().zip(&rust).enumerate() {
        assert_eq!(f, r, "route {i}");
    }
    assert_eq!(file.len(), rust.len());

    let mut ids = BTreeSet::new();
    for (i, a) in rust.iter().enumerate() {
        assert!(ids.insert(a.id.as_str()), "{} twice", a.id);
        for b in &rust[i + 1..] {
            assert!(
                a.method != b.method || !overlap(&a.path, &b.path),
                "{} and {} match the same request",
                a.id,
                b.id
            );
        }
    }

    // T-AUT-01: the routes without a token are exactly these.
    let open: BTreeSet<(&str, &str)> = rust
        .iter()
        .filter(|r| r.caller == "open")
        .map(|r| (r.method.as_str(), r.path.as_str()))
        .collect();
    let want: BTreeSet<(&str, &str)> = [
        ("GET", "/api/v1/hello"),
        ("GET", "/login"),
        ("GET", "/local"),
        ("GET", "/i/{code}"),
        ("GET", "/static/{name}"),
        ("GET", "/static/{dir}/{name}"),
        ("GET", "/static/{dir}/{sub}/{name}"),
        ("GET", "/client/podstage.AppImage"),
        ("GET", "/client/podstage-client.AppImage"),
        ("GET", "/client"),
        ("GET", "/i/{code}/install.sh"),
        ("GET", "/i/{code}/client"),
        ("POST", "/api/v1/auth/pair"),
        ("POST", "/api/v1/auth/request"),
        ("POST", "/api/v1/auth/request/poll"),
        ("POST", "/api/v1/auth/request/cancel"),
    ]
    .into_iter()
    .collect();
    assert_eq!(open, want);

    let local: BTreeSet<&str> = rust
        .iter()
        .filter(|r| r.caller == "local")
        .map(|r| r.id.as_str())
        .collect();
    assert_eq!(
        local,
        BTreeSet::from([
            "sandboxes.host_login_prepare",
            "sandboxes.host_login_finish",
            "sandboxes.host_login_run",
            "sandboxes.move_root",
            "setup.fix_run",
            "setup.uninstall_run",
            "settings.quit",
            "settings.appimage_place",
        ])
    );
    // Nothing but the unix socket gets a local ticket.
    let socket: BTreeSet<&str> = rust
        .iter()
        .filter(|r| r.caller == "socket")
        .map(|r| r.id.as_str())
        .collect();
    assert_eq!(socket, BTreeSet::from(["auth.local_ticket"]));

    let by_id: BTreeMap<&str, &RouteSpec> = rust.iter().map(|r| (r.id.as_str(), r)).collect();
    for r in &rust {
        assert_eq!(r.body == "none", r.method == "GET", "{}: body", r.id);
        assert_eq!(
            r.body == "image",
            r.id == "games.art_store",
            "{}: body",
            r.id
        );
        assert_eq!(r.media == "json", r.response.is_some(), "{}: media", r.id);
        if let Some(lane) = &r.lane {
            assert_eq!(r.response.as_deref(), Some("JobStarted"), "{}", r.id);
            assert_eq!(r.status, 202, "{}", r.id);
            assert_ne!(r.method, "GET", "{}: a GET starts no job", r.id);
            let result = r.result.as_deref().unwrap();
            let read = by_id[r.read.as_deref().unwrap()];
            assert_eq!(read.method, "GET", "{}", r.id);
            if read.id != "jobs.get" {
                assert_eq!(read.response.as_deref(), Some(result), "{}", r.id);
            }
            assert!(
                lane != "session:<sid>" || r.request.is_some() || r.path.contains("{sid}"),
                "{}: a session lane needs the sandbox",
                r.id
            );
        } else {
            assert!(r.result.is_none() && r.read.is_none(), "{}", r.id);
            assert!(r.job_codes.is_empty(), "{}", r.id);
            assert_ne!(r.status, 202, "{}", r.id);
        }
    }
    // T-API-22: the update check asks the release server, so it is no GET.
    assert_eq!(by_id["setup.update"].method, "POST");
    // A GET /api/ route decodes its query: an unknown parameter is invalid.
    for r in &rust {
        if r.method == "GET" && r.path.starts_with("/api/") {
            assert!(r.codes.iter().any(|c| c == "invalid"), "{}: invalid", r.id);
        }
    }

    let kinds: Vec<&str> = rust
        .iter()
        .filter(|r| r.lane.is_some())
        .map(|r| r.id.as_str())
        .collect();
    let rust_kinds = serde_json::to_value(api::JobKind::ALL).unwrap();
    assert_eq!(rust_kinds, serde_json::to_value(&kinds).unwrap());
}

/// Codes level 2 keeps in `Code` without answering them on any route.
const NOT_ANSWERED: &[Code] = &[Code::ConversionUnsaved];

/// Codes that only name why a batch row was skipped (`BatchSkip.code`).
const ROW_CODES: &[Code] = &[Code::Duplicate, Code::WriteFailed, Code::PrefixNotCopied];

#[test]
fn test_every_route_names_only_known_codes() {
    covers!("F-SES-07");
    let c = contract();
    let file: BTreeMap<&str, u16> = c.codes.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let rust: BTreeMap<&str, u16> = Code::ALL
        .iter()
        .map(|c| (c.as_str(), c.http_status()))
        .collect();
    assert_eq!(file, rust, "codes and their statuses");

    let mut used: BTreeSet<&str> = BTreeSet::new();
    for r in &c.routes {
        for list in [&r.codes, &r.job_codes] {
            let set: BTreeSet<&str> = list.iter().map(String::as_str).collect();
            assert_eq!(set.len(), list.len(), "{}: a code twice", r.id);
            for code in list {
                assert!(rust.contains_key(code.as_str()), "{}: unknown {code}", r.id);
                used.insert(code);
            }
        }
    }

    let common: Vec<&str> = api::COMMON_CODES.iter().map(|c| c.as_str()).collect();
    assert_eq!(c.common_codes, common);
    let blockers: Vec<(&str, Vec<Value>)> = api::BLOCKERS
        .iter()
        .map(|(code, answers)| {
            let a = answers.iter().map(|a| serde_json::to_value(a).unwrap());
            (code.as_str(), a.collect())
        })
        .collect();
    let file_blockers: Vec<(&str, Vec<Value>)> = c
        .blocker_codes
        .iter()
        .map(|(k, v)| {
            (
                k.as_str(),
                v.iter().map(|s| Value::from(s.as_str())).collect(),
            )
        })
        .collect();
    let mut sorted = blockers.clone();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    assert_eq!(file_blockers, sorted);

    used.extend(common);
    used.extend(blockers.iter().map(|b| b.0));
    for code in Code::ALL {
        let named = used.contains(code.as_str());
        let answered = !NOT_ANSWERED.contains(code) && !ROW_CODES.contains(code);
        assert_eq!(
            named,
            answered,
            "{}: named by a route, the common codes or the blockers exactly when answered",
            code.as_str()
        );
    }
    let notes = c.notes.join(" ");
    for code in NOT_ANSWERED.iter().chain(ROW_CODES) {
        assert!(
            notes.contains(code.as_str()),
            "the notes name {}",
            code.as_str()
        );
    }
}

/// Source files of the level 2 types.
const SOURCES: &[(&str, &str)] = &[
    ("codes.rs", include_str!("../src/codes.rs")),
    ("api/mod.rs", include_str!("../src/api/mod.rs")),
    ("api/routes.rs", include_str!("../src/api/routes.rs")),
    (
        "api/routes_manage.rs",
        include_str!("../src/api/routes_manage.rs"),
    ),
    ("api/jobs.rs", include_str!("../src/api/jobs.rs")),
    ("api/open.rs", include_str!("../src/api/open.rs")),
    ("api/auth.rs", include_str!("../src/api/auth.rs")),
    ("api/devices.rs", include_str!("../src/api/devices.rs")),
    ("api/play.rs", include_str!("../src/api/play.rs")),
    ("api/sandboxes.rs", include_str!("../src/api/sandboxes.rs")),
    ("api/games.rs", include_str!("../src/api/games.rs")),
    (
        "api/games_sources.rs",
        include_str!("../src/api/games_sources.rs"),
    ),
    (
        "api/games_files.rs",
        include_str!("../src/api/games_files.rs"),
    ),
    ("api/saves.rs", include_str!("../src/api/saves.rs")),
    ("api/setup.rs", include_str!("../src/api/setup.rs")),
    ("api/settings.rs", include_str!("../src/api/settings.rs")),
];

#[test]
fn test_no_stream_implementation_names() {
    let banned: Vec<String> = ["sun", "moon"]
        .iter()
        .map(|p| format!("{p}shine"))
        .collect();
    let mut texts = vec![("client-v2.json", CONTRACT)];
    texts.extend_from_slice(SOURCES);
    for (file, text) in texts {
        let low = text.to_lowercase();
        for b in &banned {
            assert!(!low.contains(b.as_str()), "{file} names {b}");
        }
    }
    // Fields that only described the stream server are not carried.
    let gone = [
        "backend",
        "pin",
        "paired",
        "pairings",
        "quality",
        "credentials",
        "web_port",
        "stream_name",
        "stream_port",
        "mo2_window",
    ];
    let c = contract();
    for (name, o) in &c.objects {
        for f in o.fields.keys() {
            // The head's PIN pairing carries one; a session's quality is
            // the streamer's figures.
            let pin = name == "PinRequest" && f == "pin";
            let figures = name == "SessionEntry" && f == "quality";
            assert!(pin || figures || !gone.contains(&f.as_str()), "{name}.{f}");
        }
    }
    for r in &c.routes {
        for g in ["pair", "connect", "quality", "credentials", "gamepad"] {
            // play.connect: what Moonlight adds and opens (design 6.16).
            let kept = ["auth.pair", "devices.pair", "play.connect"].contains(&r.id.as_str());
            let hit = r.path.split('/').any(|s| s.contains(g)) && !kept;
            assert!(!hit, "{} {}", r.id, r.path);
        }
    }
}
