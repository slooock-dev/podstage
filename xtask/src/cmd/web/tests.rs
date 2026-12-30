use std::fs;

use podstage_testkit::covers;

use super::*;

const CONTRACT_TEXT: &str = include_str!("../../../../contracts/client-v2.json");
const SURFACE_TEXT: &str = "[[action]]\nid = \"session.stop\"\n";

struct Tree(tempfile::TempDir);

impl Tree {
    fn new() -> Tree {
        let t = Tree(tempfile::tempdir().unwrap());
        t.put("contracts/client-v2.json", CONTRACT_TEXT)
            .put("contracts/surface.toml", SURFACE_TEXT)
            .put("web/x.html", "<p>x</p>");
        t
    }

    fn put(&self, rel: &str, text: &str) -> &Tree {
        let path = self.0.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        self
    }

    fn failures(&self) -> Vec<String> {
        check(self.0.path()).unwrap().failures
    }
}

fn js(src: &str) -> Vec<String> {
    let t = Tree::new();
    t.put("web/js/a.mjs", src);
    t.failures()
}

#[test]
fn test_known_paths_pass() {
    covers!("R-UI-08");
    let src = r#"
        api.get("state");
        api.post("session/stop", {});
        api.patch(`sandboxes/${encodeURIComponent(n)}`, { surface });
        fetch(`/api/v1/session/preview.png?sandbox=${n}`);
        request("GET", `jobs/${id}`);
        const BASE = "/api/v1/";
    "#;
    assert_eq!(js(src), Vec::<String>::new());
}

#[test]
fn test_unknown_path_wrong_method_and_computed_path_fail() {
    let got = js(
        "api.get(\"session/pairings\"); api.del(\"state\"); api.get(url);
                  fetch(\"/api/v1/auth/nothing\");",
    );
    assert_eq!(got.len(), 4, "{got:?}");
    assert!(got[0].contains("session/pairings"), "{got:?}");
    assert!(got[1].contains("DELETE"), "{got:?}");
    assert!(got[2].contains("no literal"), "{got:?}");
    assert!(got[3].contains("auth/nothing"), "{got:?}");
}

#[test]
fn test_data_action_must_be_a_known_literal() {
    assert!(js("el(\"button\", {\"data-action\": \"session.stop\"});").is_empty());
    assert!(js("el(\"button\", {\"data-action\": id});")[0].contains("no literal"));
    assert!(js("el(\"button\", {\"data-action\": \"session.nope\"});")[0].contains("session.nope"));
    assert!(js("node.dataset.action = id;")[0].contains("dataset.action"));
}

#[test]
fn test_no_html_from_strings_and_no_external_or_inline_script() {
    covers!("T-STA-01", "R-WEB-01", "T-AUT-09");
    for bad in [
        "a.innerHTML = x;",
        "a.outerHTML = x;",
        "a.insertAdjacentHTML('beforeend', x);",
        "document.write(x);",
        "a['innerHTML'] = x;",
    ] {
        assert!(!js(bad).is_empty(), "{bad}");
    }
    assert!(js("// innerHTML in a comment\nconst a = \"text innerHTML here\";").is_empty());
    for bad in [
        "<script>x()</script>",
        "<button onclick=\"x()\">a</button>",
        "<img src=\"https://example.org/a.png\">",
        "<link rel=\"stylesheet\" href=\"//example.org/a.css\">",
    ] {
        let t = Tree::new();
        t.put("web/a.html", bad);
        assert!(!t.failures().is_empty(), "{bad}");
    }
    let t = Tree::new();
    t.put(
        "web/a.html",
        "<a href=\"https://example.org/\">g</a><script src=\"/a.js\"></script>",
    );
    assert!(t.failures().is_empty());
}

/// The service serves every folder below `web/` but hidden ones, so the
/// check reads folders named like build output or packages, and hidden
/// ones too.
#[test]
fn test_every_folder_below_web_is_read() {
    for rel in [
        "web/js/target/x.mjs",
        "web/node_modules/x.js",
        "web/.cache/x.mjs",
    ] {
        let t = Tree::new();
        t.put(rel, "a.innerHTML = x;");
        assert!(!t.failures().is_empty(), "{rel}");
    }
}

/// A placeholder of a template literal is code: what fails outside it
/// fails inside it.
#[test]
fn test_a_template_placeholder_is_checked_as_code() {
    for (src, why) in [
        ("const s = `${a.innerHTML = x}`;", "innerHTML"),
        (
            "const s = `a ${api.get(\"session/pairings\")} b`;",
            "session/pairings",
        ),
        (
            "const s = `${el(\"button\", {\"data-action\": id})}`;",
            "no literal",
        ),
        ("const s = `${`${eval(x)}`}`;", "eval("),
        ("const s = `${x.replace(/'/, y)}`;", "regex literal"),
    ] {
        let got = js(src);
        assert!(got.iter().any(|f| f.contains(why)), "{src}: {got:?}");
    }
}

#[test]
fn test_the_web_folder_of_this_tree_passes() {
    covers!("T-STA-01", "R-WEB-01");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let report = check(&root).unwrap();
    assert_eq!(report.failures, Vec::<String>::new());
    assert!(report.paths > 5);
}

/// A regex literal with a quote or `//` fails: read as a division, it
/// would swallow the code after it, and a forbidden call there would pass
/// silently.
#[test]
fn test_a_regex_literal_hides_nothing() {
    covers!("R-WEB-01");
    for src in [
        "x.replace(/\"/g, \"\"); node.innerHTML = y;",
        "const re = /'/; node.innerHTML = y;",
        "x.split(/a[/]\\/\\//); node.innerHTML = y;",
        "return /`/.test(x);",
    ] {
        assert!(!js(src).is_empty(), "{src}");
    }
    // Division and a plain regex pass.
    for src in [
        "const h = w / 2 / n;",
        "x.replace(/\\/+$/, \"\");",
        "f((a) / 2);",
    ] {
        assert_eq!(js(src), Vec::<String>::new(), "{src}");
    }
    // A division after a postfix step or a closing brace is no regex: read
    // as one, the rest of the line would pass unseen.
    for src in [
        "i++ / n; document.write(x);",
        "i-- / n; document.write(x);",
        "const r = {a: 1}\n/ n; document.write(x);",
    ] {
        assert!(!js(src).is_empty(), "{src}");
    }
}
