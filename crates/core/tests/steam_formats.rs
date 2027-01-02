//! Steam's file formats against the recordings in `tests/golden`: text
//! VDF splices, binary VDF round trips, app manifests, the refusal of input
//! that does not parse and of writes that would not parse back. The
//! properties over generated documents are in `support/properties.rs`.

#[path = "support/properties.rs"]
mod properties;
#[path = "support/vdf_gen.rs"]
mod vdf_gen;

use std::collections::BTreeSet;
use std::fmt::Debug;
use std::path::Path;

use podstage_core::error::Result;
use podstage_core::steam::binvdf::{self, BinDoc, Field, Value};
use podstage_core::steam::{acf, vdf};
use podstage_proto::Code;
use podstage_testkit::{covers, golden};
use serde_json::Value as Json;

use crate::recordings::{
    HOST_CFG, SANDBOX_CFG, dirs, doc, files, json, read, replay_mirror, replay_set, text,
};

use crate::recordings;

fn crlf_only(bytes: &[u8]) -> bool {
    (0..bytes.len()).all(|i| bytes[i] != b'\n' || (i > 0 && bytes[i - 1] == b'\r'))
}

#[test]
fn test_splices_match_the_recordings() {
    covers!("R-PRV-08", "F-GAM-08");
    let mut cases = 0;
    for case in dirs(&golden::path("vdf_splice")) {
        let name = case.file_name().unwrap().to_string_lossy().into_owned();
        // Every recorded file parses; the cut host file is the refusal case.
        for file in files(&case, ".vdf") {
            if !(name == "unparsable" && file.ends_with(Path::new("input").join(HOST_CFG))) {
                doc(&read(&file));
            }
        }
        let input = read(&case.join("input").join(SANDBOX_CFG));
        let want = read(&case.join("expected").join(SANDBOX_CFG));
        let result = json(&case.join("expected/result.json"));
        let (out, changed) = if name.starts_with("set-") {
            let args = json(&case.join("input/args.json"));
            (replay_set(&input, &args), result["changed"] == true)
        } else {
            let changed =
                result["mirror"]["changed"] == true || result["compat_default_set"] == true;
            (replay_mirror(&input, &want), changed)
        };
        assert_eq!(out != input, changed, "{name}");
        if name == "crlf" {
            // The recording was written in text mode and holds LF only; a
            // splice keeps the file's CRLF.
            assert!(
                crlf_only(&input) && crlf_only(&out),
                "{name}: {}",
                text(&out)
            );
            assert_eq!(text(&out).replace("\r\n", "\n"), text(&want), "{name}");
        } else {
            assert_eq!(text(&out), text(&want), "{name}");
            assert_eq!(out, want, "{name}");
        }
        cases += 1;
    }
    assert_eq!(cases, 10);
}

#[test]
fn test_duplicate_keys_set_the_first_and_remove_all() {
    let bytes = b"\"Mapping\"\n{\n\t\"1001\"\n\t{\n\t\t\"name\"\t\t\"GE-Proton9-20\"\n\t}\n\t\"Name\"\t\t\"a\"\n\t\"1001\"\n\t{\n\t\t\"name\"\t\t\"proton_experimental\"\n\t}\n\t\"other\"\t\t\"b\"\n\t\"NAME\"\t\t\"c\" \"name\" \"d\"\n}\n\"mapping\"\n{\n\t\"name\"\t\t\"e\"\n}\n";
    let doc = doc(bytes);
    // A lookup reads the first match, in any spelling, in the first block.
    assert_eq!(doc.get(&["MAPPING", "name"]), Some("a"));
    assert_eq!(doc.get(&["mapping", "1001", "NAME"]), Some("GE-Proton9-20"));
    // set changes that first match; the others stay.
    let out = doc.set(&["mapping", "NAME"], "z").unwrap();
    assert_eq!(text(&out), text(bytes).replacen("\"a\"", "\"z\"", 1));
    // remove drops every match of the block, in every spelling, on lines
    // of their own or sharing one; the second `mapping` block is no part
    // of the path.
    let out = doc.remove(&["Mapping", "name"]);
    let want = "\"Mapping\"\n{\n\t\"1001\"\n\t{\n\t\t\"name\"\t\t\"GE-Proton9-20\"\n\t}\n\t\"1001\"\n\t{\n\t\t\"name\"\t\t\"proton_experimental\"\n\t}\n\t\"other\"\t\t\"b\"\n}\n\"mapping\"\n{\n\t\"name\"\t\t\"e\"\n}\n";
    assert_eq!(text(&out), want);
    let out = doc.remove(&["Mapping", "1001"]);
    let want = "\"Mapping\"\n{\n\t\"Name\"\t\t\"a\"\n\t\"other\"\t\t\"b\"\n\t\"NAME\"\t\t\"c\" \"name\" \"d\"\n}\n\"mapping\"\n{\n\t\"name\"\t\t\"e\"\n}\n";
    assert_eq!(text(&out), want);
    let after = recordings::doc(&out);
    assert_eq!(after.get(&["Mapping", "1001", "name"]), None);
    // A second removal is a no-op.
    assert_eq!(after.remove(&["Mapping", "1001"]), out);
}

