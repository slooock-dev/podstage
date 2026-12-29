//! `cargo xtask layers`: checks the module layers of `podstage-core`.
//!
//! `crates/core/LAYERS.toml` lists the layers, lowest first. Each `.rs`
//! file under `crates/core/src` except `lib.rs` is a module:
//! `steam/vdf.rs` is `steam::vdf`, `config/mod.rs` and `config/schema.rs`
//! lie in `config`. A module belongs to the longest listed entry it equals
//! or lies in; a folder module whose children are listed (`steam`) counts
//! as its highest child. Rules: every module is in a layer; every
//! `crate::`, `super::` and `self::` path (in a `use`, a use group or
//! code) names a module of the table, or a macro a module defines, and its
//! layer is not above the importer's. `super` and `self` resolve against
//! the file's module and the inline `mod name { .. }` blocks around them.
//! Comments, string literals and `$crate` are skipped. A path that starts
//! from a name brought in by `use` (`use crate::session; session::x()`)
//! is checked at its `use` only.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::rustlex::{Tok, Token, lex};

const TABLE: &str = "crates/core/LAYERS.toml";
const SRC: &str = "crates/core/src";

/// `cargo xtask layers [--root PATH]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let mut root = PathBuf::from(".");
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--root" => root = PathBuf::from(it.next().ok_or("--root needs a path")?),
            other => return Err(format!("unknown option {other}")),
        }
    }
    check(&root)
}

/// The gate step.
pub fn run_gate() -> Result<(), String> {
    run(&[])
}

