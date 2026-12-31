//! Lookups whose key is not a string literal. The scan cannot read such a
//! key: its entry counts as unused, gets removed, and the text turns
//! English without a failure. Each one that stays is listed here with the
//! place its keys come from, which the scan does read.

use crate::rustlex::{Tok, lex};

/// `(file, key argument)`.
const LISTED: &[(&str, &str)] = &[
    // tk(): [key, params] texts marked K, in manage/games_model.mjs.
    ("web/js/i18n.mjs", "key"),
    // codeText, whyText: the [codes] and [why] tables of codes.toml.
    ("web/js/i18n.mjs", "sentence"),
    // blockerLabel, gameStatusText, gameKindText: the tables of codes.toml.
    ("web/js/i18n.mjs", "label"),
    // These return K texts of manage/games_model.mjs.
    ("web/js/manage/addgames.mjs", "sourceLabelKey(name, true)"),
    ("web/js/manage/addgames.mjs", "sourceLabelKey(name)"),
    ("web/js/manage/addgames.mjs", "startKindKey(row.start_kind)"),
    (
        "web/js/manage/game_editor.mjs",
        "autostartKey(names.length)",
    ),
    // The left-out reason: a tr_key! sentence of
    // core/src/games/model/leave.rs; other reasons stay English.
    ("web/js/manage/game_editor.mjs", "a.left_out"),
    ("web/js/manage/game_prefix.mjs", "backupWhy(b.why)"),
    // prefixRows and sharedChoices: K texts, or the host's own reason.
    ("web/js/manage/game_prefix.mjs", "reason"),
    ("web/js/manage/game_prefix.mjs", "key"),
    // Labels marked tr_key! in core/src/setup/uninstall/items.rs.
    ("web/js/manage/setup_uninstall.mjs", "item.label"),
    // t handed to diffLines, which calls it on the K texts of FIELD_LABELS.
    ("web/js/manage/takeover.mjs", "t"),
    // The tr_key! constants of the file.
    ("crates/core/src/prefix/backups.rs", "self.as_str()"),
    // code_sentence: the [codes] table of codes.toml, built into the binary.
    ("crates/core/src/i18n.rs", "sentence"),
];

/// The computed keys of `file` that are not listed, as `file: argument`.
pub(super) fn unlisted(file: &str, computed: Vec<String>) -> impl Iterator<Item = String> {
    computed
        .into_iter()
        .filter(move |key| !LISTED.contains(&(file, key.as_str())))
        .map(move |key| format!("{file}: {key}"))
}

/// The key arguments of `tr(lang, key, ..)` calls in Rust source that are
/// neither a literal nor `tr_key!` of one.
pub(super) fn rust_computed(src: &str) -> Vec<String> {
    let toks: Vec<Tok> = lex(src).into_iter().map(|t| t.tok).collect();
    let mut found = Vec::new();
    for (i, w) in toks.windows(2).enumerate() {
        let [Tok::Ident(name), Tok::Punct('(')] = [&w[0], &w[1]] else {
            continue;
        };
        let definition = i > 0 && toks[i - 1] == Tok::Ident("fn".to_owned());
        if name != "tr" || definition {
            continue;
        }
        if let Some(key) = second(&toks[i + 2..])
            && !is_literal(key)
        {
            found.push(key.iter().map(text).collect());
        }
    }
    found
}

/// The tokens of the second argument of a call whose arguments start at
/// `toks[0]`.
fn second(toks: &[Tok]) -> Option<&[Tok]> {
    let mut depth = 0usize;
    let mut start = None;
    for (k, tok) in toks.iter().enumerate() {
        match tok {
            Tok::Punct('(' | '[' | '{') => depth += 1,
            Tok::Punct(')' | ']' | '}') if depth == 0 => return start.map(|s| &toks[s..k]),
            Tok::Punct(')' | ']' | '}') => depth -= 1,
            Tok::Punct(',') if depth == 0 => match start {
                Some(s) => return Some(&toks[s..k]),
                None => start = Some(k + 1),
            },
            _ => {}
        }
    }
    None
}

/// A string literal, or `tr_key!("..")` with or without a path.
fn is_literal(key: &[Tok]) -> bool {
    match key {
        [Tok::Str(_)] => true,
        [Tok::Ident(_), Tok::PathSep, rest @ ..] => is_literal(rest),
        [
            Tok::Ident(name),
            Tok::Punct('!'),
            Tok::Punct('('),
            Tok::Str(_),
            Tok::Punct(')'),
        ] => name == "tr_key",
        _ => false,
    }
}

fn text(tok: &Tok) -> String {
    match tok {
        Tok::Ident(s) => s.clone(),
        Tok::PathSep => "::".to_owned(),
        Tok::Punct(c) => c.to_string(),
        Tok::Str(s) => format!("{s:?}"),
        Tok::Lit => "_".to_owned(),
        Tok::Lifetime(s) => format!("'{s}"),
    }
}
