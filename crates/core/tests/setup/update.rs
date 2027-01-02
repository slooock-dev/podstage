//! The update check: one anonymous GET through curl, and "not checked"
//! whenever no usable answer came.

use podstage_core::ops;
use podstage_core::run::{Caller, Outcome};
use podstage_core::setup::release;
use podstage_core::setup::update::{self, Checked};
use podstage_proto::Code;
use podstage_testkit::{World, covers};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn answer(tag: &str) -> String {
    answer_at(
        tag,
        &format!("https://github.com/slooock-dev/podstage/releases/tag/{tag}"),
    )
}

fn answer_at(tag: &str, page: &str) -> String {
    serde_json::json!({
        "url": "https://api.github.com/repos/x/y/releases/1",
        "html_url": page,
        "tag_name": tag,
        "name": tag,
        "body": "notes",
    })
    .to_string()
}

#[test]
fn test_update_check_sends_no_identifying_header() {
    covers!("F-SET-10");
    let w = World::new();
    w.run().on("curl", [""; 0]).ok(&answer("v99.0.0"));
    let ctx = w.ctx();
    let Checked::Info(info) = update::check(&ctx) else {
        panic!("not checked")
    };
    assert_eq!(info.current, VERSION);
    assert_eq!(info.latest, "99.0.0");
    assert!(info.newer);
    assert_eq!(
        info.url,
        "https://github.com/slooock-dev/podstage/releases/tag/v99.0.0"
    );

    let calls = w.run().calls();
    assert_eq!(calls.len(), 1);
    let call = &calls[0];
    assert_eq!(call.program, "curl");
    assert!(call.env.is_empty(), "{:?}", call.env);
    assert!(call.stdin.is_none());
    let args: Vec<String> = call
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    // No config file of curl's is read: it could add any header.
    assert_eq!(args[0], "-q");
    let agent = args.iter().position(|a| a == "--user-agent").unwrap();
    assert_eq!(args[agent + 1], format!("podstage/{VERSION}"));
    for flag in [
        "-H",
        "--header",
        "-b",
        "--cookie",
        "-c",
        "--cookie-jar",
        "-u",
        "--user",
        "-e",
        "--referer",
        "-d",
        "--data",
        "-n",
        "--netrc",
        "-A",
        "-K",
        "--config",
    ] {
        assert!(!args.iter().any(|a| a == flag), "{flag}: {args:?}");
    }
    // HTTPS only, on redirects too; bounded in time and size.
    for (flag, value) in [
        ("--proto", "=https"),
        ("--proto-redir", "=https"),
        ("--max-time", "15"),
    ] {
        let at = args.iter().position(|a| a == flag).unwrap();
        assert_eq!(args[at + 1], value, "{flag}");
    }
    assert!(args.iter().any(|a| a == "--max-filesize"));
    assert!(call.max_output <= 1 << 20);
    let url = args.last().unwrap();
    assert_eq!(url, release::RELEASES_API);
    assert!(!url.contains('?') && !url.contains('#'));
    assert!(url.starts_with("https://"));

    // The same version is no update.
    let w = World::new();
    w.run()
        .on("curl", [""; 0])
        .ok(&answer(&format!("v{VERSION}")));
    let Checked::Info(info) = update::check(&w.ctx()) else {
        panic!("not checked")
    };
    assert!(!info.newer);
}

#[test]
fn test_no_usable_answer_is_not_checked_and_never_up_to_date() {
    covers!("F-SET-10");
    // Longer than the cap: the runner cuts it there and says so.
    let truncated = Outcome::Ran {
        status: 0,
        out: format!(
            r#"{{"tag_name":"v99.0.0","body":"{}"}}"#,
            "x".repeat(1 << 20)
        ),
        err: String::new(),
        truncated: false,
    };
    let cases: Vec<(&str, Outcome)> = vec![
        ("missing curl", Outcome::NotFound),
        ("no answer", Outcome::NoAnswer),
        (
            "an HTTP error",
            Outcome::Ran {
                status: 22,
                out: String::new(),
                err: "The requested URL returned error: 403".into(),
                truncated: false,
            },
        ),
        (
            "garbage",
            Outcome::Ran {
                status: 0,
                out: "<html>".into(),
                err: String::new(),
                truncated: false,
            },
        ),
        (
            "a tag that is no version",
            Outcome::Ran {
                status: 0,
                out: answer("v1.0.0/../../x"),
                err: String::new(),
                truncated: false,
            },
        ),
        ("a cut answer", truncated),
    ];
    for (what, outcome) in cases {
        let w = World::new();
        w.run().on("curl", [""; 0]).answer(outcome);
        let ctx = w.ctx();
        assert!(
            matches!(update::check(&ctx), Checked::NotChecked(_)),
            "{what}"
        );
        let err = ops::setup::update(&ctx, Caller::Local).unwrap_err();
        assert_eq!(err.code, Code::UpdateFailed, "{what}");
    }
}

