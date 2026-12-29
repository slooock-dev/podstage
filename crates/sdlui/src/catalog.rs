//! Catalog lookup of the client and the launcher. The English source text is
//! the key; `i18n/de.toml` at the repository root holds the German text and
//! is built into the binary.

use std::collections::HashMap;
use std::sync::OnceLock;

const GERMAN: &str = include_str!("../../../i18n/de.toml");

/// Parsed on first use. A catalog that does not parse (the gate refuses one)
/// reads as empty: every text stays English.
fn german() -> &'static HashMap<String, String> {
    static CATALOG: OnceLock<HashMap<String, String>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        toml::from_str(GERMAN).unwrap_or_else(|e| {
            log::error!("i18n/de.toml does not parse, texts stay English: {e}");
            HashMap::new()
        })
    })
}

/// `key` in `lang` with its `{name}` placeholders filled from `args`: the
/// German entry for `lang == "de"`, else and without an entry the key. The
/// caller names the language; nothing here reads the environment. A value is
/// never scanned for placeholders, an unknown placeholder stays. `xtask
/// catalog` finds the key only as a string literal here or in
/// [`tr_key!`](crate::tr_key).
pub fn tr(lang: &str, key: &str, args: &[(&str, &str)]) -> String {
    let mut rest = match lang {
        "de" => german().get(key).map_or(key, String::as_str),
        _ => key,
    };
    let mut out = String::with_capacity(rest.len());
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open + 1..];
        let found = rest.find('}').and_then(|end| {
            let (name, value) = args.iter().find(|(n, _)| *n == &rest[..end])?;
            Some((name.len(), *value))
        });
        match found {
            Some((len, value)) => {
                out.push_str(value);
                rest = &rest[len + 1..];
            }
            None => out.push('{'),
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