#[test]
fn test_pairs_keep_every_duplicate_with_its_span_and_insert_before_the_brace() {
    let bytes = b"\"root\"\n{\n\t\"group\"\t\t\"a\"\n\t\"Group\"\n\t{\n\t\t\"id\"\t\t\"7\"\n\t}\n\t\"group\"\t\t\"b\\\"c\"\n}\n";
    let doc = doc(bytes);
    let at = |p: &vdf::Pair| text(&bytes[p.span()]);
    assert_eq!(doc.pairs(&[]).unwrap().len(), 1);
    // Every pair of the block in file order, duplicates in any spelling.
    let pairs = doc.pairs(&["ROOT"]).unwrap();
    let keys: Vec<&str> = pairs.iter().map(|p| p.key()).collect();
    assert_eq!(keys, ["group", "Group", "group"]);
    // A value spans its quotes and reads unescaped; a block spans its braces.
    assert_eq!(pairs[0].text(), Some("a"));
    assert_eq!(at(&pairs[0]), "\"a\"");
    assert_eq!(pairs[2].text(), Some("b\"c"));
    assert_eq!(at(&pairs[2]), "\"b\\\"c\"");
    assert!(pairs[0].pairs().is_none());
    assert_eq!(pairs[1].text(), None);
    assert_eq!(at(&pairs[1]), "{\n\t\t\"id\"\t\t\"7\"\n\t}");
    let inner = pairs[1].pairs().unwrap();
    assert_eq!(inner[0].key(), "id");
    assert_eq!(at(&inner[0]), "\"7\"");
    // A path resolves to the first match, here a value: no block.
    assert!(doc.pairs(&["root", "group"]).is_none());

    // The text goes in as given, right before the block's closing brace.
    let out = doc
        .insert_before_close(&["Root"], b"\t\"new\"\t\t\"x\"\n")
        .unwrap();
    let want = text(bytes).replace("\"b\\\"c\"\n}", "\"b\\\"c\"\n\t\"new\"\t\t\"x\"\n}");
    assert_eq!(text(&out), want);
    assert_eq!(recordings::doc(&out).get(&["root", "new"]), Some("x"));
    let out = doc.insert_before_close(&["root", "group "], b"x");
    assert!(out.is_none(), "no such block");
    assert!(doc.insert_before_close(&["root", "group"], b"x").is_none());
    assert!(doc.insert_before_close(&[], b"x").is_none());
}

#[track_caller]
fn assert_invalid<T: Debug>(result: Result<T>, offset: usize) {
    let err = result.unwrap_err();
    assert_eq!(err.code, Code::Invalid, "{err}");
    assert_eq!(err.extra.get("offset"), Some(&Json::from(offset)), "{err}");
    assert!(err.detail.contains(&format!("at offset {offset}")), "{err}");
}

