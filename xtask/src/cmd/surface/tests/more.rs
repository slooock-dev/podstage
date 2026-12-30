//! The rules beyond presence: shape, the reverse lookup per surface and
//! how the tree is read.

use std::fs;

use podstage_testkit::covers;

use super::*;

const WEB: &str = "\"web\"";

fn start(surfaces: &str, extra: &str) -> String {
    action("session.start", "play.start", surfaces, extra)
}

#[test]
fn test_no_surface_named_app() {
    // The surfaces are web, cli and tray; the file may not name `app`.
    assert_eq!(
        scan::Surface::ALL.map(scan::Surface::name),
        ["web", "cli", "tray"]
    );
    assert!(scan::Surface::parse("app").is_none());
    let t = Tree::new("noapp");
    t.surface(&start("\"web\", \"app\"", ""))
        .web(&["session.start"]);
    let r = t.check();
    assert_eq!(only_failure(&r), "session.start: unknown surface app");
    let repo =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../contracts/surface.toml"))
            .unwrap();
    assert!(
        !repo.contains("\"app\""),
        "contracts/surface.toml names app"
    );
}

#[test]
fn test_surfaces_and_no_route_must_say_something() {
    let t = Tree::new("empty");
    for (extra, surfaces, why) in [
        ("", "", "surfaces is empty"),
        ("", "\"web\", \"web\"", "surface web listed twice"),
    ] {
        t.surface(&start(surfaces, extra)).web(&[]);
        let r = t.check();
        let line = only_failure(&r);
        assert_eq!(line, format!("session.start: {why}"));
    }
}

#[test]
fn test_a_page_is_listed_once_as_one_word() {
    let t = Tree::new("pages");
    t.put(
        "contracts/surface.toml",
        "[[page]]\nid = \"session\"\ntitle = \"Session\"\n\n\
         [[page]]\nid = \"session\"\ntitle = \"Session\"\n\n\
         [[page]]\nid = \"session.tabs\"\ntitle = \"Session\"\n",
    );
    let r = t.check();
    assert_eq!(
        r.failures,
        vec![
            "session: page listed twice".to_owned(),
            "session.tabs: page id is not one lowercase word".to_owned(),
        ]
    );
}

#[test]
fn test_a_field_id_differs_from_every_action_id() {
    let t = Tree::new("fieldid");
    t.surface(&format!(
        "{}{}",
        start(WEB, ""),
        field("session.start", "play.state:rev"),
    ))
    .web(&["session.start"]);
    let r = t.check();
    assert_eq!(only_failure(&r), "session.start: listed twice");
}

#[test]
fn test_a_missing_tray_id_is_reported() {
    let t = Tree::new("tray");
    t.surface(&action(
        "session.stop",
        "play.start",
        "\"web\", \"tray\"",
        "",
    ))
    .web(&["session.stop"])
    .tray(&[]);
    let r = t.check();
    let line = only_failure(&r);
    assert!(line.starts_with("session.stop: "), "{line}");
    assert!(line.contains("crates/service/src/tray.rs"), "{line}");

    t.tray(&["session.stop"]);
    assert_eq!(t.check().failures, Vec::<String>::new());
}

#[test]
fn test_an_action_names_one_route() {
    covers!("T-API-24");
    let t = Tree::new("oneroute");
    t.surface(&start(WEB, "").replace(
        "route = \"play.start\"",
        "route = [\"play.start\", \"play.state\"]",
    ));
    let err = check(&t.0, &|_: &Path| Ok(Vec::new())).unwrap_err();
    assert!(err.contains("route"), "{err}");
}

#[test]
fn test_an_id_the_web_offers_must_be_an_action_naming_web() {
    covers!("R-UI-08");
    let t = Tree::new("unlistedweb");
    let body = format!(
        "{}{}",
        start(WEB, ""),
        action(
            "session.list",
            "play.state",
            "\"cli\"",
            "cli = \"session list\""
        ),
    );
    let cli = ["session", "session list"];
    t.surface(&body).web(&["session.start"]);
    assert_eq!(t.check_cli(&cli).failures, Vec::<String>::new());

    t.web(&["session.start", "session.resume"]);
    assert_eq!(
        only_failure(&t.check_cli(&cli)),
        "session.resume: offered in web/js/page.mjs, but is no action of \
         contracts/surface.toml"
    );

    t.web(&["session.start", "session.list"]);
    assert_eq!(
        only_failure(&t.check_cli(&cli)),
        "session.list: offered in web/js/page.mjs, but the action does not name web"
    );
}

