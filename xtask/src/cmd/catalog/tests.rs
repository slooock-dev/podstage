use super::*;
use crate::cmd::tree::Root;
use std::fs;
use std::path::PathBuf;

/// A repository root in a temp dir, removed on drop.
pub(super) struct Tree(pub(super) Root);

impl Tree {
    fn new(name: &str) -> Tree {
        Tree(Root::new(&format!("catalog-{name}")))
    }

    pub(super) fn put(&self, rel: &str, text: &str) -> &Tree {
        self.0.put(rel, text);
        self
    }

    fn check(&self) -> Result<(), String> {
        check(&self.0)
    }
}

const CATALOG: &str = "\"Start\" = \"Starten\"\n\"Hello {name}\" = \"Hallo {name}\"\n";

pub(super) fn base(name: &str) -> Tree {
    let t = Tree::new(name);
    t.put("i18n/de.toml", CATALOG).put(
        "crates/core/src/a.rs",
        "fn f(l: Lang) { tr(l, \"Start\", &[]); tr(l, \"Hello {name}\", &[(\"name\", n)]); }\n",
    );
    t
}

#[test]
fn test_catalog_check_rules() {
    // A consistent tree passes.
    let t = base("ok");
    t.check().unwrap();

    // Rule 1: the catalog must parse.
    let t = base("parse");
    t.put("i18n/de.toml", "\"Start\" = \n");
    let err = t.check().unwrap_err();
    assert!(err.contains("de.toml"), "{err}");

    // Rule 2: no em-dash or en-dash in a key or a value.
    for (key, value) in [
        ("A \u{2014} b", "A b"),
        ("A b", "A \u{2013} b"),
        ("A b", "A \u{2014} b"),
    ] {
        let t = Tree::new("dash");
        t.put("i18n/de.toml", &format!("\"{key}\" = \"{value}\"\n"));
        let err = t.check().unwrap_err();
        assert!(err.contains("dash"), "{err}");
    }

    // Rule 3: the placeholder sets of key and value are equal.
    let t = base("ph");
    t.put(
        "i18n/de.toml",
        "\"Hello {name}\" = \"Hallo {who}\"\n\"Start\" = \"Starten\"\n",
    );
    let err = t.check().unwrap_err();
    assert!(
        err.contains("placeholder") && err.contains("Hello {name}"),
        "{err}"
    );
    let t = base("ph-order");
    t.put(
        "i18n/de.toml",
        "\"{a} of {b}\" = \"{b} von {a}\"\n\"Start\" = \"Starten\"\n\"Hello {name}\" = \"Hallo {name}\"\n",
    );
    t.put(
        "crates/core/src/b.rs",
        "const K: &str = tr_key!(\"{a} of {b}\");\n",
    );
    t.check().unwrap();

    // Rule 4: every key used under crates/ has an entry (tr and tr_key!).
    let t = base("used-rs");
    t.put(
        "crates/cli/src/b.rs",
        "fn g() { let k = tr_key!(\"Missing one\"); }\n",
    );
    let err = t.check().unwrap_err();
    assert!(err.contains("Missing one"), "{err}");
    let t = base("used-rs2");
    t.put(
        "crates/cli/src/b.rs",
        "fn g(l: Lang) { tr(\n    l,\n    \"Missing two\",\n    &[],\n); }\n",
    );
    let err = t.check().unwrap_err();
    assert!(err.contains("Missing two"), "{err}");

    // Rule 4 on web/: t(), tk() texts through K().
    let t = base("used-web");
    t.put(
        "web/js/p.mjs",
        "const a = t(\"Start\");\nconst b = K('Web missing');\n",
    );
    let err = t.check().unwrap_err();
    assert!(
        err.contains("Web missing") && !err.contains("\"Start\""),
        "{err}"
    );

    // A missing web/ folder passes.
    base("no-web").check().unwrap();

    // Rule 5: no entry is unused.
    let t = base("unused");
    t.put(
        "i18n/de.toml",
        &format!("{CATALOG}\"Never used\" = \"Nie benutzt\"\n"),
    );
    let err = t.check().unwrap_err();
    assert!(
        err.contains("Never used") && err.contains("unused"),
        "{err}"
    );
    // A key used only from web/ counts as used.
    t.put("web/js/p.mjs", "t(\"Never used\");\n");
    t.check().unwrap();
}