/// A refusal whose detail names `names` and does not hold `hides`.
#[track_caller]
fn assert_refused<T: Debug>(result: Result<T>, names: &str, hides: &str) {
    let err = result.unwrap_err();
    assert_eq!(err.code, Code::Invalid, "{err}");
    assert!(err.detail.contains(names), "{err}");
    assert!(!err.detail.contains(hides), "{err}");
}

#[test]
fn test_set_refuses_what_it_cannot_write() {
    let bytes = b"\"Store\"\n{\n\t\"Tool\"\t\t\"GE-Proton9-20\"\n\t\"Steam\"\n\t{\n\t}\n}\n";
    let doc = doc(bytes);
    let tool = "proton_experimental";
    assert_refused(doc.set(&[], tool), "empty path", "proton");
    assert_refused(doc.set(&["Store", "Steam"], tool), "Store/Steam", "proton");
    let through = doc.set(&["Store", "Tool", "name"], tool);
    assert_refused(through, "Store/Tool/name", "proton");
    // Steam's reader ends a token at a NUL and rewrites the file from what
    // it read.
    let nul = doc.set(&["Store", "Steam", "name"], "proton\0experimental");
    assert_refused(nul, "Store/Steam/name", "proton");
    let nul = doc.set(&["Store", "Ste\0am", "name"], tool);
    assert_refused(nul, "Store/Ste\\0am/name", "proton");
    // 64 blocks and a value fit, one block more does not.
    let keys: Vec<String> = (0..66).map(|i| format!("k{i}")).collect();
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let deepest = doc.set(&keys[..65], tool).unwrap();
    assert_eq!(recordings::doc(&deepest).get(&keys[..65]), Some(tool));
    assert_refused(doc.set(&keys, tool), &keys.join("/"), "proton");
    // Ok with the input as it was only when the value holds already.
    assert_eq!(doc.set(&["store", "TOOL"], "GE-Proton9-20").unwrap(), bytes);
}

