//! The token scan of one guarded file: flagged calls, refused imports and
//! out-of-line test modules.

use std::collections::BTreeMap;

use crate::rustlex::{Tok, Token};

use super::{FILE_FNS, FS_FNS, FSX_FNS, Hit, TestMod};

fn ident(t: Option<&Token>) -> Option<&str> {
    match t.map(|t| &t.tok) {
        Some(Tok::Ident(s)) => Some(s),
        _ => None,
    }
}

fn is(t: Option<&Token>, tok: &Tok) -> bool {
    t.map(|t| &t.tok) == Some(tok)
}

/// The index after the bracket group that opens at `i` (`[`, `(` or `{`).
fn group_end(toks: &[Token], i: usize) -> usize {
    let (open, close) = match &toks[i].tok {
        Tok::Punct('[') => ('[', ']'),
        Tok::Punct('(') => ('(', ')'),
        _ => ('{', '}'),
    };
    let mut depth = 0usize;
    let mut j = i;
    while j < toks.len() {
        match &toks[j].tok {
            Tok::Punct(c) if *c == open => depth += 1,
            Tok::Punct(c) if *c == close => {
                depth -= 1;
                if depth == 0 {
                    return j + 1;
                }
            }
            _ => {}
        }
        j += 1;
    }
    toks.len()
}

/// `#[cfg(test)]` at `i`; `#![cfg(test)]` counts with `inner`.
fn cfg_test_at(toks: &[Token], i: usize, inner: bool) -> bool {
    let mut j = i + 1;
    if inner {
        if !is(toks.get(j), &Tok::Punct('!')) {
            return false;
        }
        j += 1;
    }
    is(toks.get(i), &Tok::Punct('#'))
        && is(toks.get(j), &Tok::Punct('['))
        && ident(toks.get(j + 1)) == Some("cfg")
        && is(toks.get(j + 2), &Tok::Punct('('))
        && ident(toks.get(j + 3)) == Some("test")
        && is(toks.get(j + 4), &Tok::Punct(')'))
        && is(toks.get(j + 5), &Tok::Punct(']'))
}

/// Skips the item after a `#[cfg(test)]` that ends before `i`: further
/// attributes, then to the first `;` or brace group. The index after it and
/// the out-of-line test module it declares, if any.
fn skip_item(toks: &[Token], mut i: usize) -> (usize, Option<TestMod>) {
    let mut path = None;
    while is(toks.get(i), &Tok::Punct('#')) && is(toks.get(i + 1), &Tok::Punct('[')) {
        if ident(toks.get(i + 2)) == Some("path")
            && is(toks.get(i + 3), &Tok::Punct('='))
            && let Some(Tok::Str(p)) = toks.get(i + 4).map(|t| &t.tok)
        {
            path = Some(p.clone());
        }
        i = group_end(toks, i + 1);
    }
    let start = i;
    while i < toks.len() {
        match &toks[i].tok {
            Tok::Punct(';') => {
                let declared = (ident(toks.get(i.wrapping_sub(2))) == Some("mod"))
                    .then(|| ident(toks.get(i - 1)).map(str::to_owned))
                    .flatten()
                    .filter(|_| i >= start + 2);
                let module = match (path, declared) {
                    (Some(p), Some(_)) => Some(TestMod::Path(p)),
                    (None, Some(n)) => Some(TestMod::Name(n)),
                    _ => None,
                };
                return (i + 1, module);
            }
            Tok::Punct('{') => return (group_end(toks, i), None),
            _ => i += 1,
        }
    }
    (i, None)
}

/// One leaf of a `use` tree: its path (`self` kept, a glob as `*`), the
/// name it is brought in as, and its line.
struct Leaf {
    path: Vec<String>,
    alias: Option<String>,
    line: usize,
}

impl Leaf {
    /// The path without a final `self`.
    fn module(&self) -> &[String] {
        match self.path.split_last() {
            Some((last, rest)) if last == "self" => rest,
            _ => &self.path,
        }
    }

