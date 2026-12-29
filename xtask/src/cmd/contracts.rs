//! `cargo xtask contracts`: ties the client contract to the service and
//! its tests. Rules, one failure line each:
//!
//! - every route of `contracts/client-v2.json` has a handler in a
//!   `HANDLERS` table below `crates/service/src/routes/`;
//! - every handler id is a contract route;
//! - every contract route is declared by a `calls!("<route id>", ...)` in a
//!   test below `crates/service/tests/`;
//! - every declared id is a contract route.
//!
//! The declaration is checked at run time: the test fails when it did not
//! send a declared route (`crates/service/tests/common/calls.rs`). Both
//! sides are read from source text, not the build.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::rustlex::{Tok, Token, lex, macro_string_args};

const CONTRACT: &str = "contracts/client-v2.json";
const ROUTES: &str = "crates/service/src/routes";
const TESTS: &str = "crates/service/tests";

/// `cargo xtask contracts [--root PATH]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let root = match args {
        [] => PathBuf::from("."),
        [flag, path] if flag == "--root" => PathBuf::from(path),
        _ => return Err("usage: contracts [--root PATH]".to_owned()),
    };
    let contract = fs::read_to_string(root.join(CONTRACT))
        .map_err(|e| format!("cannot read {CONTRACT}: {e}"))?;
    let routes = route_ids(&contract)?;
    let handlers = collect(&root.join(ROUTES), handler_ids)?;
    let calls = collect(&root.join(TESTS), |tokens| {
        macro_string_args(tokens, "calls")
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    })?;
    let failures = check(&routes, &handlers, &calls);
    for f in &failures {
        eprintln!("{f}");
    }
    match failures.len() {
        0 => Ok(()),
        n => Err(format!("contracts: {n} failure(s)")),
    }
}

/// The gate step.
pub fn run_gate() -> Result<(), String> {
    run(&[])
}

fn route_ids(contract: &str) -> Result<BTreeSet<String>, String> {
    let value: serde_json::Value =
        serde_json::from_str(contract).map_err(|e| format!("cannot parse {CONTRACT}: {e}"))?;
    let routes = value["routes"]
        .as_array()
        .ok_or_else(|| format!("{CONTRACT} has no routes"))?;
    routes
        .iter()
        .map(|r| {
            r["id"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("a route of {CONTRACT} has no id"))
        })
        .collect()
}

/// The ids `read` finds in the `.rs` files below `dir`.
fn collect(dir: &Path, read: impl Fn(&[Token]) -> Vec<String>) -> Result<BTreeSet<String>, String> {
    let mut out = BTreeSet::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let entries =
            fs::read_dir(&dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        for entry in entries {
            let path = entry
                .map_err(|e| format!("cannot read {}: {e}", dir.display()))?
                .path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = fs::read_to_string(&path)
                    .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
                out.extend(read(&lex(&text)));
            }
        }
    }
    Ok(out)
}

/// The first string of each `(..)` entry of a `HANDLERS: .. = &[..]` table.
fn handler_ids(tokens: &[Token]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let defined = matches!(&tokens[i].tok, Tok::Ident(n) if n == "HANDLERS")
            && matches!(tokens.get(i + 1).map(|t| &t.tok), Some(Tok::Punct(':')));
        i += 1;
        if !defined {
            continue;
        }
        while i < tokens.len() && !matches!(tokens[i].tok, Tok::Punct('=')) {
            i += 1;
        }
        let mut depth = 0usize;
        while i < tokens.len() {
            match &tokens[i].tok {
                Tok::Punct('(' | '[') => depth += 1,
                Tok::Punct(')' | ']') => depth = depth.saturating_sub(1),
                Tok::Punct(';') if depth == 0 => break,
                // Depth 2 is inside an entry of the table's brackets.
                Tok::Str(v) if depth == 2 && matches!(tokens[i - 1].tok, Tok::Punct('(')) => {
                    out.push(v.clone());
                }
                _ => {}
            }
            i += 1;
        }
    }
    out
}

fn check(
    routes: &BTreeSet<String>,
    handlers: &BTreeSet<String>,
    calls: &BTreeSet<String>,
) -> Vec<String> {
    let missing = |from: &BTreeSet<String>, within: &BTreeSet<String>, what: &str| {
        from.difference(within)
            .map(|id| format!("{id}: {what}"))
            .collect::<Vec<_>>()
    };
    let mut out = missing(routes, handlers, "a contract route without a handler");
    out.extend(missing(
        handlers,
        routes,
        "a handler without a contract route",
    ));
    out.extend(missing(
        routes,
        calls,
        "no test in crates/service/tests declares it with calls!(..)",
    ));
    out.extend(missing(calls, routes, "calls!(..) names no contract route"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn test_contracts_check_names_each_gap() {
        let routes = ids(&["a.one", "a.two"]);
        assert!(check(&routes, &routes, &routes).is_empty());
        let got = check(
            &routes,
            &ids(&["a.one", "a.three"]),
            &ids(&["a.two", "a.four"]),
        );
        assert_eq!(
            got,
            [
                "a.two: a contract route without a handler",
                "a.three: a handler without a contract route",
                "a.one: no test in crates/service/tests declares it with calls!(..)",
                "a.four: calls!(..) names no contract route",
            ]
        );
    }

    #[test]
    fn test_handler_tables_are_read_from_source() {
        let source = r#"
            /// "not.one"
            pub static HANDLERS: &[(&str, Handler)] = &[
                ("a.one", one),
                ("a.two", two as _),
            ];
            static OTHER: &[&str] = &["x.y"];
            fn f() { areas(a::HANDLERS)("b.c") }
        "#;
        assert_eq!(handler_ids(&lex(source)), ["a.one", "a.two"]);
    }
}