#[test]
fn test_unparsable_input_is_an_error_and_never_rewritten() {
    covers!("T-GAM-10", "R-GAM-20");
    let golden = golden::root();
    // Recorded: a host config.vdf cut inside its blocks.
    let host = read(&golden.join("vdf_splice/unparsable/input").join(HOST_CFG));
    assert_invalid(vdf::Doc::parse(&host), host.len());
    // Recorded: a shortcuts.vdf that is no binary KeyValues, left as it was.
    let case = golden.join("shortcuts/unreadable");
    let rel = "tree/sessions/stream-a/.local/share/Steam/userdata/12345678/config/shortcuts.vdf";
    let bytes = read(&case.join("input").join(rel));
    assert_eq!(bytes, read(&case.join("expected").join(rel)));
    let err = binvdf::parse(&bytes).unwrap_err();
    // The recorded skip line of the sync carries this wording.
    assert!(
        err.detail.contains("unterminated string at offset 12"),
        "{err}"
    );
    assert_invalid(binvdf::parse(&bytes), 12);

    let texts: &[(&[u8], usize)] = &[
        (b"\"a\"\n{\n}\n}\n", 8),             // a second closing brace
        (b"\"a\"\n{\n\t\"b\"\t\"c\n}\n", 11), // a value without its closing quote
        (b"\"a\"\n{\n}\ngarbage\n", 8),       // bytes after the last block
        (b"\"a\"\n{\n\t\"b\"\n}\n", 11),      // a key without value
        (b"\"a\"\n{\n\t{\n}\n}\n", 7),        // a block without key
        (b"\"a\" / \"b\"", 4),                // a lone slash
        (b"\"a\"\n{\n\t\"b\"\t\"c\"\n", 15),  // the end inside a block
        (b"\"a\"", 3),                        // the end after a key
        (b"\"a\" \"b\\", 4),                  // an escape at the end
        (b"\xef\xbb\xbf\"a\" \"b\"", 0),      // a byte order mark
    ];
    for (bytes, offset) in texts {
        assert_invalid(vdf::Doc::parse(bytes), *offset);
    }
    let nested = |n: usize| [b"\"k\"{".repeat(n), b"}".repeat(n)].concat();
    assert!(vdf::Doc::parse(&nested(64)).is_ok());
    assert_invalid(vdf::Doc::parse(&nested(65)), 64 * 4 + 3);
    assert_invalid(
        acf::Manifest::parse(b"\"AppState\"\n{\n\t\"appid\"\t\t\"1001\"\n"),
        30,
    );

    let binaries: &[(&[u8], usize)] = &[
        (b"", 0),                          // no closing byte
        (b"\x00a\x00\x08", 4),             // the top level not closed
        (b"\x08\x00", 1),                  // bytes after the top level
        (b"\x02a\x00\x01\x02", 3),         // a 32-bit field cut short
        (b"\x07a\x00\x01\x02\x03\x04", 3), // a 64-bit field cut short
        (b"\x05a\x00\x08", 0),             // an unknown type
        (b"\x01a", 1),                     // a key without its end
        (b"\x01a\x00b", 3),                // a string without its end
    ];
    for (bytes, offset) in binaries {
        assert_invalid(binvdf::parse(bytes), *offset);
    }
    let maps = |n: usize| [b"\x00k\x00".repeat(n), b"\x08".repeat(n + 1)].concat();
    assert!(binvdf::parse(&maps(32)).is_ok());
    assert_invalid(binvdf::parse(&maps(33)), 33 * 3);

    // A cut file never panics; cut inside its top block it is an error.
    let mut seen = BTreeSet::new();
    let recorded = files(&golden, ".vdf")
        .into_iter()
        .chain(files(&golden, ".acf"));
    for file in recorded {
        let bytes = read(&file);
        if !seen.insert(bytes.clone()) {
            continue;
        }
        if file.ends_with("shortcuts.vdf") {
            let whole = binvdf::parse(&bytes).is_ok();
            for n in 0..bytes.len() {
                let cut = binvdf::parse(&bytes[..n]);
                assert!(!whole || cut.is_err(), "{} cut at {n}", file.display());
            }
            continue;
        }
        // The span of the top block, for a file that parses.
        let top = vdf::Doc::parse(&bytes).ok().map(|_| {
            let open = bytes.iter().position(|&c| c == b'{').unwrap();
            (open, bytes.iter().rposition(|&c| c == b'}').unwrap())
        });
        for n in 0..bytes.len() {
            let cut = vdf::Doc::parse(&bytes[..n]);
            let inside = top.is_some_and(|(open, close)| open < n && n <= close);
            assert!(!inside || cut.is_err(), "{} cut at {n}", file.display());
        }
    }
}

/// Every type tag of a document, by its variant name.
fn tags(fields: &[Field], out: &mut BTreeSet<&'static str>) {
    for field in fields {
        let tag = match &field.value {
            Value::Map(inner) => {
                tags(inner, out);
                "map"
            }
            Value::Str(_) => "str",
            Value::Int32(_) => "int32",
            Value::Float32(_) => "float32",
            Value::UInt64(_) => "uint64",
            Value::Int64(_) => "int64",
        };
        out.insert(tag);
    }
}

#[test]
fn test_binvdf_round_trip_is_byte_identical() {
    covers!("R-GAM-20");
    let mut seen = BTreeSet::new();
    let mut parsed = 0;
    for file in files(&golden::root(), "shortcuts.vdf") {
        let bytes = read(&file);
        if file.to_string_lossy().contains("/shortcuts/unreadable/") {
            assert!(binvdf::parse(&bytes).is_err(), "{}", file.display());
            continue;
        }
        let doc = binvdf::parse(&bytes).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        assert_eq!(doc.to_bytes().unwrap(), bytes, "{}", file.display());
        tags(&doc.root, &mut seen);
        parsed += 1;
    }
    assert_eq!(parsed, 3);
    // The foreign shortcut of the recordings carries every type there is.
    let all = ["float32", "int32", "int64", "map", "str", "uint64"];
    assert_eq!(seen, all.into_iter().collect());

    // A document built in code writes the layout Steam reads.
    let field = |key: &str, value| Field {
        key: key.as_bytes().to_vec(),
        value,
    };
    let entry = Value::Map(vec![
        field("appid", Value::Int32(0x9abc_def0)),
        field("appname", Value::Str(b"Demo Racer".to_vec())),
    ]);
    let built = BinDoc {
        root: vec![field("shortcuts", Value::Map(vec![field("0", entry)]))],
    };
    let wire = b"\x00shortcuts\x00\x000\x00\x02appid\x00\xf0\xde\xbc\x9a\x01appname\x00Demo Racer\x00\x08\x08\x08";
    assert_eq!(built.to_bytes().unwrap(), wire);
    assert_eq!(binvdf::parse(wire).unwrap(), built);
}

