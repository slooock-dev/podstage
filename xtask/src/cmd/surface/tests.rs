use std::fs;
use std::path::{Path, PathBuf};

use podstage_testkit::covers;

use super::scan::{html_ids, js_ids};
use super::*;

mod more;

const CONTRACT: &str = r#"{
  "version": 2,
  "codes": {"invalid": 400},
  "objects": {
    "Empty": {"fields": {}, "required": [], "optional": []},
    "JobStarted": {"fields": {"job": "string"}, "required": ["job"], "optional": []},
    "Patch": {"fields": {"web": "WebPatch"}, "required": [], "optional": ["web"]},
    "WebPatch": {"fields": {"lan": "boolean", "port": "integer"}, "required": [],
                 "optional": ["lan", "port"], "local_only": ["lan"]},
    "Quiet": {"fields": {}, "required": [], "optional": [],
              "note": "web.lan only from a local caller (local_only otherwise)"},
    "Entry": {"fields": {"sandbox": "string"}, "required": ["sandbox"], "optional": []},
    "State": {
      "fields": {"sessions": "array<Entry>", "rev": "integer", "by_name": "map<Entry>"},
      "required": ["sessions", "rev", "by_name"], "optional": []
    }
  },
  "routes": [
    {"id": "play.state", "method": "GET", "path": "/api/v1/state", "caller": "device",
     "body": "none", "request": null, "response": "State", "status": 200, "media": "json",
     "lane": null, "result": null, "read": null, "codes": [], "job_codes": []},
    {"id": "play.start", "method": "POST", "path": "/api/v1/session/start", "caller": "device",
     "body": "json", "request": "Entry", "response": "JobStarted", "status": 202,
     "media": "json", "lane": "session:<sid>", "result": "Entry", "read": "play.state",
     "codes": [], "job_codes": []},
    {"id": "play.preview", "method": "GET", "path": "/api/v1/session/preview.png",
     "caller": "device", "body": "none", "request": null, "response": null, "status": 200,
     "media": "png", "lane": null, "result": null, "read": null, "codes": [], "job_codes": []},
    {"id": "host.login", "method": "POST", "path": "/api/v1/host-login", "caller": "local",
     "body": "json", "request": "Empty", "response": "Empty", "status": 200, "media": "json",
     "lane": null, "result": null, "read": null, "codes": [], "job_codes": []},
    {"id": "setup.patch", "method": "PATCH", "path": "/api/v1/settings", "caller": "device",
     "body": "json", "request": "Patch", "response": "Empty", "status": 200, "media": "json",
     "lane": null, "result": null, "read": null, "codes": [], "job_codes": []},
    {"id": "sandboxes.applied", "method": "POST", "path": "/api/v1/setup/applied",
     "caller": "device", "body": "json", "request": "Empty", "response": "Empty", "status": 200,
     "media": "json", "lane": null, "result": null, "read": null, "codes": [],
     "job_codes": []},
    {"id": "sandboxes.noted", "method": "POST", "path": "/api/v1/setup/noted",
     "caller": "device", "body": "json", "request": "Quiet", "response": "Empty", "status": 200,
     "media": "json", "lane": null, "result": null, "read": null, "codes": [],
     "job_codes": [], "note": "answers local_only to a device"},
    {"id": "sandboxes.ticket", "method": "POST", "path": "/api/v1/ticket", "caller": "socket",
     "body": "json", "request": "Empty", "response": "Empty", "status": 200, "media": "json",
     "lane": null, "result": null, "read": null, "codes": [], "job_codes": []}
  ]
}"#;

const CATALOG: &str = "\"Session\" = \"Session\"\n\"Sandboxes\" = \"Sandboxen\"\n";

const PAGES: &str = "\
[[page]]
id = \"session\"
title = \"Session\"

[[page]]
id = \"sandboxes\"
title = \"Sandboxes\"
";

/// A repository root in a temp dir with the contract and the catalog,
/// removed on drop.
pub(super) struct Tree(pub(super) PathBuf);