    /// As one flat `use`: `use std::fs as f`.
    fn spelled(&self) -> String {
        let mut out = format!("use {}", self.module().join("::"));
        if let Some(alias) = &self.alias {
            out.push_str(" as ");
            out.push_str(alias);
        }
        out
    }
}

/// The leaves of the `use` tree starting at `*i` below `prefix`; `*i`
/// ends after it.
fn use_tree(toks: &[Token], i: &mut usize, prefix: &[String], out: &mut Vec<Leaf>) {
    let mut path = prefix.to_vec();
    loop {
        match toks.get(*i).map(|t| &t.tok) {
            Some(Tok::PathSep) => *i += 1,
            Some(Tok::Ident(name)) if name != "as" => {
                path.push(name.clone());
                let line = toks[*i].line;
                *i += 1;
                if is(toks.get(*i), &Tok::PathSep) {
                    continue;
                }
                let mut alias = None;
                if ident(toks.get(*i)) == Some("as") {
                    alias = ident(toks.get(*i + 1)).map(str::to_owned);
                    *i += 2;
                }
                out.push(Leaf { path, alias, line });
                return;
            }
            Some(Tok::Punct('*')) => {
                path.push("*".to_owned());
                let line = toks[*i].line;
                *i += 1;
                out.push(Leaf {
                    path,
                    alias: None,
                    line,
                });
                return;
            }
            Some(Tok::Punct('{')) => {
                *i += 1;
                loop {
                    match toks.get(*i).map(|t| &t.tok) {
                        None => return,
                        Some(Tok::Punct('}')) => {
                            *i += 1;
                            return;
                        }
                        Some(Tok::Punct(',')) => *i += 1,
                        Some(_) => {
                            let before = *i;
                            use_tree(toks, i, &path, out);
                            if *i == before {
                                *i += 1;
                            }
                        }
                    }
                }
            }
            _ => return,
        }
    }
}

/// `std::fs` or `std::os::unix::fs`.
fn is_std_fs(module: &[String]) -> bool {
    let m: Vec<&str> = module.iter().map(String::as_str).collect();
    matches!(m.as_slice(), ["std", "fs"] | ["std", "os", "unix", "fs"])
}

/// The bare name a leaf brings in for a flagged function (`read` from
/// `std::fs`, `write_atomic` from `fsx`), with the call it stands for.
fn imported_fn(leaf: &Leaf) -> Option<(String, String)> {
    let (name, module) = leaf.path.split_last()?;
    let list = match module.last().map(String::as_str) {
        Some("fs") if !module.iter().any(|m| m == "rustix") => ("fs", FS_FNS),
        Some("fsx") => ("fsx", FSX_FNS),
        _ => return None,
    };
    list.1.contains(&name.as_str()).then(|| {
        let alias = leaf.alias.clone().unwrap_or_else(|| name.clone());
        (alias, format!("{}::{name}", list.0))
    })
}

/// Whether a leaf hides a flagged call from the scan: `std::fs`,
/// `std::os::unix::fs` or `fsx` under another name or as a glob, `File` or
/// `OpenOptions` under another name, `DirBuilder` under any.
fn hides_a_call(leaf: &Leaf) -> bool {
    let module = leaf.module();
    let renamed = |own: &str| leaf.alias.as_deref().is_some_and(|a| a != own);
    let is_fsx = |m: &[String]| m.last().is_some_and(|l| l == "fsx");
    if let Some((last, outer)) = module.split_last() {
        if last == "*" {
            return is_std_fs(outer) || is_fsx(outer);
        }
        if is_std_fs(outer) {
            return (matches!(last.as_str(), "File" | "OpenOptions") && renamed(last))
                || last == "DirBuilder";
        }
    }
    (is_std_fs(module) && renamed("fs")) || (is_fsx(module) && renamed("fsx"))
}