#[test]
fn test_catalog_check_reads_key_literal_forms() {
    let t = Tree::new("literals");
    t.put(
        "i18n/de.toml",
        "\"Line one\\nLine two\" = \"Eins\\nZwei\"\n\"Quote \\\" here\" = \"Anf\"\n\"Raw {x}\" = \"Roh {x}\"\n\"Joined text\" = \"Verbunden\"\n\"Web back`tick\" = \"W\"\n",
    );
    t.put(
        "crates/core/src/a.rs",
        "fn f(l: Lang) {\n    tr(l, \"Line one\\nLine two\", &[]);\n    tr(l, \"Quote \\\" here\", &[]);\n    tr(l, r#\"Raw {x}\"#, &[(\"x\", 1)]);\n    tr(l, \"Joined \\\n        text\", &[]);\n    tr(&lang_for(Some(')')), \"Joined text\", &[]);\n    fn tr(lang: Lang, key: &str, args: &[(&str, &str)]) {}\n    let _ = format!(\"tr(l, \\\"not a call\\\")\");\n}\n",
    );
    t.put(
        "web/js/p.mjs",
        "t(`Web back\\`tick`); format(\"No call\"); a.t(\"No call\");\n",
    );
    t.check().unwrap();
}

/// A regex literal that holds a quote opens no string: the call after it
/// on the same line is read, and its missing key fails.
#[test]
fn test_a_regex_with_a_quote_hides_no_call() {
    let t = base("regex");
    t.put(
        "web/js/p.mjs",
        "s.replace(/\"/g, \"\"); t(\"Web missing\");\n",
    );
    let err = t.check().unwrap_err();
    assert!(
        err.contains("without an entry") && err.contains("Web missing"),
        "{err}"
    );
}

/// A template that ends at the end of the file or holds an escape that
/// does not decode still has its placeholders read.
#[test]
fn test_a_broken_template_hides_no_call() {
    for (name, src) in [
        ("template-open", "x = `a${t(\"Web missing\")}b\n"),
        ("template-escape", "x = `\\u{zz}${t(\"Web missing\")}`;\n"),
    ] {
        let t = base(name);
        t.put("web/js/p.mjs", src);
        let err = t.check().unwrap_err();
        assert!(
            err.contains("without an entry") && err.contains("Web missing"),
            "{name}: {err}"
        );
    }
}

/// A lookup in English reaches no reader: its key counts as unused, also
/// behind `tr_key!`.
#[test]
fn test_a_lookup_in_english_is_no_use() {
    podstage_testkit::covers!("F-I18-04");
    for call in [
        "tr(\"en\", \"Never used\", &[]);",
        "tr(\"en\", crate::tr_key!(\"Never used\"), &[]);",
    ] {
        let t = base("english");
        t.put(
            "i18n/de.toml",
            &format!("{CATALOG}\"Never used\" = \"Nie benutzt\"\n"),
        );
        t.put("crates/core/src/b.rs", &format!("fn f() {{ {call} }}\n"));
        let err = t.check().unwrap_err();
        assert!(
            err.contains("unused") && err.contains("Never used"),
            "{err}"
        );
    }
}

fn keys(src: &str) -> Vec<String> {
    rust_keys(src).into_iter().collect()
}

