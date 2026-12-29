//! Catalog lookup. The English source text is the key; `i18n/de.toml` at
//! the repository root holds the German text and is built into the binary.

use std::collections::HashMap;
use std::sync::OnceLock;

use podstage_proto::Code;

/// `i18n/de.toml`, embedded at compile time.
const GERMAN: &str = include_str!("../../../i18n/de.toml");

/// The German catalog, parsed on first use. A catalog that does not parse
/// (the gate's `xtask catalog` refuses one) reads as empty: every text
/// stays English.
fn german() -> &'static HashMap<String, String> {
    static CATALOG: OnceLock<HashMap<String, String>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        toml::from_str(GERMAN).unwrap_or_else(|e| {
            log::error!("i18n/de.toml does not parse, texts stay English: {e}");
            HashMap::new()
        })
    })
}

/// `key` in `lang` with its `{name}` placeholders filled from `args`. For
/// `lang == "de"` the German entry; for any other language, and for a key
/// without an entry, the key itself. A placeholder without an argument
/// stays as it is; an argument value is inserted as is, never scanned for
/// placeholders. `xtask catalog` finds the key only as a string literal
/// here or in [`tr_key!`](crate::tr_key).
pub fn tr(lang: &str, key: &str, args: &[(&str, &str)]) -> String {
    let text = match lang {
        "de" => german().get(key).map_or(key, String::as_str),
        _ => key,
    };
    fill(text, args)
}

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

pub(crate) fn fill(text: &str, args: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let name_len = after
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(after.len());
        let value = after[name_len..]
            .starts_with('}')
            .then(|| args.iter().find(|(n, _)| *n == &after[..name_len]))
            .flatten();
        match value {
            Some((_, value)) => {
                out.push_str(value);
                rest = &after[name_len + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Marks a catalog key that is passed around before its lookup; expands to
/// the literal. `xtask catalog` reads the argument as a used key.
#[macro_export]
macro_rules! tr_key {
    ($key:literal) => {
        $key
    };
}
