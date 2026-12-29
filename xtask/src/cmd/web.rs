//! `cargo xtask web`: checks the web UI under `web/`.
//!
//! - Every API path literal is a route of `contracts/client-v2.json`, with
//!   its method where the call names one: `api.get|post|patch|del|upload`,
//!   `request("GET", ..)` and any literal below `/api/v1/`. A call whose
//!   path is no literal fails, since a wrong path is silent until a person
//!   presses that control.
//! - Every `data-action` is a literal id of `contracts/surface.toml`: the
//!   surface check reads literals only, so a computed id would escape it.
//! - No script builds HTML from strings or evaluates text, and no page has
//!   an inline script, an event attribute or an external resource: names
//!   from the host reach the page as text, and the CSP refuses the rest.
//!

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use podstage_proto::contract::Contract;

use super::surface::scan::{Js, js_tokens};

#[cfg(test)]
mod tests;

const CONTRACT: &str = "contracts/client-v2.json";
const SURFACE: &str = "contracts/surface.toml";
const BASE: &str = "/api/v1/";
/// Code that builds HTML from a string or evaluates text.
const FORBIDDEN: &[&str] = &[
    "innerHTML",
    "outerHTML",
    "insertAdjacentHTML",
    "document.write",
    "eval(",
    "newFunction(",
    "dataset.action",
];

/// `cargo xtask web [--root PATH]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let root = match args {
        [] => PathBuf::from("."),
        [a, path] if a == "--root" => PathBuf::from(path),
        _ => return Err("usage: web [--root PATH]".into()),
    };
    let report = check(&root)?;
    for line in &report.failures {
        println!("web: {line}");
    }
    println!(
        "web: {} files, {} API paths, {} failures",
        report.files,
        report.paths,
        report.failures.len()
    );
    if report.failures.is_empty() {
        Ok(())
    } else {
        Err(format!("web/: {} failures", report.failures.len()))
    }
}

/// The gate step.
pub fn run_gate() -> Result<(), String> {
    run(&[])
}

#[derive(Debug, Default)]
pub struct Report {
    pub failures: Vec<String>,
    pub files: usize,
    pub paths: usize,
}

struct Route {
    method: String,
    path: String,
}

