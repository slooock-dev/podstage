//! `cargo xtask catalog`: checks `i18n/de.toml` against the code that uses it.
//!
//! `--emit` writes the files the web UI loads, `web/i18n/<lang>.json`, from
//! `de.toml` and `i18n/codes.toml` (the sentences shown for codes). The gate
//! fails on a generated file that differs from the sources: the web UI
//! would not follow them, silently.
//!
//! Rules, in this order: the file parses; no key or value holds an em-dash
//! or en-dash; key and value hold the same `{name}` placeholders; every key
//! the code uses has an entry and no lookup outside the list of
//! `catalog/computed.rs` has a computed key; every entry is used.
//!
//! A used key is the string literal passed as the second argument of
//! `tr(lang, "key", args)` or as the argument of `tr_key!("key")` under
//! `crates/` (the surfaces client and launcher included, through the `tr`
//! `podstage-sdlui` takes from `podstage-proto`), and the literal first argument of `t(` or `K(` under `web/`
//! (the convention of `i18n.mjs`), and every sentence of `codes.toml`. A
//! computed argument (concatenation, a ternary, a variable) is invisible to
//! this scan, which is the reason such keys must be marked `tr_key!` or `K`.
//! A lookup `tr("en", ..)` gives the key back unchanged, so it uses no
//! entry, also around `tr_key!`: its German would reach no reader.
//! Test folders under `crates/` are free to compute keys.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::walk::{self, Skip};
use crate::jslex::{self, Tok as JsTok, Token as JsToken};
use crate::rustlex::{Tok, Token, lex, macro_string_args};

mod computed;
mod emit;

const STREAM_PAGE: &str = "clients/android/app/src/main/assets/play";

use emit::code_sentences;
pub use emit::{check_emitted, emit};

const CATALOG: &str = "i18n/de.toml";
/// Build output and installed packages are no code of the tree.
const SKIP: Skip = Skip {
    names: &["target", "node_modules"],
    ..Skip::NOTHING
};
const EM_DASH: char = '\u{2014}';
const EN_DASH: char = '\u{2013}';

/// `cargo xtask catalog [--emit] [--root PATH]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let (root, given) = super::options(args, &["--emit"])?;
    check(&root)?;
    if given.contains(&"--emit") {
        emit(&root)?;
    }
    Ok(())
}

/// The gate step.
pub fn run_gate() -> Result<(), String> {
    run(&[])?;
    check_emitted(Path::new("."))
}

pub fn check(root: &Path) -> Result<(), String> {
    let path = root.join(CATALOG);
    let text = fs::read_to_string(&path).map_err(|e| format!("cannot read {CATALOG}: {e}"))?;
    let table: toml::Table = text
        .parse()
        .map_err(|e| format!("{CATALOG} does not parse: {e}"))?;
    let mut entries = Vec::new();
    for (key, value) in &table {
        let value = value
            .as_str()
            .ok_or_else(|| format!("{CATALOG}: the value of {key:?} is not a string"))?;
        entries.push((key.as_str(), value));
    }

    let dashed: Vec<_> = entries
        .iter()
        .filter(|(k, v)| has_dash(k) || has_dash(v))
        .map(|(k, _)| *k)
        .collect();
    report("entries with an em-dash or en-dash (dash)", &dashed)?;

    let unequal: Vec<_> = entries
        .iter()
        .filter(|(k, v)| placeholders(k) != placeholders(v))
        .map(|(k, _)| *k)
        .collect();
    report("entries whose placeholders differ (placeholder)", &unequal)?;

    let mut used = BTreeSet::new();
    let mut hidden = Vec::new();
    let name = |file: &Path| {
        let rel = file.strip_prefix(root).unwrap_or(file);
        rel.to_string_lossy().into_owned()
    };
    for file in walk::files(&root.join("crates"), &["rs"], SKIP)? {
        let src = read(&file)?;
        used.extend(rust_keys(&src));
        let name = name(&file);
        if !name.contains("/tests/") {
            hidden.extend(computed::unlisted(&name, computed::rust_computed(&src)));
        }
    }
    // The stream page of the Android app looks its texts up in the web
    // catalog, which the app bundles.
    let mut pages = walk::files(&root.join("web"), &["mjs", "js"], SKIP)?;
    pages.extend(walk::files(&root.join(STREAM_PAGE), &["mjs", "js"], SKIP)?);
    for file in pages {
        let src = read(&file)?;
        let found = js_scan(&src);
        used.extend(found.keys);
        hidden.extend(computed::unlisted(&name(&file), found.computed));
    }
    used.extend(code_sentences(root)?);
    let hidden: Vec<&str> = hidden.iter().map(String::as_str).collect();
    report("lookups with a computed key (computed)", &hidden)?;
    let known: BTreeSet<&str> = entries.iter().map(|(k, _)| *k).collect();
    let missing: Vec<_> = used
        .iter()
        .map(String::as_str)
        .filter(|k| !known.contains(k))
        .collect();
    report("keys used in code without an entry (missing)", &missing)?;

    let unused: Vec<_> = known
        .iter()
        .copied()
        .filter(|k| !used.contains(*k))
        .collect();
    report("entries no code uses (unused)", &unused)?;
    Ok(())
}

