//! Catalog lookup of every Rust surface. The English source text is the
//! key; `i18n/de.toml` at the repository root holds the German text and is
//! built into the binary.

use std::collections::HashMap;
use std::sync::OnceLock;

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

/// The language of the environment, the one rule of every program:
/// `PS_LANG`, else the first of `LC_ALL`, `LC_MESSAGES`, `LANG` that is set
/// and not empty. `de` when that value starts with `de`, else `en`. `var`
/// reads a variable.
pub fn env_lang(var: impl Fn(&str) -> Option<String>) -> &'static str {
    let value = ["PS_LANG", "LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| var(name).filter(|v| !v.is_empty()));
    match value {
        Some(v) if v.starts_with("de") => "de",
        _ => "en",
    }
}

/// `key` in `lang` with its `{name}` placeholders filled from `args`. For
/// `lang == "de"` the German entry; for any other language, and for a key
/// without an entry, the key itself. The caller names the language
/// ([`env_lang`]). `xtask catalog` finds the key only
/// as a string literal in the call or in `tr_key!`.
pub fn tr(lang: &str, key: &str, args: &[(&str, &str)]) -> String {
    let text = match lang {
        "de" => german().get(key).map_or(key, String::as_str),
        _ => key,
    };
    fill(text, args)
}

/// `text` with each `{name}` (letters, digits, `_`) that names an entry of
/// `args` replaced by its value. A placeholder without an argument stays
/// as it is; a value is inserted as is, never scanned for placeholders.
pub fn fill(text: &str, args: &[(&str, &str)]) -> String {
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

#[cfg(test)]
mod tests {
    use super::env_lang;

    #[test]
    fn test_one_rule_names_the_language_of_the_environment() {
        podstage_testkit::covers!("F-TRY-01", "F-I18-03");
        let cases: &[(&[(&str, &str)], &str)] = &[
            (&[], "en"),
            (&[("LANG", "de_DE.UTF-8")], "de"),
            (&[("LANG", "de-DE")], "de"),
            (&[("LANG", "en_US.UTF-8")], "en"),
            (&[("LANG", "C")], "en"),
            (&[("LANG", "fr_FR")], "en"),
            // The first set variable decides, a language without a catalog too.
            (&[("LC_ALL", "fr_FR"), ("LANG", "de_DE")], "en"),
            (&[("LC_ALL", "C"), ("LANG", "de_DE")], "en"),
            (&[("LC_ALL", "en_US"), ("LC_MESSAGES", "de_DE")], "en"),
            (&[("LC_MESSAGES", "de_DE"), ("LANG", "en_US")], "de"),
            (&[("LC_ALL", ""), ("LANG", "de_DE")], "de"),
            // LANGUAGE is not read.
            (&[("LANGUAGE", "de:en")], "en"),
            (&[("LANG", "en_US"), ("LANGUAGE", "de")], "en"),
            // PS_LANG wins when set and not empty.
            (&[("PS_LANG", "en"), ("LC_ALL", "de_DE")], "en"),
            (&[("PS_LANG", "de"), ("LANG", "en_US")], "de"),
            (&[("PS_LANG", "fr"), ("LANG", "de_DE")], "en"),
            (&[("PS_LANG", ""), ("LANG", "de_DE")], "de"),
        ];
        for (env, want) in cases {
            let got = env_lang(|name| {
                env.iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| (*v).to_owned())
            });
            assert_eq!(got, *want, "{env:?}");
        }
    }
}
