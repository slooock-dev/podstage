//! Catalog lookup: [`tr`] of `podstage-proto`, which every Rust surface
//! shares, and the sentences of the error codes.

use std::collections::HashMap;
use std::sync::OnceLock;

use podstage_proto::Code;
pub(crate) use podstage_proto::i18n::fill;
pub use podstage_proto::i18n::tr;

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

/// Marks a catalog key that is passed around before its lookup; expands to
/// the literal. `xtask catalog` reads the argument as a used key.
#[macro_export]
macro_rules! tr_key {
    ($key:literal) => {
        $key
    };
}