pub fn check(root: &Path) -> Result<(), String> {
    let table = Table::load(root)?;
    let src = root.join(SRC);
    let mut files = Vec::new();
    for path in rs_files(&src) {
        let text = fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        let Some(module) = module_of(&path, &src) else {
            continue; // lib.rs, the crate root
        };
        files.push((rel, module, lex(&text)));
    }
    // Macros resolve to the module that defines them (`crate::name!`).
    let mut macros = BTreeMap::new();
    for (_, module, toks) in &files {
        for w in toks.windows(3) {
            if let [Tok::Ident(m), Tok::Punct('!'), Tok::Ident(name)] =
                [&w[0].tok, &w[1].tok, &w[2].tok]
                && m == "macro_rules"
            {
                macros.insert(name.clone(), module.clone());
            }
        }
    }

    let mut errors = BTreeSet::new();
    for (rel, module, toks) in &files {
        let file = rel.display();
        let Some((own, own_layer)) = table.layer_of(module) else {
            errors.insert(format!(
                "{file}: module {} is in no layer of {TABLE}",
                module.join("::")
            ));
            continue;
        };
        for leaf in paths(toks, module) {
            let shown = &leaf.written;
            let target = match (&leaf.segments[..], leaf.is_macro) {
                ([name], true) => macros.get(name).and_then(|m| table.layer_of(m)),
                (segments, _) => table.layer_of(segments),
            };
            match target {
                None => {
                    errors.insert(format!(
                        "{file}:{}: {shown} names no module of {TABLE}",
                        leaf.line
                    ));
                }
                Some((name, layer)) if layer > own_layer => {
                    errors.insert(format!(
                        "{file}:{}: {own} (layer {own_layer}) imports {name} (layer {layer}) through {shown}",
                        leaf.line
                    ));
                }
                Some(_) => {}
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        let list: Vec<String> = errors.into_iter().collect();
        Err(format!("layer rule broken:\n  {}", list.join("\n  ")))
    }
}

/// The layer table: entry name to layer, 1 the lowest.
struct Table(BTreeMap<String, usize>);

impl Table {
    fn load(root: &Path) -> Result<Table, String> {
        let text = fs::read_to_string(root.join(TABLE))
            .map_err(|e| format!("cannot read {TABLE}: {e}"))?;
        let doc: toml::Table = text
            .parse()
            .map_err(|e| format!("{TABLE} does not parse: {e}"))?;
        let layers = doc
            .get("layer")
            .and_then(|l| l.as_array())
            .ok_or_else(|| format!("{TABLE}: no [[layer]] tables"))?;
        let mut entries = BTreeMap::new();
        for (i, layer) in layers.iter().enumerate() {
            let modules = layer
                .get("modules")
                .and_then(|m| m.as_array())
                .ok_or_else(|| format!("{TABLE}: layer {} has no modules list", i + 1))?;
            for m in modules {
                let m = m
                    .as_str()
                    .ok_or_else(|| format!("{TABLE}: layer {}: {m} is no string", i + 1))?;
                if entries.insert(m.to_owned(), i + 1).is_some() {
                    return Err(format!("{TABLE}: {m} is listed twice"));
                }
            }
        }
        Ok(Table(entries))
    }

    /// The layer of a module path or an import path: the longest listed
    /// entry it equals or lies in, else the highest layer among the
    /// children of the longest folder module it names.
    fn layer_of(&self, segments: &[String]) -> Option<(String, usize)> {
        for k in (1..=segments.len()).rev() {
            let name = segments[..k].join("::");
            if let Some(layer) = self.0.get(&name) {
                return Some((name, *layer));
            }
        }
        for k in (1..=segments.len()).rev() {
            let prefix = format!("{}::", segments[..k].join("::"));
            let highest = self
                .0
                .iter()
                .filter(|(entry, _)| entry.starts_with(&prefix))
                .map(|(_, layer)| *layer)
                .max();
            if let Some(layer) = highest {
                return Some((segments[..k].join("::"), layer));
            }
        }
        None
    }
}

/// `.rs` files under `dir`, sorted; `bin/` is skipped (separate crates).
fn rs_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if !(d == dir && entry.file_name() == "bin") {
                    stack.push(path);
                }
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// The module path of a file under `src`; None for `lib.rs`.
fn module_of(path: &Path, src: &Path) -> Option<Vec<String>> {
    let rel = path.strip_prefix(src).ok()?.with_extension("");
    let mut segments: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if segments.last().is_some_and(|s| s == "mod") {
        segments.pop();
    }
    (segments != ["lib"] && !segments.is_empty()).then_some(segments)
}

// ---- path resolution -------------------------------------------------------

/// One path of a file: its segments below the crate root, the path as
/// written, the line of its last segment, and whether it names a macro.
struct Leaf {
    segments: Vec<String>,
    written: String,
    line: usize,
    is_macro: bool,
}

/// A path below its start (`crate::`, `self::`, `super::`), as written.
struct Rel {
    segments: Vec<String>,
    line: usize,
    is_macro: bool,
}

/// Every `crate::`, `self::` and `super::` path of the file of `module`,
/// use groups expanded. `self` and `super` resolve against the module a
/// token lies in: the file's, plus the inline `mod name { .. }` blocks
/// around it. A `super` chain that reaches the root reads as `crate::`.
fn paths(toks: &[Token], module: &[String]) -> Vec<Leaf> {
    let mut out = Vec::new();
    let mut scope = module.to_vec();
    // Brace depth, and the depth whose `}` ends each open inline module.
    let mut depth = 0usize;
    let mut inline = Vec::new();
    for i in 0..toks.len() {
        match &toks[i].tok {
            Tok::Punct('{') => depth += 1,
            Tok::Punct('}') => {
                if inline.last() == Some(&depth) {
                    inline.pop();
                    scope.pop();
                }
                depth = depth.saturating_sub(1);
            }
            Tok::Ident(w) if w == "mod" => {
                if let (Some(Tok::Ident(name)), Some(Tok::Punct('{'))) = (
                    toks.get(i + 1).map(|t| &t.tok),
                    toks.get(i + 2).map(|t| &t.tok),
                ) {
                    scope.push(name.clone());
                    inline.push(depth + 1);
                }
            }
            _ => {}
        }
        let Some((base, start, next)) = path_start(toks, i, &scope) else {
            continue;
        };
        let mut rels = Vec::new();
        tree(toks, next, &[], toks[i].line, &mut rels);
        out.extend(rels.into_iter().map(|rel| {
            let mut segments = base.clone();
            segments.extend(rel.segments.iter().cloned());
            let written = if rel.segments.is_empty() {
                start.trim_end_matches("::").to_owned()
            } else {
                format!("{start}{}", rel.segments.join("::"))
            };
            Leaf {
                segments,
                written,
                line: rel.line,
                is_macro: rel.is_macro,
            }
        }));
    }
    out
}

/// A path that starts at token `i`: the module it starts from (below the
/// root), its start as written, and the token after the start. Only a
/// path's first segment starts one: `$crate` and a segment after `::` do
/// not.
fn path_start(toks: &[Token], i: usize, scope: &[String]) -> Option<(Vec<String>, String, usize)> {
    let tok = |k: usize| toks.get(k).map(|t| &t.tok);
    let Some(Tok::Ident(first)) = tok(i) else {
        return None;
    };
    let after = i.checked_sub(1).and_then(tok);
    if tok(i + 1) != Some(&Tok::PathSep) || matches!(after, Some(Tok::Punct('$') | Tok::PathSep)) {
        return None;
    }
    match first.as_str() {
        "crate" => Some((Vec::new(), "crate::".into(), i + 2)),
        "self" => Some((scope.to_vec(), "self::".into(), i + 2)),
        "super" => {
            let (mut base, mut start, mut k) = (scope.to_vec(), String::new(), i);
            while matches!(tok(k), Some(Tok::Ident(w)) if w == "super")
                && tok(k + 1) == Some(&Tok::PathSep)
            {
                base.pop();
                start.push_str("super::");
                k += 2;
            }
            Some((base, start, k))
        }
        _ => None,
    }
}

/// Parses a path tree at `pos` below `prefix`; returns the position after it.
fn tree(toks: &[Token], pos: usize, prefix: &[String], line: usize, out: &mut Vec<Rel>) -> usize {
    let rel = |segments: Vec<String>, line, is_macro| Rel {
        segments,
        line,
        is_macro,
    };
    let at = |k: usize| toks.get(k).map(|t| (&t.tok, t.line));
    match at(pos) {
        Some((Tok::Ident(name), l)) if name == "self" => {
            out.push(rel(prefix.to_vec(), l, false));
            pos + 1
        }
        Some((Tok::Ident(name), l)) => {
            let mut path = prefix.to_vec();
            path.push(name.clone());
            match at(pos + 1).map(|(t, _)| t) {
                Some(Tok::PathSep) => tree(toks, pos + 2, &path, l, out),
                next => {
                    out.push(rel(path, l, next == Some(&Tok::Punct('!'))));
                    pos + 1
                }
            }
        }
        Some((Tok::Punct('{'), _)) => {
            let mut p = pos + 1;
            loop {
                match at(p).map(|(t, _)| t) {
                    None => return p,
                    Some(Tok::Punct('}')) => return p + 1,
                    Some(Tok::Punct(',')) => p += 1,
                    Some(Tok::Ident(w)) if w == "as" => p += 2,
                    Some(_) => {
                        let next = tree(toks, p, prefix, line, out);
                        p = if next == p { p + 1 } else { next };
                    }
                }
            }
        }
        Some((Tok::Punct('*'), l)) => {
            out.push(rel(prefix.to_vec(), l, false));
            pos + 1
        }
        _ => {
            out.push(rel(prefix.to_vec(), line, false));
            pos
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    /// The files of a passing tree, each after a `=== <path>` line.
    const BASE: &str = "\
=== crates/core/LAYERS.toml
[[layer]]
modules = [\"error\", \"paths\"]
[[layer]]
modules = [\"steam::vdf\", \"config\"]
[[layer]]
modules = [\"steam::libraries\", \"session\"]
=== crates/core/src/lib.rs
pub mod config;
pub mod error;
pub mod paths;
pub mod session;
pub mod steam;
=== crates/core/src/error.rs
pub struct Error;
=== crates/core/src/paths.rs
use crate::error::Error;
#[macro_export]
macro_rules! low { () => {} }
=== crates/core/src/config/mod.rs
pub mod schema;
use crate::{error::Error, paths::Paths};
=== crates/core/src/config/schema.rs
use crate::steam::vdf::parse;
=== crates/core/src/steam/mod.rs
pub mod libraries;
pub mod vdf;
=== crates/core/src/steam/vdf.rs
pub fn parse() { crate::low!(); }
=== crates/core/src/steam/libraries.rs
use crate::steam::vdf;
use crate::config::schema::Key;
=== crates/core/src/session.rs
use crate::steam::{self, libraries::list};
fn f() { crate::paths::x(); }
";

    /// A repository root in a temp dir, removed on drop.
    struct Tree(PathBuf);

    impl Tree {
        fn new(name: &str) -> Tree {
            let dir =
                std::env::temp_dir().join(format!("podstage-layers-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let t = Tree(dir);
            for file in BASE.split("=== ").skip(1) {
                let (rel, text) = file.split_once('\n').unwrap();
                t.put(rel, text);
            }
            t
        }

        fn put(&self, rel: &str, text: &str) -> &Tree {
            let path = self.0.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
            self
        }

        fn check(&self) -> Result<(), String> {
            check(&self.0)
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn test_layers_check_rejects_an_upward_import() {
        // Imports within a layer and downward pass; so do comments, strings,
        // `$crate`, `pub(crate)` and the namespace parent `steam`.
        let t = Tree::new("ok");
        t.put(
            "crates/core/src/error.rs",
            "//! See crate::session::start.\n\
             pub(crate) struct Error;\n\
             const S: &str = \"crate::session\";\n\
             const R: &str = r#\"crate::session\"#;\n\
             /* crate::session /* nested */ crate::session */\n\
             macro_rules! m { () => { $crate::paths::x() } }\n\
             fn f<'a>(c: char) -> bool { c == '\"' }\n\
             use crate::paths::Paths;\n",
        );
        t.check().unwrap();

        // An upward `use`: named with file, line and both modules.
        t.put(
            "crates/core/src/paths.rs",
            "use crate::error::Error;\n\nuse crate::config::Config;\n",
        );
        let err = t.check().unwrap_err();
        assert!(err.contains("crates/core/src/paths.rs:3"), "{err}");
        assert!(err.contains("paths (layer 1)"), "{err}");
        assert!(err.contains("config (layer 2)"), "{err}");

        // An upward path in code, and one inside a use group.
        let t = Tree::new("inline");
        t.put(
            "crates/core/src/steam/vdf.rs",
            "fn f() {\n    let _ = crate::session::start();\n}\n",
        );
        let err = t.check().unwrap_err();
        assert!(err.contains("crates/core/src/steam/vdf.rs:2"), "{err}");
        assert!(err.contains("steam::vdf (layer 2)"), "{err}");
        assert!(err.contains("session (layer 3)"), "{err}");
        let t = Tree::new("group");
        t.put(
            "crates/core/src/config/schema.rs",
            "use crate::{\n    error::Error,\n    steam::libraries::list,\n};\n",
        );
        let err = t.check().unwrap_err();
        assert!(err.contains("crates/core/src/config/schema.rs:3"), "{err}");
        assert!(err.contains("config (layer 2)"), "{err}");
        assert!(err.contains("steam::libraries (layer 3)"), "{err}");

        // The namespace parent counts as its highest child.
        let t = Tree::new("namespace");
        t.put("crates/core/src/paths.rs", "use crate::steam::Thing;\n");
        let err = t.check().unwrap_err();
        assert!(err.contains("steam (layer 3)"), "{err}");

        // A module in no layer, and a path to a name that is no module.
        let t = Tree::new("unlisted");
        t.put("crates/core/src/extra.rs", "pub fn f() {}\n");
        let err = t.check().unwrap_err();
        assert!(err.contains("extra") && err.contains("no layer"), "{err}");
        let t = Tree::new("unknown");
        t.put("crates/core/src/session.rs", "use crate::Thing;\n");
        let err = t.check().unwrap_err();
        assert!(err.contains("crates/core/src/session.rs:1"), "{err}");
        assert!(err.contains("crate::Thing"), "{err}");

        // A macro resolves to the module that defines it.
        let t = Tree::new("macro");
        t.put(
            "crates/core/src/session.rs",
            "#[macro_export]\nmacro_rules! high { () => {} }\n",
        );
        t.put("crates/core/src/error.rs", "fn f() { crate::high!(); }\n");
        let err = t.check().unwrap_err();
        assert!(err.contains("error (layer 1)"), "{err}");
        assert!(err.contains("session (layer 3)"), "{err}");
    }

    #[test]
    fn test_layers_check_resolves_super_and_self() {
        // `super` in a top-level file is the crate root.
        let t = Tree::new("super-top");
        t.put("crates/core/src/paths.rs", "use super::session::start;\n");
        let err = t.check().unwrap_err();
        assert!(err.contains("crates/core/src/paths.rs:1"), "{err}");
        assert!(err.contains("paths (layer 1)"), "{err}");
        assert!(err.contains("session (layer 3)"), "{err}");
        assert!(err.contains("super::session::start"), "{err}");

        // A sibling in a higher layer of the same folder, and a chain that
        // reaches the root (or would pass it).
        for (name, path) in [
            ("sibling", "super::libraries::list"),
            ("chain", "super::super::session::x"),
            ("past-root", "super::super::super::session::x"),
        ] {
            let t = Tree::new(name);
            t.put(
                "crates/core/src/steam/vdf.rs",
                &format!("fn f() {{}}\nuse {path};\n"),
            );
            let err = t.check().unwrap_err();
            assert!(err.contains("crates/core/src/steam/vdf.rs:2"), "{err}");
            assert!(err.contains("steam::vdf (layer 2)"), "{err}");
            assert!(err.contains(path), "{err}");
        }

        // Inline modules: `super` inside one is the file's module, `self`
        // the inline module; after its `}` the file's scope is back.
        let t = Tree::new("inline-mod");
        t.put(
            "crates/core/src/steam/vdf.rs",
            "pub fn parse() {}\n\
             mod deep { pub fn f() { if true {} } }\n\
             fn g() { self::deep::f(); }\n\
             #[cfg(test)]\n\
             mod tests {\n\
                 use super::*;\n\
                 use self::helper::h;\n\
                 mod helper { pub fn h() { super::super::parse(); } }\n\
                 fn t() { super::parse(); h(); }\n\
             }\n",
        );
        t.put(
            "crates/core/src/error.rs",
            "pub struct Error;\nmod tests { use super::*; use super::super::paths::Paths; }\n",
        );
        t.check().unwrap();
        t.put(
            "crates/core/src/steam/vdf.rs",
            "mod tests { use super::*; }\nuse super::libraries::list;\n",
        );
        let err = t.check().unwrap_err();
        assert!(err.contains("crates/core/src/steam/vdf.rs:2"), "{err}");
        assert!(err.contains("steam::libraries (layer 3)"), "{err}");
    }

    #[test]
    fn test_the_core_crate_keeps_its_layers() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        check(&root).unwrap();
    }
}
