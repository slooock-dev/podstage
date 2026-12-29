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
//! `crates/` (the surfaces client and launcher included, through `tr` and
//! `tr_key!` of `podstage-sdlui`), and the literal first argument of `t(` or `K(` under `web/`
//! (the convention of `i18n.mjs`), and every sentence of `codes.toml`. A
//! computed argument (concatenation, a ternary, a variable) is invisible to
//! this scan, which is the reason such keys must be marked `tr_key!` or `K`.
//! A lookup `tr("en", ..)` gives the key back unchanged, so it uses no
//! entry, also around `tr_key!`: its German would reach no reader.
//! Test folders under `crates/` are free to compute keys.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::rustlex::{Tok, Token, lex, macro_string_args};

mod computed;
mod emit;

const STREAM_PAGE: &str = "clients/android/app/src/main/assets/play";

use emit::code_sentences;
pub use emit::{check_emitted, emit};

const CATALOG: &str = "i18n/de.toml";
const EM_DASH: char = '\u{2014}';
const EN_DASH: char = '\u{2013}';

/// `cargo xtask catalog [--emit] [--root PATH]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let mut emit_files = false;
    let mut root = PathBuf::from(".");
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--emit" => emit_files = true,
            "--root" => root = PathBuf::from(it.next().ok_or("--root needs a path")?),
            other => return Err(format!("unknown option {other}")),
        }
    }
    check(&root)?;
    if emit_files {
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
    for file in files_under(&root.join("crates"), &["rs"]) {
        let src = read(&file)?;
        used.extend(rust_keys(&src));
        let name = name(&file);
        if !name.contains("/tests/") {
            hidden.extend(computed::unlisted(&name, computed::rust_computed(&src)));
        }
    }
    // The stream page of the Android app looks its texts up in the web
    // catalog, which the app bundles.
    let pages = [root.join("web"), root.join(STREAM_PAGE)];
    for file in pages
        .iter()
        .flat_map(|dir| files_under(dir, &["mjs", "js"]))
    {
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

/// Files with one of the extensions under `dir`, sorted; none for a missing
/// folder. `target` and `node_modules` are skipped.
fn files_under(dir: &Path, exts: &[&str]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(read_dir) = fs::read_dir(&d) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            if path.is_dir() {
                if name != "target" && name != "node_modules" {
                    stack.push(path);
                }
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| exts.contains(&e))
            {
                out.push(path);
            }
        }
    }
    out.sort();
    out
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

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn skip_ws(c: &[char], mut i: usize) -> usize {
    while i < c.len() && c[i].is_whitespace() {
        i += 1;
    }
    i
}

/// A JS quoted literal at `i` closed by `quote`, escapes decoded. It ends at
/// a newline unless `quote` is a backtick.
fn quoted(c: &[char], i: usize, quote: char) -> Option<(String, usize)> {
    if c.get(i) != Some(&quote) {
        return None;
    }
    let mut out = String::new();
    let mut j = i + 1;
    while j < c.len() {
        match c[j] {
            q if q == quote => return Some((out, j + 1)),
            '\n' if quote != '`' => return None,
            '\\' => {
                j += 1;
                match c.get(j)? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    '0' => out.push('\0'),
                    '\n' => {
                        j = skip_ws(c, j + 1);
                        continue;
                    }
                    'u' if c.get(j + 1) == Some(&'{') => {
                        let end = c[j..].iter().position(|x| *x == '}')? + j;
                        let hex: String = c[j + 2..end].iter().collect();
                        out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                        j = end;
                    }
                    other => out.push(*other),
                }
            }
            ch => out.push(ch),
        }
        j += 1;
    }
    None
}

/// Past a `//` or `/* */` comment at `i`; `i` itself when there is none.
fn comment_end(c: &[char], i: usize) -> usize {
    if c.get(i) != Some(&'/') {
        return i;
    }
    match c.get(i + 1) {
        Some('/') => c[i..]
            .iter()
            .position(|x| *x == '\n')
            .map_or(c.len(), |p| i + p),
        Some('*') => (i + 2..c.len().saturating_sub(1))
            .find(|&k| c[k] == '*' && c[k + 1] == '/')
            .map_or(c.len(), |k| k + 2),
        _ => i,
    }
}

