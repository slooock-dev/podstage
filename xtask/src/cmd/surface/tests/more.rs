//! The rules beyond presence: shape, the reverse lookup per surface, the
//! final form and how the web tree is read.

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
        start(WEB, "pending = [\"web\"]"),
        field("session.start", "play.state:rev"),
    ));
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
    let err = check(&t.0, &|_: &Path| Ok(Vec::new()), Form::Gate).unwrap_err();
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
    t.surface(&body).web(&["session.start"]);
    assert_eq!(t.check().failures, Vec::<String>::new());

    t.web(&["session.start", "session.resume"]);
    assert_eq!(
        only_failure(&t.check()),
        "session.resume: offered in web/js/page.mjs, but is no action of \
         contracts/surface.toml"
    );

    t.web(&["session.start", "session.list"]);
    assert_eq!(
        only_failure(&t.check()),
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
        .web(&["session.start"])
        .put("crates/cli/src/cmd/session.rs", "");
    let tree = ["__commands", "session", "session start"];
    assert_eq!(
        t.check_cli(&tree, Form::Gate).failures,
        Vec::<String>::new()
    );

    let r = t.check_cli(&["session", "session start", "session resume"], Form::Gate);
    assert_eq!(
        only_failure(&r),
        "session resume: printed by podstage __commands, but no action of \
         contracts/surface.toml names it"
    );
}

/// A tree where every surface exists and offers `session.start`.
fn built(t: &Tree, extra: &str) {
    t.surface(&start(
        "\"web\", \"cli\", \"tray\"",
        &format!("cli = \"session start\"\n{extra}"),
    ))
    .tray(&["session.start"])
    .put("crates/cli/src/cmd/session.rs", "");
}

#[test]
fn test_final_fails_on_every_skipped_surface() {
    let t = Tree::new("finalskip");
    built(&t, "");
    t.web(&["session.start"]);
    let cli = ["session", "session start"];
    assert_eq!(
        t.check_cli(&cli, Form::Final).failures,
        Vec::<String>::new()
    );

    fs::remove_file(t.0.join("crates/service/src/tray.rs")).unwrap();
    fs::remove_dir_all(t.0.join("crates/cli")).unwrap();
    let gate = t.check_cli(&cli, Form::Gate);
    assert_eq!(gate.failures, Vec::<String>::new());
    assert_eq!(gate.notices.len(), 2, "{:#?}", gate.notices);

    let last = t.check_cli(&cli, Form::Final);
    assert!(last.notices.is_empty(), "{:#?}", last.notices);
    assert_eq!(
        last.failures,
        vec![
            "cli: skipped, crates/cli/src/cmd/ does not exist (--final)".to_owned(),
            "tray: skipped, crates/service/src/tray.rs (the tray's entry table) does not \
             exist (--final)"
                .to_owned(),
        ]
    );
}

#[test]
fn test_final_fails_on_every_pending_entry() {
    let t = Tree::new("finalpending");
    built(&t, "pending = [\"web\", \"tray\"]");
    t.tray(&[]).web(&[]);
    let cli = ["session", "session start"];
    let gate = t.check_cli(&cli, Form::Gate);
    assert_eq!(gate.failures, Vec::<String>::new());
    assert_eq!(gate.notices.len(), 2, "{:#?}", gate.notices);

    let last = t.check_cli(&cli, Form::Final);
    assert_eq!(
        last.failures,
        vec![
            "session.start: pending for web (--final)".to_owned(),
            "session.start: pending for tray (--final)".to_owned(),
        ]
    );

    built(&t, "");
    t.web(&["session.start"]);
    assert_eq!(
        t.check_cli(&cli, Form::Final).failures,
        Vec::<String>::new()
    );
}

#[test]
fn test_a_web_file_that_cannot_be_read_fails() {
    let t = Tree::new("webread");
    t.surface(&start(WEB, "pending = [\"web\"]"));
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