fn report(what: &str, keys: &[&str]) -> Result<(), String> {
    if keys.is_empty() {
        return Ok(());
    }
    let list: Vec<String> = keys.iter().map(|k| format!("  {k:?}")).collect();
    Err(format!("{CATALOG}: {what}:\n{}", list.join("\n")))
}

fn has_dash(text: &str) -> bool {
    text.contains([EM_DASH, EN_DASH])
}

/// The names of the `{name}` placeholders of a text.
fn placeholders(text: &str) -> BTreeSet<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut found = BTreeSet::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '{' {
            let name: String = chars[i + 1..]
                .iter()
                .take_while(|c| c.is_alphanumeric() || **c == '_')
                .collect();
            if !name.is_empty() && chars.get(i + 1 + name.chars().count()) == Some(&'}') {
                found.insert(name);
            }
        }
        i += 1;
    }
    found
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

// ---- source scanning -----------------------------------------------------

/// Keys of `tr(lang, "key", ..)` and `tr_key!("key")` calls in Rust source.
fn rust_keys(src: &str) -> BTreeSet<String> {
    let toks = without_english(lex(src));
    let mut keys: BTreeSet<String> = macro_string_args(&toks, "tr_key")
        .into_iter()
        .map(|(key, _)| key)
        .collect();
    for (i, w) in toks.windows(2).enumerate() {
        if let [Tok::Ident(name), Tok::Punct('(')] = [&w[0].tok, &w[1].tok]
            && name == "tr"
            && let Some(key) = second_argument(&toks[i + 2..])
        {
            keys.insert(key);
        }
    }
    keys
}