#[test]
fn test_binvdf_writer_refuses_what_parse_cannot_read() {
    let field = |key: &[u8], value| Field {
        key: key.to_vec(),
        value,
    };
    let shortcut = |entry| BinDoc {
        root: vec![field(
            b"shortcuts",
            Value::Map(vec![field(b"0", Value::Map(entry))]),
        )],
    };
    // A NUL ends the key or string on the wire: neither parse nor Steam
    // reads the file, and Steam rewrites it without the entries it lost.
    let key = shortcut(vec![field(
        b"app\0name",
        Value::Str(b"Demo Racer".to_vec()),
    )]);
    assert_refused(key.to_bytes(), "shortcuts/0/app\\0name", "Demo");
    let string = shortcut(vec![field(b"appname", Value::Str(b"Demo\0Racer".to_vec()))]);
    assert_refused(string.to_bytes(), "shortcuts/0/appname", "Demo");
    // 32 maps below the top level write and read back; 33 do not.
    let nested = |n: usize| {
        let mut value = Value::Str(b"Sample Quest".to_vec());
        for _ in 0..n {
            value = Value::Map(vec![field(b"k", value)]);
        }
        BinDoc {
            root: vec![field(b"k", value)],
        }
    };
    let deepest = nested(32);
    assert_eq!(
        binvdf::parse(&deepest.to_bytes().unwrap()).unwrap(),
        deepest
    );
    assert_refused(nested(33).to_bytes(), &["k"; 33].join("/"), "Sample");
}

#[test]
fn test_binvdf_reads_the_last_duplicate_and_sets_the_first() {
    covers!("R-GAM-20");
    let field = |key: &str, value: &str| Field {
        key: key.as_bytes().to_vec(),
        value: Value::Str(value.as_bytes().to_vec()),
    };
    let mut fields = vec![
        field("appname", "a"),
        field("Exe", "b"),
        field("appname", "c"),
    ];
    let str_of = |v: &str| Value::Str(v.as_bytes().to_vec());
    // Keys match byte for byte; a dict read from the file keeps the last.
    assert_eq!(binvdf::last(&fields, "appname"), Some(&str_of("c")));
    assert_eq!(binvdf::last(&fields, "exe"), None);
    binvdf::set(&mut fields, "appname", str_of("z"));
    binvdf::set(&mut fields, "icon", str_of("i"));
    let want = vec![
        field("appname", "z"),
        field("Exe", "b"),
        field("appname", "c"),
        field("icon", "i"),
    ];
    assert_eq!(fields, want);
}

/// The reference reading of `key`: the first `"key"\s+"([^"]+)"` in the
/// text.
fn first_match(text: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut from = 0;
    while let Some(i) = text[from..].find(&needle) {
        let rest = &text[from + i + needle.len()..];
        let value = rest.trim_start();
        if value.len() < rest.len()
            && let Some(v) = value.strip_prefix('"')
            && let Some(end) = v.find('"')
            && end > 0
        {
            return Some(v[..end].to_owned());
        }
        from += i + 1;
    }
    None
}

fn manifest(root: &str, fields: &[(&str, &str)]) -> Vec<u8> {
    let lines: String = fields
        .iter()
        .map(|(k, v)| format!("\t\"{k}\"\t\t\"{v}\"\n"))
        .collect();
    format!("\"{root}\"\n{{\n{lines}}}\n").into_bytes()
}