#[test]
fn test_an_id_the_tray_offers_must_be_an_action_naming_tray() {
    let t = Tree::new("unlistedtray");
    t.surface(&start("\"web\", \"tray\"", ""))
        .web(&["session.start"])
        .tray(&["session.start"]);
    assert_eq!(t.check().failures, Vec::<String>::new());

    t.tray(&["session.start", "session.resume"]);
    assert_eq!(
        only_failure(&t.check()),
        "session.resume: offered in crates/service/src/tray.rs, but is no action of \
         contracts/surface.toml"
    );
}

#[test]
fn test_a_command_path_no_action_names_is_reported() {
    let t = Tree::new("unlistedcli");
    t.surface(&start("\"web\", \"cli\"", "cli = \"session start\""))
        .web(&["session.start"]);
    let tree = ["__commands", "session", "session start"];
    assert_eq!(t.check_cli(&tree).failures, Vec::<String>::new());

    let r = t.check_cli(&["session", "session start", "session resume"]);
    assert_eq!(
        only_failure(&r),
        "session resume: printed by podstage __commands, but no action of \
         contracts/surface.toml names it"
    );
}

/// A missing tray table is one failure: the tray's actions are not
/// skipped.
#[test]
fn test_a_missing_tray_table_fails() {
    let t = Tree::new("notray");
    t.surface(&start("\"web\", \"tray\"", ""))
        .web(&["session.start"])
        .tray(&["session.start"]);
    assert_eq!(t.check().failures, Vec::<String>::new());

    fs::remove_file(t.0.join("crates/service/src/tray.rs")).unwrap();
    let r = t.check();
    let line = only_failure(&r);
    assert!(
        line.starts_with("tray: cannot read crates/service/src/tray.rs"),
        "{line}"
    );
}

#[test]
fn test_a_web_file_that_cannot_be_read_fails() {
    let t = Tree::new("webread");
    t.surface(&start(WEB, "")).web(&["session.start"]);
    fs::write(t.0.join("web/broken.mjs"), [0xff, 0xfe, 0x00]).unwrap();
    let r = t.check();
    let line = only_failure(&r);
    assert!(
        line.starts_with("web: cannot read web/broken.mjs"),
        "{line}"
    );
}

#[test]
fn test_a_symlinked_web_folder_is_not_entered() {
    let t = Tree::new("weblink");
    t.surface(&start(WEB, "")).web(&["session.start"]).put(
        "elsewhere/page.mjs",
        "el(\"button\", { \"data-action\": \"session.resume\" });\n",
    );
    std::os::unix::fs::symlink(t.0.join("elsewhere"), t.0.join("web/linked")).unwrap();
    assert_eq!(t.check().failures, Vec::<String>::new());
}

/// Folders named like build output or packages and hidden ones below
/// `web/` are read: an id offered there must be an action too.
#[test]
fn test_every_folder_below_web_is_scanned() {
    for rel in [
        "web/js/target/x.mjs",
        "web/node_modules/x.js",
        "web/.cache/x.mjs",
    ] {
        let t = Tree::new("webfolders");
        t.surface(&start(WEB, "")).web(&["session.start"]).put(
            rel,
            "el(\"button\", { \"data-action\": \"session.resume\" });\n",
        );
        assert_eq!(
            only_failure(&t.check()),
            format!("session.resume: offered in {rel}, but is no action of contracts/surface.toml"),
            "{rel}"
        );
    }
}

/// A `data-action` in a placeholder of a template literal is offered as
/// one outside it.
#[test]
fn test_a_data_action_in_a_template_placeholder_is_offered() {
    let t = Tree::new("placeholder");
    t.surface(&start(WEB, "")).put(
        "web/js/page.mjs",
        "const a = `${el(\"button\", { \"data-action\": \"session.start\" })}`;\n\
         const b = `<${`${el(\"button\", { \"data-action\": \"session.resume\" })}`}>`;\n",
    );
    assert_eq!(
        only_failure(&t.check()),
        "session.resume: offered in web/js/page.mjs, but is no action of contracts/surface.toml"
    );
}