/// `toks` without the calls `tr("en", ..)`.
fn without_english(toks: Vec<Token>) -> Vec<Token> {
    let mut drop = vec![false; toks.len()];
    for (i, w) in toks.windows(3).enumerate() {
        if let [Tok::Ident(name), Tok::Punct('('), Tok::Str(lang)] =
            [&w[0].tok, &w[1].tok, &w[2].tok]
            && name == "tr"
            && lang == "en"
        {
            let mut depth = 0usize;
            for (k, t) in toks.iter().enumerate().skip(i) {
                drop[k] = true;
                match t.tok {
                    Tok::Punct('(') => depth += 1,
                    Tok::Punct(')') => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    toks.into_iter()
        .zip(drop)
        .filter_map(|(t, d)| (!d).then_some(t))
        .collect()
}

/// The literal that is the whole second argument of a call whose arguments
/// start at `toks[0]`.
fn second_argument(toks: &[Token]) -> Option<String> {
    let mut depth = 0usize;
    let mut k = 0;
    while k < toks.len() {
        match toks[k].tok {
            Tok::Punct('(' | '[' | '{') => depth += 1,
            Tok::Punct(')' | ']' | '}') if depth == 0 => return None,
            Tok::Punct(')' | ']' | '}') => depth -= 1,
            Tok::Punct(',') if depth == 0 => break,
            _ => {}
        }
        k += 1;
    }
    match (toks.get(k + 1)?, toks.get(k + 2)?) {
        (
            Token {
                tok: Tok::Str(key), ..
            },
            Token {
                tok: Tok::Punct(',' | ')'),
                ..
            },
        ) => Some(key.clone()),
        _ => None,
    }
}

/// What the `t(..)` and `K(..)` calls of JavaScript source pass.
#[derive(Default)]
struct JsFound {
    /// Literal first arguments.
    keys: BTreeSet<String>,
    /// First arguments that are no literal, and `t` for each place that
    /// hands the function on as an argument.
    computed: Vec<String>,
}

/// The calls of JavaScript source, including calls inside `${ }` of
/// template literals.
fn js_scan(src: &str) -> JsFound {
    let c: Vec<char> = src.chars().collect();
    let mut found = JsFound::default();
    js_calls(&c, &jslex::lex(&c), &mut found);
    found
}

fn js_calls(c: &[char], toks: &[JsToken], found: &mut JsFound) {
    let mut k = 0;
    while k < toks.len() {
        match &toks[k].tok {
            JsTok::Template(_, parts) | JsTok::Broken(parts) => {
                for part in parts {
                    js_calls(c, part, found);
                }
            }
            JsTok::Ident(word) if word == "t" || word == "K" => js_use(c, toks, k, found),
            JsTok::Ident(word) if word == "import" => {
                // The names of an import list are no uses.
                while k + 1 < toks.len()
                    && !matches!(toks[k + 1].tok, JsTok::Str(_) | JsTok::Broken(_))
                {
                    k += 1;
                }
            }
            _ => {}
        }
        k += 1;
    }
}

/// The `t` or `K` at `toks[k]`: a call, the function handed on, or
/// neither (a property `a.t`, the definition `function t(`).
fn js_use(c: &[char], toks: &[JsToken], k: usize, found: &mut JsFound) {
    let before = k.checked_sub(1).map(|p| &toks[p].tok);
    let tok = |at: usize| toks.get(at).map(|t| &t.tok);
    match (before, tok(k + 1)) {
        (Some(JsTok::Punct('.')), _) => {}
        (Some(JsTok::Ident(word)), Some(JsTok::Punct('('))) if word == "function" => {}
        (_, Some(JsTok::Punct('('))) => match (tok(k + 2), tok(k + 3)) {
            (Some(JsTok::Str(key)), Some(JsTok::Punct(',' | ')'))) => {
                found.keys.insert(key.clone());
            }
            _ => found.computed.push(js_argument(c, &toks[k + 2..])),
        },
        (Some(JsTok::Punct('(' | ',')), Some(JsTok::Punct(',' | ')')))
            if toks[k].tok == JsTok::Ident("t".to_owned()) =>
        {
            found.computed.push("t".to_owned());
        }
        _ => {}
    }
}

/// The source text of the argument that starts at `toks[0]`.
fn js_argument(c: &[char], toks: &[JsToken]) -> String {
    let Some(first) = toks.first() else {
        return String::new();
    };
    let mut depth = 0usize;
    let mut end = toks.last().map_or(first.start, |t| t.end);
    for t in toks {
        match t.tok {
            JsTok::Punct('(' | '[' | '{') => depth += 1,
            JsTok::Punct(')' | ']' | '}' | ',') if depth == 0 => {
                end = t.start;
                break;
            }
            JsTok::Punct(')' | ']' | '}') => depth -= 1,
            _ => {}
        }
    }
    let text: String = c[first.start..end].iter().collect();
    text.trim().to_owned()
}

#[cfg(test)]
mod tests;
