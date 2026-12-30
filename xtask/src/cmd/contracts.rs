//! `cargo xtask contracts`: ties the client contract to the service's
//! tests. Rules, one failure line each:
//!
//! - every route of `contracts/client-v2.json` is declared by a
//!   `calls!("<route id>", ...)` in a test below `crates/service/tests/`;
//! - every declared id is a contract route;
//! - `crates/proto/src/api/routes.rs` is the table `cargo xtask routes`
//!   generates from the contract.
//!
//! The declaration is checked at run time: the test fails when it did not
//! send a declared route (`crates/service/tests/common/calls.rs`). The
//! declarations are read from source text, not the build. That every
//! route has a handler is the service router's rule: its table does not
//! build otherwise.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::walk::{self, Skip};
use crate::rustlex::{Token, lex, macro_string_args};

const CONTRACT: &str = "contracts/client-v2.json";
const TESTS: &str = "crates/service/tests";

/// `cargo xtask contracts [--root PATH]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let root = super::root_arg(args)?;
    let contract = fs::read_to_string(root.join(CONTRACT))
        .map_err(|e| format!("cannot read {CONTRACT}: {e}"))?;
    let routes = route_ids(&contract)?;
    let calls = collect(&root.join(TESTS), |tokens| {
        macro_string_args(tokens, "calls")
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    })?;
    let mut failures = check(&routes, &calls);
    if let Err(stale) = super::routes::check(&root) {
        failures.push(stale);
    }
    for f in &failures {
        eprintln!("{f}");
    }
    match failures.len() {
        0 => Ok(()),
        n => Err(format!("contracts: {n} failure(s)")),
    }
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
    for path in walk::files(dir, &["rs"], Skip::NOTHING)? {
        let text = fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        out.extend(read(&lex(&text)));
    }
    Ok(out)
}

fn check(routes: &BTreeSet<String>, calls: &BTreeSet<String>) -> Vec<String> {
    let missing = |from: &BTreeSet<String>, within: &BTreeSet<String>, what: &str| {
        from.difference(within)
            .map(|id| format!("{id}: {what}"))
            .collect::<Vec<_>>()
    };
    let mut out = missing(
        routes,
        calls,
        "no test in crates/service/tests declares it with calls!(..)",
    );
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
        assert!(check(&routes, &routes).is_empty());
        let got = check(&routes, &ids(&["a.two", "a.four"]));
        assert_eq!(
            got,
            [
                "a.one: no test in crates/service/tests declares it with calls!(..)",
                "a.four: calls!(..) names no contract route",
            ]
        );
    }
}