/// The flagged calls of one file outside `#[cfg(test)]` items, its refused
/// imports (`import` set), and its out-of-line test modules.
pub(super) fn scan(toks: &[Token], file: &str) -> (Vec<Hit>, Vec<TestMod>) {
    let mut hits = Vec::new();
    let mut tests = Vec::new();
    if (0..toks.len()).any(|i| cfg_test_at(toks, i, true)) {
        return (hits, tests);
    }
    // Bare names imported from `std::fs` or `fsx`, by the name in scope.
    let mut imported: BTreeMap<String, String> = BTreeMap::new();
    // The open named functions: name and the brace depth of their body.
    let mut funcs: Vec<(String, usize)> = Vec::new();
    let mut pending: Option<String> = None;
    let mut depth = 0usize;
    let mut i = 0;
    while i < toks.len() {
        if cfg_test_at(toks, i, false) {
            let (next, module) = skip_item(toks, i + 7);
            tests.extend(module);
            i = next;
            continue;
        }
        let t = &toks[i].tok;
        let line = toks[i].line;
        let func = || funcs.last().map(|(n, _)| n.clone()).unwrap_or_default();
        let prev = |k: usize| i.checked_sub(k).and_then(|j| toks.get(j));
        if let Tok::Ident(w) = t
            && w == "use"
        {
            let mut leaves = Vec::new();
            let mut j = i + 1;
            use_tree(toks, &mut j, &[], &mut leaves);
            for leaf in &leaves {
                if hides_a_call(leaf) {
                    hits.push(Hit {
                        file: file.to_owned(),
                        line: leaf.line,
                        func: func(),
                        call: leaf.spelled(),
                        import: true,
                    });
                } else if let Some((name, call)) = imported_fn(leaf) {
                    imported.insert(name, call);
                }
            }
            i = j.max(i + 1);
            continue;
        }
        let mut hit = |call: String| {
            hits.push(Hit {
                file: file.to_owned(),
                line,
                func: func(),
                call,
                import: false,
            })
        };
        match t {
            Tok::Punct('{') => {
                depth += 1;
                if let Some(name) = pending.take() {
                    funcs.push((name, depth));
                }
            }
            Tok::Punct('}') => {
                if funcs.last().is_some_and(|(_, d)| *d == depth) {
                    funcs.pop();
                }
                depth = depth.saturating_sub(1);
            }
            Tok::Punct(';') => pending = None,
            // `fn(u8)` is a pointer type, not an item: the name stays.
            Tok::Ident(w) if w == "fn" => {
                if let Some(name) = ident(toks.get(i + 1)) {
                    pending = Some(name.to_owned());
                }
            }
            Tok::Ident(w)
                if (w == "fs" || w == "fsx")
                    && is(toks.get(i + 1), &Tok::PathSep)
                    && !(is(prev(1), &Tok::PathSep) && ident(prev(2)) == Some("rustix")) =>
            {
                let list = if w == "fs" { FS_FNS } else { FSX_FNS };
                if let Some(name) = ident(toks.get(i + 2))
                    && list.contains(&name)
                {
                    hit(format!("{w}::{name}"));
                }
            }
            Tok::Ident(w)
                if w == "File"
                    && is(toks.get(i + 1), &Tok::PathSep)
                    && ident(toks.get(i + 2)).is_some_and(|n| FILE_FNS.contains(&n)) =>
            {
                hit(format!(
                    "File::{}",
                    ident(toks.get(i + 2)).unwrap_or_default()
                ));
            }
            Tok::Ident(w)
                if (w == "OpenOptions" || w == "DirBuilder")
                    && is(toks.get(i + 1), &Tok::PathSep) =>
            {
                hit(w.clone());
            }
            Tok::Ident(w)
                if (w == "read_dir" || w == "read_link")
                    && is(prev(1), &Tok::Punct('.'))
                    && is(toks.get(i + 1), &Tok::Punct('('))
                    && is(toks.get(i + 2), &Tok::Punct(')')) =>
            {
                hit(format!("Path::{w}"));
            }
            Tok::Ident(w)
                if imported.contains_key(w.as_str())
                    && !is(prev(1), &Tok::PathSep)
                    && !is(prev(1), &Tok::Punct('.'))
                    && !matches!(ident(prev(1)), Some("fn" | "let" | "mut")) =>
            {
                hit(imported[w.as_str()].clone());
            }
            _ => {}
        }
        i += 1;
    }
    (hits, tests)
}