#[test]
fn test_the_release_page_is_passed_on_only_below_the_projects_releases() {
    covers!("F-SET-10");
    for page in [
        "https://example.org/slooock-dev/podstage/releases/tag/v99.0.0",
        "http://github.com/slooock-dev/podstage/releases/tag/v99.0.0",
        "javascript:alert(1)",
        "https://github.com/slooock-dev/podstage/releases/",
        "https://github.com/slooock-dev/podstage/releases/tag/v1\" onclick=\"x",
        "https://github.com/slooock-dev/podstage-fork/releases/tag/v99.0.0",
        // Dot segments climb out of the release pages once resolved.
        "https://github.com/slooock-dev/podstage/releases/../../other/releases/tag/v1",
        "https://github.com/slooock-dev/podstage/releases/tag/../../../../x",
        "https://github.com/slooock-dev/podstage/releases/./tag/v99.0.0",
        "https://github.com/slooock-dev/podstage/releases/%2e%2e/%2E%2E/other",
        "https://github.com/slooock-dev/podstage/releases/tag/.%2E/v1",
    ] {
        let w = World::new();
        w.run().on("curl", [""; 0]).ok(&answer_at("v99.0.0", page));
        let ctx = w.ctx();
        assert!(
            matches!(update::check(&ctx), Checked::NotChecked(_)),
            "{page}"
        );
        let err = ops::setup::update(&ctx, Caller::Local).unwrap_err();
        assert_eq!(err.code, Code::UpdateFailed, "{page}");
    }
    // No page at all is no usable answer either.
    let w = World::new();
    w.run().on("curl", [""; 0]).ok(r#"{"tag_name":"v99.0.0"}"#);
    assert!(matches!(update::check(&w.ctx()), Checked::NotChecked(_)));
    assert!(release::RELEASE_PAGES.starts_with("https://"));
}

/// An answer whose `body` is `body` (no key for None).
fn answer_with_body(body: Option<serde_json::Value>) -> String {
    let mut answer: serde_json::Value = serde_json::from_str(&answer("v99.0.0")).unwrap();
    let object = answer.as_object_mut().unwrap();
    object.remove("body");
    if let Some(body) = body {
        object.insert("body".into(), body);
    }
    answer.to_string()
}

fn image_rebuild(body: Option<serde_json::Value>) -> bool {
    let w = World::new();
    w.run().on("curl", [""; 0]).ok(&answer_with_body(body));
    match update::check(&w.ctx()) {
        Checked::Info(info) => info.image_rebuild,
        Checked::NotChecked(why) => panic!("not checked: {why}"),
    }
}

#[test]
fn test_the_release_notes_tell_whether_the_image_needs_a_rebuild() {
    covers!("F-SET-10");
    let said = |text: &str| Some(serde_json::Value::String(text.to_owned()));
    assert!(image_rebuild(said(
        "## Changes\n- Requires an Image Rebuild after the update.\n"
    )));
    assert!(!image_rebuild(said("## Changes\n- Faster menus.\n")));
    // Both words count, wherever they stand, as the version before read it.
    assert!(!image_rebuild(said("rebuild the cache")));
    // No body, or one that is no text: nothing is said.
    assert!(!image_rebuild(None));
    assert!(!image_rebuild(Some(serde_json::Value::Null)));
    assert!(!image_rebuild(Some(serde_json::json!([
        "image", "rebuild"
    ]))));
    // Only the first part of a long body is read: a mention past it is
    // not seen, one within it is.
    let filler = "x".repeat(update::NOTES_READ);
    assert!(!image_rebuild(said(&format!("{filler} image rebuild"))));
    assert!(image_rebuild(said(&format!("image rebuild {filler}"))));
    // A cut inside a character is no failure.
    let wide = format!("a{}image rebuild", "\u{e9}".repeat(update::NOTES_READ / 2));
    assert!(!image_rebuild(said(&wide)));
}