#[test]
fn test_rust_keys_pins_call_forms() {
    // Comments stay silent.
    assert!(keys("// tr(l, \"a\", &[])\n").is_empty());
    assert!(keys("/* tr(l, \"a\", &[]) tr_key!(\"b\") */").is_empty());
    // A call split over several lines.
    assert_eq!(keys("tr(\n  l,\n  \"a\",\n  &[],\n)"), ["a"]);
    // Escaped quote, raw string, marker macro.
    assert_eq!(keys("tr(l, \"a\\\"b\", &[])"), ["a\"b"]);
    assert_eq!(keys("tr(l, r#\"a\"b\"#)"), ["a\"b"]);
    assert_eq!(keys("tr_key!(\"k\")"), ["k"]);
    // Text inside a string literal is not code.
    assert!(keys("let s = \"tr(l, \\\"a\\\")\";").is_empty());
    assert!(keys("let s = \"tr_key!(\\\"a\\\")\";").is_empty());
    // The definition is not a use.
    assert!(keys("fn tr(lang: Lang, key: &str, args: &[(&str, &str)]) {}").is_empty());
    // A `)` char literal in the first argument does not end the call.
    assert_eq!(keys("tr(&lang_for(Some(')')), \"a\", &[])"), ["a"]);
    assert_eq!(keys("tr(l('\\''), \"a\")"), ["a"]);
    // A second argument that is not a plain literal is no key.
    assert!(keys("tr(l, \"a\" + x, &[])").is_empty());
    assert!(keys("tr(l, key, &[])").is_empty());
    assert!(keys("tr(l, format!(\"a{}\", 1), &[])").is_empty());
    assert!(keys("tr_key!(\"a\" + x)").is_empty());
    assert!(keys("tr_key!(x)").is_empty());
}

/// The client and the launcher look up with `tr(lang, "key", args)` of
/// `podstage-sdlui`, `lang` being theirs: the key counts, a missing entry
/// fails.
#[test]
fn test_client_and_launcher_strings_are_checked() {
    podstage_testkit::covers!("F-I18-04");
    for name in ["sdlui", "remote", "launcher", "play"] {
        let t = base(name);
        let source = format!("crates/{name}/src/a.rs");
        t.put(
            &source,
            "fn f() { podstage_sdlui::tr(&games.language, \"Start\", &[]); }\n",
        );
        t.check().unwrap();
        t.put(&source, "fn f() { tr(lang, \"No entry\", &[]); }\n");
        let err = t.check().unwrap_err();
        assert!(err.contains("No entry") && err.contains("missing"), "{err}");
        t.put(&source, "fn f() { tr(lang, key, &[]); }\n");
        let err = t.check().unwrap_err();
        assert!(err.contains("computed"), "{err}");
    }
}

/// The repository's own catalog and sentence files.
fn repository() -> (PathBuf, toml::Table, toml::Table) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let table = |rel: &str| {
        let text = fs::read_to_string(root.join(rel)).unwrap();
        text.parse::<toml::Table>().unwrap()
    };
    let (de, codes) = (table("i18n/de.toml"), table("i18n/codes.toml"));
    (root, de, codes)
}

/// Every source string of crates/ and web/ has a German entry, no entry is
/// an orphan, and the placeholders match.
#[test]
fn test_repository_catalog_and_sources_agree_both_ways() {
    podstage_testkit::covers!("T-I18-01", "T-I18-02", "T-I18-03", "F-I18-04");
    let (root, _, _) = repository();
    check(&root).unwrap();
}