#[test]
fn test_acf_fields() {
    covers!("R-PRV-02");
    let full = b"\"AppState\"\n{\n\t\"appid\"\t\t\"1001\"\n\t\"Universe\"\t\t\"1\"\n\t\"name\"\t\t\"Example Game\"\n\t\"StateFlags\"\t\t\"1026\"\n\t\"installdir\"\t\t\"Example Game\"\n\t\"buildid\"\t\t\"4294967296\"\n\t\"InstalledDepots\"\n\t{\n\t\t\"1002\"\n\t\t{\n\t\t\t\"manifest\"\t\t\"111\"\n\t\t}\n\t}\n}\n";
    let m = acf::Manifest::parse(full).unwrap();
    let want = acf::Manifest {
        appid: Some(1001),
        name: "Example Game".into(),
        installdir: "Example Game".into(),
        buildid: 4_294_967_296,
        public_branch: true,
        state_flags: 1026,
        size_on_disk: None,
    };
    assert_eq!(m, want);

    let parse = |root: &str, fields: &[(&str, &str)]| {
        acf::Manifest::parse(&manifest(root, fields)).unwrap()
    };
    // A missing or empty name reads as the install folder.
    let m = parse(
        "AppState",
        &[("appid", "1002"), ("installdir", "Demo Racer")],
    );
    assert_eq!(
        (m.name.as_str(), m.installdir.as_str()),
        ("Demo Racer", "Demo Racer")
    );
    let m = parse("AppState", &[("name", ""), ("installdir", "Demo Racer")]);
    assert_eq!(m.name, "Demo Racer");
    // A number that is missing or no number reads as 0; blanks around one
    // are read past.
    let m = parse(
        "AppState",
        &[("installdir", "Sample Quest"), ("buildid", "12a")],
    );
    assert_eq!((m.appid, m.buildid, m.state_flags), (None, 0, 0));
    let m = parse(
        "AppState",
        &[("appid", "x"), ("StateFlags", " 4 "), ("buildid", "")],
    );
    assert_eq!((m.appid, m.buildid, m.state_flags), (None, 0, 4));
    // Keys in any case, as Steam reads them.
    let m = parse(
        "appstate",
        &[
            ("AppID", "1003"),
            ("InstallDir", "Sample Quest"),
            ("STATEFLAGS", "6"),
        ],
    );
    assert_eq!(
        (m.appid, m.installdir.as_str(), m.state_flags),
        (Some(1003), "Sample Quest", 6)
    );
    // No install folder: an empty one, which every caller skips.
    let m = parse("AppState", &[("appid", "1004")]);
    assert_eq!((m.name.as_str(), m.installdir.as_str()), ("", ""));
    assert_eq!(
        parse("UserConfig", &[("installdir", "Demo Racer")]).installdir,
        ""
    );

    // Every recorded manifest reads as the reference reads it.
    let recorded = files(&golden::root(), ".acf");
    assert!(recorded.len() > 10);
    for file in recorded {
        let bytes = read(&file);
        let src = text(&bytes);
        let m = acf::Manifest::parse(&bytes).unwrap();
        let installdir = first_match(&src, "installdir").unwrap_or_default();
        let number = |key: &str| first_match(&src, key).and_then(|v| v.parse().ok());
        assert_eq!(m.installdir, installdir, "{}", file.display());
        assert_eq!(
            m.name,
            first_match(&src, "name").unwrap_or(installdir),
            "{}",
            file.display()
        );
        assert_eq!(
            m.buildid,
            number("buildid").unwrap_or(0),
            "{}",
            file.display()
        );
        assert_eq!(u64::from(m.state_flags), number("StateFlags").unwrap_or(0));
        // Callers name an app by its file name; the recorded field agrees.
        let stem = file.file_stem().unwrap().to_string_lossy().into_owned();
        assert_eq!(m.appid.map(|id| format!("appmanifest_{id}")), Some(stem));
        assert_eq!(m.appid.map(u64::from), number("appid"));
    }
}
