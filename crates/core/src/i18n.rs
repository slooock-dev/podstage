//! Catalog lookup: [`tr`] of `podstage-proto`, which every Rust surface
//! shares, and the sentences of the error codes.

use std::collections::HashMap;
use std::sync::OnceLock;

use podstage_proto::api::StartAnswer;
pub(crate) use podstage_proto::i18n::fill;
pub use podstage_proto::i18n::tr;
use podstage_proto::{Blocker, Code};

/// The sentence of `i18n/codes.toml` (table `codes`, built into the
/// binary) for `code`, in `lang`: the one the web UI shows for it. None
/// for a code without one. A catalog that does not parse (the gate's
/// `xtask catalog` refuses one) has none.
pub fn code_sentence(lang: &str, code: Code) -> Option<String> {
    static SENTENCES: OnceLock<HashMap<String, String>> = OnceLock::new();
    let sentences = SENTENCES.get_or_init(|| {
        #[derive(serde::Deserialize)]
        struct Catalog {
            codes: HashMap<String, String>,
        }
        match toml::from_str::<Catalog>(include_str!("../../../i18n/codes.toml")) {
            Ok(catalog) => catalog.codes,
            Err(e) => {
                log::error!("i18n/codes.toml does not parse, sentences stay the detail: {e}");
                HashMap::new()
            }
        }
    });
    sentences
        .get(code.as_str())
        .map(|sentence| tr(lang, sentence, &[]))
}

/// The sentence of a start's `blocker`: its code's, and [`close_at_host`]
/// for a Steam of the desktop that the reader has no answer to close. The
/// web UI has the same rule (web/js/i18n.mjs `blockerText`).
pub fn blocker_sentence(lang: &str, blocker: &Blocker) -> Option<String> {
    if left_to_the_host(blocker) {
        return Some(close_at_host(lang));
    }
    code_sentence(lang, blocker.code)
}

/// The Steam of the desktop is in the way and the reader cannot answer that
/// it closes: a device that only plays, and a sign-in beside a Steam with
/// the same account.
pub fn left_to_the_host(blocker: &Blocker) -> bool {
    matches!(blocker.code, Code::DesktopSteam | Code::DesktopSteamAccount)
        && !blocker.answers.contains(&StartAnswer::ConfirmDesktopSteam)
}

/// The sentence for [`left_to_the_host`].
pub fn close_at_host(lang: &str) -> String {
    tr(
        lang,
        "Desktop Steam is open. Someone at the PC has to close it.",
        &[],
    )
}

/// Marks a catalog key that is passed around before its lookup; expands to
/// the literal. `xtask catalog` reads the argument as a used key.
#[macro_export]
macro_rules! tr_key {
    ($key:literal) => {
        $key
    };
}