/// One flat table, English source as key, German as value; German is the
/// only translation.
#[test]
fn test_repository_catalog_is_one_flat_german_table() {
    podstage_testkit::covers!("F-I18-02");
    let (root, de, _) = repository();
    assert!(de.values().all(toml::Value::is_str));
    let mut files: Vec<String> = fs::read_dir(root.join("i18n"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["codes.toml", "de.toml"]);
}

/// The blocker sentences and tile words state the state: no page names, at
/// most 90 characters, in both languages.
#[test]
fn test_blocker_texts_name_no_pages_and_stay_short() {
    podstage_testkit::covers!("T-I18-04", "R-UI-11", "F-I18-04");
    let (_, de, codes) = repository();
    let pages = ["Setup", "Sandboxes", "Logs", "Devices", "page", "Seite"];
    for section in ["codes", "blocker_labels"] {
        for (code, english) in codes[section].as_table().unwrap() {
            let english = english.as_str().unwrap();
            for text in [english, de[english].as_str().unwrap()] {
                assert!(text.chars().count() <= 90, "{code}: {text}");
                let named = text
                    .split(|c: char| !c.is_alphanumeric())
                    .find(|word| pages.contains(word));
                assert_eq!(named, None, "{code}: {text}");
            }
        }
    }
}

/// One German term per concept, "Moonlight" capitalised, and a command line
/// only where the web UI cannot act itself.
#[test]
fn test_repository_catalog_terms() {
    podstage_testkit::covers!("F-I18-04");
    let (_, de, _) = repository();
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .map(str::to_owned)
            .collect()
    };
    let banned = [
        "Sitzung",
        "Sitzungen",
        "Prefix",
        "Prefixes",
        "Account",
        "Accounts",
        "einloggen",
        "eingeloggt",
        "Einloggen",
    ];
    // The service removes itself (uninstall), or there is no session to
    // act in (a spent local link).
    let command_line = [
        "Finish with the CLI: podstage uninstall",
        "This link does not open podstage any more. Run podstage open again.",
    ];
    for (key, value) in &de {
        let value = value.as_str().unwrap();
        for word in words(value) {
            assert!(!banned.contains(&word.as_str()), "{key}: {value}");
        }
        for text in [key.as_str(), value] {
            // A lowercase "moonlight" in prose; paths and identifiers keep it.
            let prose = text
                .split_whitespace()
                .any(|w| w.trim_matches(|c: char| !c.is_alphanumeric()) == "moonlight");
            assert!(!prose, "{key}: {text}");
        }
        let commands = [
            "setup",
            "session",
            "runtime",
            "doctor",
            "provision",
            "web",
            "sandbox",
            "game",
            "saves",
            "open",
            "serve",
            "config",
            "uninstall",
        ];
        let offers = commands
            .iter()
            .any(|c| key.contains(&format!("podstage {c}")));
        assert!(!offers || command_line.contains(&key.as_str()), "{key}");
    }
}

/// A key the scan cannot read would be reported unused and removed, and its
/// text would turn English without a failure: the check refuses the call.
#[test]
fn test_a_computed_key_fails_the_check() {
    podstage_testkit::covers!("T-I18-01", "T-I18-02");
    let web = [
        "t(x === undefined ? \"Start\" : x);",
        "t(label);",
        "t(\"Sta\" + \"rt\");",
        "K(x);",
        "`${t(pick(a, b))}`;",
        "rows(list, t);",
    ];
    for source in web {
        let t = base("computed-web");
        t.put("web/js/p.mjs", source);
        let err = t.check().unwrap_err();
        assert!(
            err.contains("computed") && err.contains("web/js/p.mjs"),
            "{source}: {err}"
        );
    }
    let rust = [
        "tr(l, key, &[])",
        "tr(l, if a { \"Start\" } else { \"Start\" }, &[])",
        "tr(l, row.label(), &[])",
    ];
    for source in rust {
        let t = base("computed-rs");
        t.put("crates/core/src/b.rs", &format!("fn g() {{ {source}; }}"));
        let err = t.check().unwrap_err();
        assert!(
            err.contains("computed") && err.contains("crates/core/src/b.rs"),
            "{source}: {err}"
        );
    }
    // Literals, the marker, the definition, tests and the listed sources.
    let t = base("computed-ok");
    t.put(
        "crates/core/src/b.rs",
        "fn tr(l: Lang, key: &str) {}\nfn g() { tr(l, crate::tr_key!(\n\"Start\"\n), &[]); }\n",
    )
    .put("crates/core/tests/b.rs", "fn g() { tr(l, key, &[]); }\n")
    .put(
        "web/js/p.mjs",
        "import { a, t, tk } from \"./i18n.mjs\";\nfunction t(text) {}\nt(\"Start\", { n: a.t });\n",
    )
    .put("web/js/i18n.mjs", "t(sentence);\n")
    .put(
        "crates/core/src/prefix/backups.rs",
        "fn g() { tr(l, self.as_str(), &[]); }\n",
    );
    t.check().unwrap();
    // A listed expression counts in its own file only.
    t.put("web/js/p.mjs", "t(sentence);\n");
    let err = t.check().unwrap_err();
    assert!(err.contains("web/js/p.mjs"), "{err}");
}