/// True when the argument literal ending at `end` is the whole argument.
fn ends_argument(c: &[char], end: usize) -> bool {
    matches!(c.get(skip_ws(c, end)), Some(',') | Some(')'))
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
    js_code(&c, &mut 0, false, &mut found);
    found
}

fn js_code(c: &[char], i: &mut usize, in_template: bool, found: &mut JsFound) {
    let mut depth = 0usize;
    while *i < c.len() {
        let next = comment_end(c, *i);
        if next != *i {
            *i = next;
            continue;
        }
        match c[*i] {
            '"' | '\'' => {
                *i = quoted(c, *i, c[*i]).map_or(*i + 1, |(_, end)| end);
            }
            '`' => js_template(c, i, found),
            '{' => {
                depth += 1;
                *i += 1;
            }
            '}' => {
                if in_template && depth == 0 {
                    *i += 1;
                    return;
                }
                depth = depth.saturating_sub(1);
                *i += 1;
            }
            ch if is_ident(ch) => {
                let start = *i;
                while *i < c.len() && is_ident(c[*i]) {
                    *i += 1;
                }
                let call = (start == 0 || !matches!(c[start - 1], '.')) && *i - start == 1;
                if call && matches!(c[start], 't' | 'K') {
                    js_use(c, start, *i, found);
                } else if c[start..*i].iter().copied().eq("import".chars()) {
                    // The names of an import list are no uses.
                    while *i < c.len() && !matches!(c[*i], '"' | '\'') {
                        *i += 1;
                    }
                }
            }
            _ => *i += 1,
        }
    }
}

/// The `t` or `K` at `start..end`: a call, the function handed on, or
/// neither.
fn js_use(c: &[char], start: usize, end: usize, found: &mut JsFound) {
    let before: String = c[..start].iter().collect();
    let before = before.trim_end();
    let next = skip_ws(c, end);
    match c.get(next) {
        Some('(') if !before.ends_with("function") => {
            let at = skip_ws(c, next + 1);
            match js_literal(c, at) {
                Some((key, end)) if ends_argument(c, end) => {
                    found.keys.insert(key);
                }
                _ => found.computed.push(js_argument(c, at)),
            }
        }
        Some(',' | ')') if c[start] == 't' && before.ends_with(['(', ',']) => {
            found.computed.push("t".to_owned());
        }
        _ => {}
    }
}

/// The source text of the argument that starts at `i`.
fn js_argument(c: &[char], i: usize) -> String {
    let mut depth = 0usize;
    let mut k = i;
    while k < c.len() {
        match c[k] {
            '"' | '\'' | '`' => {
                k = quoted(c, k, c[k]).map_or(k + 1, |(_, end)| end);
                continue;
            }
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth == 0 => break,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => break,
            _ => {}
        }
        k += 1;
    }
    let text: String = c[i..k].iter().collect();
    text.trim().to_owned()
}

/// A JS string or `${`-free template literal at `i`.
fn js_literal(c: &[char], i: usize) -> Option<(String, usize)> {
    match c.get(i)? {
        '"' | '\'' => quoted(c, i, c[i]),
        '`' => {
            let (text, end) = quoted(c, i, '`')?;
            (!text.contains("${")).then_some((text, end))
        }
        _ => None,
    }
}

/// Scans a template literal at `*i`, descending into its `${ }` parts.
fn js_template(c: &[char], i: &mut usize, found: &mut JsFound) {
    *i += 1;
    while *i < c.len() {
        match c[*i] {
            '\\' => *i += 2,
            '`' => {
                *i += 1;
                return;
            }
            '$' if c.get(*i + 1) == Some(&'{') => {
                *i += 2;
                js_code(c, i, true, found);
            }
            _ => *i += 1,
        }
    }
}

#[cfg(test)]
mod tests;