impl Tree {
    pub(super) fn new(name: &str) -> Tree {
        let dir =
            std::env::temp_dir().join(format!("podstage-surface-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let t = Tree(dir);
        t.put("contracts/client-v2.json", CONTRACT)
            .put("i18n/de.toml", CATALOG)
            .put("web/index.html", "<p>podstage</p>\n");
        t
    }

    pub(super) fn put(&self, rel: &str, text: &str) -> &Tree {
        let path = self.0.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        self
    }

    /// The surface file: the two pages plus `body`.
    pub(super) fn surface(&self, body: &str) -> &Tree {
        self.put("contracts/surface.toml", &format!("{PAGES}\n{body}"))
    }

    pub(super) fn web(&self, ids: &[&str]) -> &Tree {
        let attrs: String = ids
            .iter()
            .map(|id| format!("el(\"button\", {{ \"data-action\": \"{id}\" }});\n"))
            .collect();
        self.put("web/js/page.mjs", &attrs)
    }

    /// The tray's entry table holding `ids`.
    pub(super) fn tray(&self, ids: &[&str]) -> &Tree {
        self.put("crates/service/src/tray.rs", &table("ENTRIES", ids))
    }

    pub(super) fn check(&self) -> Report {
        self.check_in(Form::Gate)
    }

    pub(super) fn check_in(&self, form: Form) -> Report {
        check(
            &self.0,
            &|_: &Path| Err("the cli is not asked here".to_owned()),
            form,
        )
        .unwrap()
    }

    pub(super) fn check_cli(&self, commands: &[&str], form: Form) -> Report {
        let list: Vec<String> = commands.iter().map(|c| (*c).to_owned()).collect();
        check(&self.0, &move |_: &Path| Ok(list.clone()), form).unwrap()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn table(name: &str, ids: &[&str]) -> String {
    let list: Vec<String> = ids.iter().map(|id| format!("\"{id}\"")).collect();
    format!("pub const {name}: &[&str] = &[{}];\n", list.join(", "))
}

pub(super) fn action(id: &str, route: &str, surfaces: &str, extra: &str) -> String {
    let page = id.split('.').next().unwrap();
    format!(
        "[[action]]\nid = \"{id}\"\npage = \"{page}\"\nroute = \"{route}\"\n\
         surfaces = [{surfaces}]\n{extra}\n"
    )
}

pub(super) fn field(id: &str, source: &str) -> String {
    let page = id.split('.').next().unwrap();
    format!("[[field]]\nid = \"{id}\"\npage = \"{page}\"\nsource = \"{source}\"\n\n")
}

/// The one failure of a report, or a panic naming all of them.
pub(super) fn only_failure(r: &Report) -> &str {
    assert_eq!(r.failures.len(), 1, "{:#?}", r.failures);
    &r.failures[0]
}

#[test]
fn test_reports_an_action_missing_in_one_surface() {
    covers!("R-UI-08");
    let t = Tree::new("missing");
    t.surface(&action(
        "session.start",
        "play.start",
        "\"web\", \"tray\"",
        "",
    ))
    .web(&["session.start"])
    .tray(&[]);
    let r = t.check();
    let line = only_failure(&r);
    assert!(line.starts_with("session.start: "), "{line}");
    assert!(line.contains("crates/service/src/tray.rs"), "{line}");

    t.tray(&["session.start"]);
    assert_eq!(t.check().failures, Vec::<String>::new());

    // The web side: an action the tray offers but no page carries.
    t.web(&[]);
    let r = t.check();
    let line = only_failure(&r);
    assert!(line.starts_with("session.start: "), "{line}");
    assert!(line.contains("data-action=\"session.start\""), "{line}");
}

#[test]
fn test_reports_a_route_missing_in_the_contract() {
    covers!("T-API-24");
    let t = Tree::new("route");
    t.surface(&format!(
        "{}{}{}",
        action("session.resume", "play.resume", "\"web\"", ""),
        field("session.gone", "play.gone:sessions[].sandbox"),
        field("session.sandbox", "play.state:sessions[].sandbox"),
    ))
    .web(&["session.resume"]);
    let r = t.check();
    assert_eq!(r.failures.len(), 2, "{:#?}", r.failures);
    assert!(
        r.failures
            .iter()
            .any(|f| f.starts_with("session.resume: ") && f.contains("play.resume")),
        "{:#?}",
        r.failures
    );
    assert!(
        r.failures
            .iter()
            .any(|f| f.starts_with("session.gone: ") && f.contains("play.gone")),
        "{:#?}",
        r.failures
    );
    assert_eq!((r.pages, r.actions, r.fields), (2, 1, 2));
}

#[test]
fn test_local_actions_name_routes_a_device_cannot_call() {
    covers!("R-UI-08");
    // A local session's action: on a route only a local caller may use, on
    // a route that answers local_only for some fields, or on no route.
    let t = Tree::new("local");
    t.surface(&format!(
        "{}{}{}",
        action(
            "sandboxes.host_login",
            "host.login",
            "\"web\"",
            "local = true"
        ),
        action("sandboxes.lan", "setup.patch", "\"web\"", "local = true"),
        action(
            "sandboxes.root_run",
            "",
            "\"web\"",
            "local = true\nno_route = \"pkexec runs from the service\"",
        ),
    ))
    .web(&[
        "sandboxes.host_login",
        "sandboxes.lan",
        "sandboxes.root_run",
    ]);
    assert_eq!(t.check().failures, Vec::<String>::new());

    // local = true on a route any device may call is an error.
    t.surface(&action(
        "sandboxes.mark",
        "sandboxes.applied",
        "\"web\"",
        "local = true",
    ))
    .web(&["sandboxes.mark"]);
    let r = t.check();
    let line = only_failure(&r);
    assert!(line.starts_with("sandboxes.mark: "), "{line}");
    assert!(line.contains("takes any caller"), "{line}");

    // A route only a local caller may use needs local = true.
    t.surface(&action("sandboxes.host_login", "host.login", "\"web\"", ""))
        .web(&["sandboxes.host_login"]);
    let r = t.check();
    let line = only_failure(&r);
    assert!(line.starts_with("sandboxes.host_login: "), "{line}");
    assert!(line.contains("local = true"), "{line}");

    // A route that answers local_only for some fields only is also used by
    // actions that send other fields.
    t.surface(&action("sandboxes.port", "setup.patch", "\"web\"", ""))
        .web(&["sandboxes.port"]);
    assert_eq!(t.check().failures, Vec::<String>::new());

    // A socket route is a local route: it needs local = true, and has it.
    t.surface(&action(
        "sandboxes.ticket",
        "sandboxes.ticket",
        "\"web\"",
        "",
    ))
    .web(&["sandboxes.ticket"]);
    assert!(only_failure(&t.check()).contains("local = true"));
    t.surface(&action(
        "sandboxes.ticket",
        "sandboxes.ticket",
        "\"web\"",
        "local = true",
    ))
    .web(&["sandboxes.ticket"]);
    assert_eq!(t.check().failures, Vec::<String>::new());

    // A note that says local_only is prose: without a local_only field the
    // route takes a device, and local = true on it is an error.
    t.surface(&action(
        "sandboxes.noted",
        "sandboxes.noted",
        "\"web\"",
        "local = true",
    ))
    .web(&["sandboxes.noted"]);
    assert!(only_failure(&t.check()).contains("takes any caller"));
}

#[test]
fn test_a_surface_without_its_marker_is_skipped_with_one_notice() {
    let t = Tree::new("skipped");
    t.surface(&format!(
        "{}{}",
        action(
            "session.start",
            "play.start",
            "\"web\", \"cli\", \"tray\"",
            "cli = \"session start\"",
        ),
        action(
            "session.stop",
            "play.start",
            "\"web\", \"cli\", \"tray\"",
            "cli = \"session stop\"",
        ),
    ))
    .web(&["session.start", "session.stop"]);
    let r = t.check();
    assert_eq!(r.failures, Vec::<String>::new());
    for (surface, marker) in [
        ("cli", "crates/cli/src/cmd"),
        ("tray", "crates/service/src/tray.rs"),
    ] {
        let lines: Vec<_> = r
            .notices
            .iter()
            .filter(|n| n.starts_with(&format!("{surface} ")))
            .collect();
        assert_eq!(lines.len(), 1, "{surface}: {:#?}", r.notices);
        assert!(lines[0].contains(marker), "{}", lines[0]);
    }
}

#[test]
fn test_a_surface_with_its_marker_is_required() {
    let t = Tree::new("required");
    t.surface(&action(
        "session.start",
        "play.start",
        "\"web\", \"cli\", \"tray\"",
        "cli = [\"session start\", \"runtime start\"]",
    ))
    .web(&["session.start"])
    .put(
        "crates/service/src/tray.rs",
        "// \"session.start\" in a comment is no entry\nconst A: &[&str] = &[];\n",
    )
    .put("crates/cli/src/cmd/session.rs", "");
    // `session` is a group and `__commands` a hidden helper: no action
    // has to name them.
    let r = t.check_cli(&["session", "session start", "__commands"], Form::Gate);
    assert_eq!(r.failures.len(), 2, "{:#?}", r.failures);
    assert!(
        r.failures.iter().any(|f| f.contains("tray.rs")),
        "{:#?}",
        r.failures
    );
    assert!(
        r.failures.iter().any(|f| f.contains("\"runtime start\"")),
        "{:#?}",
        r.failures
    );
    assert!(r.notices.is_empty(), "{:#?}", r.notices);

    // A command list that cannot be read is one failure, not one per action.
    let r = t.check();
    assert!(
        r.failures
            .iter()
            .any(|f| f.starts_with("cli: ") && f.contains("not asked")),
        "{:#?}",
        r.failures
    );
    assert!(
        !r.failures.iter().any(|f| f.contains("runtime start")),
        "{:#?}",
        r.failures
    );
}

#[test]
fn test_pending_names_a_gap_and_fails_once_it_is_closed() {
    let t = Tree::new("pending");
    t.surface(&action(
        "session.start",
        "play.start",
        "\"web\"",
        "pending = [\"web\"]",
    ));
    let r = t.check();
    assert_eq!(r.failures, Vec::<String>::new());
    assert!(
        r.notices
            .iter()
            .any(|n| n.starts_with("web ") && n.contains("1 action")),
        "{:#?}",
        r.notices
    );

    t.web(&["session.start"]);
    let line = only_failure(&t.check()).to_owned();
    assert!(line.starts_with("session.start: "), "{line}");
    assert!(line.contains("pending"), "{line}");

    t.surface(&action(
        "session.start",
        "play.start",
        "\"web\"",
        "pending = [\"tray\"]",
    ));
    let line = only_failure(&t.check()).to_owned();
    assert!(line.contains("tray"), "{line}");
}

#[test]
fn test_field_sources_name_a_field_of_the_answer() {
    let t = Tree::new("fields");
    let good = [
        "play.state:sessions[].sandbox",
        "play.state:sessions",
        "play.state:rev",
        "play.state:by_name{}.sandbox",
        "play.start:sandbox",
        "play.preview",
        "play.state",
    ];
    let bad = [
        "play.state:sessions.sandbox",
        "play.state:nope",
        "play.state:rev.more",
        "play.state:rev[]",
        "play.state:",
        "play.preview:image",
    ];
    let mut body = String::new();
    for (i, source) in good.iter().chain(&bad).enumerate() {
        body.push_str(&field(&format!("session.f{i}"), source));
    }
    t.surface(&body);
    let r = t.check();
    assert_eq!(r.failures.len(), bad.len(), "{:#?}", r.failures);
    for i in good.len()..good.len() + bad.len() {
        let id = format!("session.f{i}: ");
        assert!(
            r.failures.iter().any(|f| f.starts_with(&id)),
            "{id}{:#?}",
            r.failures
        );
    }
}

#[test]
fn test_the_file_shape_is_checked() {
    let t = Tree::new("shape");
    let cases = [
        // id not under its page
        action("sandboxes.add", "play.start", "\"web\"", "")
            .replace("page = \"sandboxes\"", "page = \"session\""),
        // unknown page
        action("logs.pause", "", "\"web\"", "no_route = \"view\""),
        // route without a reason
        action("session.tab", "", "\"web\"", ""),
        // a reason beside a route
        action("session.go", "play.start", "\"web\"", "no_route = \"view\""),
        // cli surface without a command
        action("session.list", "play.state", "\"cli\"", ""),
        // a command without the cli surface
        action(
            "session.halt",
            "play.start",
            "\"web\"",
            "cli = \"session halt\"",
        ),
        // unknown surface
        action("session.run", "play.start", "\"web\", \"phone\"", ""),
        // not lowercase and dotted
        action("session.Start", "play.start", "\"web\"", ""),
    ];
    let ids = [
        "sandboxes.add",
        "logs.pause",
        "session.tab",
        "session.go",
        "session.list",
        "session.halt",
        "session.run",
        "session.Start",
    ];
    // `session.list` names no web surface, so no page carries it.
    let web: Vec<&str> = ids.into_iter().filter(|id| *id != "session.list").collect();
    t.surface(&cases.concat()).web(&web);
    let r = t.check();
    assert_eq!(r.failures.len(), cases.len(), "{:#?}", r.failures);
    for id in ids {
        assert!(
            r.failures.iter().any(|f| f.starts_with(&format!("{id}: "))),
            "{id}: {:#?}",
            r.failures
        );
    }

    // Twice the same id.
    let twice = action("session.start", "play.start", "\"web\"", "");
    t.surface(&format!("{twice}{twice}"))
        .web(&["session.start"]);
    let line = only_failure(&t.check()).to_owned();
    assert!(line.contains("twice"), "{line}");

    // A page title the catalog does not know.
    t.put(
        "contracts/surface.toml",
        "[[page]]\nid = \"games\"\ntitle = \"Spiele\"\n",
    )
    .web(&[]);
    let line = only_failure(&t.check()).to_owned();
    assert!(line.starts_with("games: "), "{line}");

    // An unknown key refuses the file.
    t.surface(&action(
        "session.start",
        "play.start",
        "\"web\"",
        "colour = \"red\"",
    ));
    let err = check(&t.0, &|_: &Path| Ok(Vec::new()), Form::Gate).unwrap_err();
    assert!(err.contains("colour"), "{err}");
}

#[test]
fn test_web_actions_are_read_from_pages_and_modules() {
    let html = "<button class=\"x\" data-action=\"session.start\">Start</button>\n\
                <!-- <button data-action=\"session.gone\"> -->\n\
                <a data-action='session.open' href=\"/\">x</a>\n\
                <p>no-data-action=\"session.not\"</p>\n";
    assert_eq!(html_ids(html), vec!["session.start", "session.open"]);

    let js = "el(\"button\", { class: \"x\", \"data-action\": \"session.stop\" });\n\
              node.setAttribute('data-action', 'session.tab');\n\
              // el(\"button\", { \"data-action\": \"session.gone\" });\n\
              /* \"data-action\": \"session.gone2\" */\n\
              document.querySelector(\"[data-action=\\\"session.picked\\\"]\");\n\
              const s = \"data-action\" + \": \" + \"session.built\";\n\
              el(\"a\", { \"data-action\": `session.tpl` });\n";
    assert_eq!(
        js_ids(js),
        vec!["session.stop", "session.tab", "session.tpl"]
    );
}

/// The command paths the repository's file names. This provider cannot
/// make the test below fail on the CLI: it returns the file's own paths.
/// The gate step reads the real tree through `podstage __commands`.
fn named_commands(root: &Path) -> Result<Vec<String>, String> {
    let text =
        fs::read_to_string(root.join("contracts/surface.toml")).map_err(|e| e.to_string())?;
    let file: toml::Table = text.parse().map_err(|e| format!("{e}"))?;
    let mut out = Vec::new();
    for a in file
        .get("action")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
    {
        match a.get("cli") {
            Some(toml::Value::String(s)) => out.push(s.clone()),
            Some(toml::Value::Array(list)) => {
                out.extend(list.iter().filter_map(|v| v.as_str()).map(str::to_owned))
            }
            _ => {}
        }
    }
    Ok(out)
}

#[test]
fn test_the_repository_file_passes() {
    covers!("R-UI-08");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let r = check(&root, &named_commands, Form::Gate).unwrap();
    assert_eq!(r.failures, Vec::<String>::new());
    assert_eq!(r.pages, 6);
}