pub fn check(root: &Path) -> Result<Report, String> {
    let contract =
        Contract::load(&read(&root.join(CONTRACT))?).map_err(|e| format!("{CONTRACT}: {e}"))?;
    let routes: Vec<Route> = contract
        .routes
        .iter()
        .map(|r| Route {
            method: r.method.as_str().to_owned(),
            path: r.path.clone(),
        })
        .collect();
    let ids = action_ids(&read(&root.join(SURFACE))?)?;

    let mut report = Report::default();
    for path in files(&root.join("web"))? {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string()
            .replace('\\', "/");
        let kind = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        match kind {
            "mjs" | "js" => {
                report.files += 1;
                script(&rel, &read(&path)?, &routes, &ids, &mut report);
            }
            "html" => {
                report.files += 1;
                page(&rel, &read(&path)?, &ids, &mut report);
            }
            "css" => {
                report.files += 1;
                let text = read(&path)?;
                for bad in ["@import", "url(http", "url(//", "url(\"http", "url('http"] {
                    if text.contains(bad) {
                        report
                            .failures
                            .push(format!("{rel}: {bad}: external resource"));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(report)
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// The files under `dir`, sorted. A symlinked folder is not entered.
fn files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let entries = fs::read_dir(&d).map_err(|e| format!("cannot list {}: {e}", d.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("cannot list {}: {e}", d.display()))?;
            let kind = entry
                .file_type()
                .map_err(|e| format!("cannot read {}: {e}", entry.path().display()))?;
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file() {
                out.push(entry.path());
            }
        }
    }
    out.sort();
    Ok(out)
}

fn action_ids(surface: &str) -> Result<BTreeSet<String>, String> {
    let table: toml::Table = surface.parse().map_err(|e| format!("{SURFACE}: {e}"))?;
    Ok(table
        .get("action")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| a.get("id").and_then(toml::Value::as_str))
        .map(str::to_owned)
        .collect())
}

/// The literal or template text of a token.
fn text_of(tok: &Js) -> Option<&str> {
    match tok {
        Js::Lit(s) | Js::Template(s) => Some(s),
        _ => None,
    }
}

/// True when the `Other` chars just before `at` spell `word`.
fn follows(toks: &[Js], at: usize, word: &str) -> bool {
    let n = word.chars().count();
    at >= n
        && toks[at - n..at]
            .iter()
            .zip(word.chars())
            .all(|(t, c)| *t == Js::Other(c))
}

fn script(rel: &str, src: &str, routes: &[Route], ids: &BTreeSet<String>, report: &mut Report) {
    let toks = js_tokens(&src.chars().collect::<Vec<_>>());
    let code: String = toks
        .iter()
        .map(|t| match t {
            Js::Other(c) => *c,
            _ => ' ',
        })
        .collect();
    for bad in FORBIDDEN {
        if code.contains(bad) || toks.iter().any(|t| *t == Js::Lit((*bad).to_owned())) {
            report.failures.push(format!("{rel}: {bad}"));
        }
    }
    if toks.contains(&Js::Regex) {
        report.failures.push(format!(
            "{rel}: a regex literal with a quote or //, which hides the code after it from this check"
        ));
    }
    for (i, tok) in toks.iter().enumerate() {
        if *tok == Js::Lit("data-action".to_owned()) && toks.get(i + 1) == Some(&Js::Sep) {
            match toks.get(i + 2) {
                Some(Js::Lit(id)) if ids.contains(id) => {}
                Some(Js::Lit(id)) => report.failures.push(format!(
                    "{rel}: data-action {id:?} is no action of {SURFACE}"
                )),
                _ => report
                    .failures
                    .push(format!("{rel}: data-action is no literal id")),
            }
        }
    }
    let verbs = [
        ("api.get(", "GET"),
        ("api.post(", "POST"),
        ("api.patch(", "PATCH"),
        ("api.del(", "DELETE"),
        ("api.upload(", "POST"),
    ];
    for (i, tok) in toks.iter().enumerate() {
        for (word, method) in verbs {
            if follows(&toks, i, word) {
                match text_of(tok) {
                    Some(p) => api_path(rel, Some(method), &format!("{BASE}{p}"), routes, report),
                    None => report
                        .failures
                        .push(format!("{rel}: the path of {word}..) is no literal")),
                }
            }
        }
        let Some(text) = text_of(tok) else { continue };
        if follows(&toks, i, "request(")
            && matches!(text, "GET" | "POST" | "PATCH" | "DELETE")
            && let Some(path) = toks.get(i + 2).and_then(text_of)
        {
            api_path(rel, Some(text), &format!("{BASE}{path}"), routes, report);
        } else if text.starts_with(BASE) && text != BASE {
            api_path(rel, None, text, routes, report);
        }
    }
}

fn api_path(rel: &str, method: Option<&str>, path: &str, routes: &[Route], report: &mut Report) {
    report.paths += 1;
    let path = path.split('?').next().unwrap_or(path);
    let known = routes
        .iter()
        .any(|r| method.is_none_or(|m| m == r.method) && matches_route(path, &r.path));
    if !known {
        let method = method.unwrap_or("any method");
        report
            .failures
            .push(format!("{rel}: {method} {path} is no route of {CONTRACT}"));
    }
}

/// A literal path against a route path: `{x}` of the route takes any
/// segment, a computed segment (`{}`) matches only that.
fn matches_route(path: &str, route: &str) -> bool {
    let mut a = path.split('/');
    let mut b = route.split('/');
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) => {
                let param = y.starts_with('{') && y.ends_with('}');
                if !(param && !x.is_empty() || x == y && !x.contains("{}")) {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

fn page(rel: &str, src: &str, ids: &BTreeSet<String>, report: &mut Report) {
    for id in super::surface::scan::html_ids(src) {
        if !ids.contains(&id) {
            report.failures.push(format!(
                "{rel}: data-action {id:?} is no action of {SURFACE}"
            ));
        }
    }
    let lower = src.to_ascii_lowercase();
    for tag in lower.split('<').skip(1) {
        let tag = tag.split('>').next().unwrap_or(tag);
        let name = tag.split_whitespace().next().unwrap_or("");
        let attrs: Vec<&str> = tag.split_whitespace().skip(1).collect();
        if name == "script" && !attrs.iter().any(|a| a.starts_with("src=")) {
            report.failures.push(format!("{rel}: inline script"));
        }
        if attrs.iter().any(|a| a.starts_with("on") && a.contains('=')) {
            report
                .failures
                .push(format!("{rel}: event attribute in <{name}>"));
        }
        let external = |a: &&str| {
            ["src=\"http", "src=\"//", "href=\"http", "href=\"//"]
                .iter()
                .any(|p| a.starts_with(p))
        };
        if name != "a" && attrs.iter().any(external) {
            report
                .failures
                .push(format!("{rel}: external resource in <{name}>"));
        }
    }
}
