//! The catalog lookup.

use podstage_core::i18n::tr;
use podstage_testkit::covers;

#[test]
fn test_english_is_the_key_and_the_fallback_with_named_placeholders() {
    covers!("F-I18-01");
    assert_eq!(tr("de", "Quit", &[]), "Beenden");
    assert_eq!(tr("en", "Quit", &[]), "Quit");
    assert_eq!(tr("fr", "Quit", &[]), "Quit");
    // Keys that are no literal in the call are no keys of the catalog check.
    let absent = String::from("No such entry");
    assert_eq!(tr("de", &absent, &[]), absent);
    assert_eq!(
        tr("de", "Stop {name}", &[("name", "stream-a")]),
        "stream-a stoppen"
    );
    // Without arguments nothing is filled; a value is never scanned again.
    assert_eq!(tr("en", "Stop {name}", &[]), "Stop {name}");
    let two = String::from("{a} and {b}");
    assert_eq!(tr("en", &two, &[("a", "{b}"), ("b", "c")]), "{b} and c");
}
