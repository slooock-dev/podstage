//! `cargo xtask surface`: checks `contracts/surface.toml`, the pages,
//! actions and fields every front end of podstage offers, against the
//! client contract and against the surfaces in the tree.
//!
//! Rules, one failure line each, led by the page, action or field id:
//! - the file parses and knows every key; ids are unique, lowercase and
//!   dotted, led by their page; a page title is a key of `i18n/de.toml`;
//! - an action's `route` is a route id of `contracts/client-v2.json`
//!   (loaded through `podstage_proto::contract`), or empty with `no_route`
//!   saying why no route is behind it;
//! - `surfaces` names `web`, `cli`, `tray`; `cli` holds the command path
//!   (or paths) exactly when `cli` is named;
//! - `local = true` marks an action shown only in a local session. Its
//!   route, if it has one, refuses a device caller: the route's caller is
//!   `local` or `socket`, or its request object, or an object below it,
//!   lists a `local_only` field (a device sending it is refused). A route
//!   whose caller is `local` or `socket` is named only by an action with
//!   `local = true`; a route a device may call never is;
//! - every surface that exists offers each action naming it (how each
//!   surface is read, and the marker path that turns it on: `scan.rs`),
//!   unless the action lists the surface in `pending`. A pending surface
//!   that offers the action fails, so the list shrinks with each task and
//!   a gap is never silent: it is named in the file and counted here;
//! - the reverse: every id a surface offers is an action that names the
//!   surface, every cli command path is named by an action (groups and
//!   hidden helpers aside), so a control added to a surface and not to the
//!   file fails;
//! - a field's `source` is `<route>` (the whole answer) or `<route>:<path>`
//!   naming a field of the route's answer object (a job route's result):
//!   names joined by `.`, `[]` after an array, `{}` after a map.
//!
//! Not checked: a `[[field]]` against the web (only against the contract),
//! `local = true` against the page's `ctx.local`, and whether an id offered
//! by a `data-action` literal is reachable.
//!
//! The gate runs the check as is: a surface whose marker is missing is
//! skipped with one notice line, and each surface's `pending` entries are
//! one notice with their count. `--final` turns both into failures, one
//! line per pending entry and per skipped surface.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use podstage_proto::contract::{Contract, RouteSpec};
use serde::Deserialize;

use scan::{Found, Offered, Surface};

pub(crate) mod scan;
#[cfg(test)]
mod tests;

const FILE: &str = "contracts/surface.toml";
const CONTRACT: &str = "contracts/client-v2.json";
const CATALOG: &str = "i18n/de.toml";

/// The CLI's command paths, one per entry (`session start`).
pub type CliCommands<'a> = &'a dyn Fn(&Path) -> Result<Vec<String>, String>;

/// The gate's form, or the final one that fails on every gap left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Gate,
    Final,
}

/// What one run found.
#[derive(Debug, Default)]
pub struct Report {
    pub notices: Vec<String>,
    pub failures: Vec<String>,
    pub pages: usize,
    pub actions: usize,
    pub fields: usize,
}

/// `cargo xtask surface [--final] [--root PATH]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let mut root = PathBuf::from(".");
    let mut form = Form::Gate;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--root" => root = PathBuf::from(it.next().ok_or("--root needs a path")?),
            "--final" => form = Form::Final,
            other => return Err(format!("unknown option {other}")),
        }
    }
    let r = check(&root, &scan::cli_commands, form)?;
    for line in r.notices.iter().chain(&r.failures) {
        println!("surface: {line}");
    }
    println!(
        "surface: {} pages, {} actions, {} fields, {} failures",
        r.pages,
        r.actions,
        r.fields,
        r.failures.len()
    );
    if r.failures.is_empty() {
        Ok(())
    } else {
        Err(format!("{FILE}: {} failures", r.failures.len()))
    }
}

/// The gate step, without `--final`.
pub fn run_gate() -> Result<(), String> {
    run(&[])
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SurfaceFile {
    #[serde(default)]
    page: Vec<Page>,
    #[serde(default)]
    action: Vec<Action>,
    #[serde(default)]
    field: Vec<Field>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    id: String,
    title: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    id: String,
    page: String,
    route: String,
    surfaces: Vec<String>,
    cli: Option<Commands>,
    #[serde(default)]
    local: bool,
    no_route: Option<String>,
    #[serde(default)]
    pending: Vec<String>,
}

/// One command path or several (`web enable` and `web disable`).
#[derive(Deserialize)]
#[serde(untagged)]
enum Commands {
    One(String),
    Many(Vec<String>),
}

impl Commands {
    fn paths(&self) -> Vec<&str> {
        match self {
            Commands::One(p) => vec![p.as_str()],
            Commands::Many(list) => list.iter().map(String::as_str).collect(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Field {
    id: String,
    page: String,
    source: String,
}

/// Checks the file of the tree at `root`. `cli` lists the CLI's command
/// paths; it runs only once the CLI's marker exists. An unreadable file,
/// contract or catalog is an error, not a report.
pub fn check(root: &Path, cli: CliCommands, form: Form) -> Result<Report, String> {
    let text = read(root, FILE)?;
    let file: SurfaceFile = toml::from_str(&text).map_err(|e| format!("{FILE}: {e}"))?;
    let contract =
        Contract::load(&read(root, CONTRACT)?).map_err(|e| format!("{CONTRACT}: {e}"))?;
    let catalog: toml::Table = read(root, CATALOG)?
        .parse()
        .map_err(|e| format!("{CATALOG}: {e}"))?;
    let routes: BTreeMap<&str, &RouteSpec> =
        contract.routes.iter().map(|r| (r.id.as_str(), r)).collect();

    let mut r = Report {
        pages: file.page.len(),
        actions: file.action.len(),
        fields: file.field.len(),
        ..Report::default()
    };
    let mut pages = BTreeSet::new();
    for p in &file.page {
        if !is_id(&p.id, 1) || p.id.contains('.') {
            r.failures
                .push(format!("{}: page id is not one lowercase word", p.id));
        } else if !pages.insert(p.id.as_str()) {
            r.failures.push(format!("{}: page listed twice", p.id));
        } else if !catalog.contains_key(&p.title) {
            r.failures.push(format!(
                "{}: title {:?} is not a key of {CATALOG}",
                p.id, p.title
            ));
        }
    }

    let offered: Vec<(Surface, Offered)> = Surface::ALL
        .into_iter()
        .map(|s| (s, scan::offered(root, s, cli)))
        .collect();
    for (s, o) in &offered {
        let name = s.name();
        match o {
            Offered::Skipped(marker) if form == Form::Final => r.failures.push(format!(
                "{name}: skipped, {} does not exist (--final)",
                scan::waits_for(*s, marker)
            )),
            Offered::Skipped(marker) => r.notices.push(format!(
                "{name} skipped until {} exists",
                scan::waits_for(*s, marker)
            )),
            Offered::Unreadable(why) => r.failures.push(format!("{name}: {why}")),
            Offered::Found(found) => {
                for why in &found.unreadable {
                    r.failures.push(format!("{name}: {why}"));
                }
            }
        }
    }

    let mut seen = BTreeSet::new();
    let mut pending: BTreeMap<&str, usize> = BTreeMap::new();
    for a in &file.action {
        if !seen.insert(a.id.as_str()) {
            r.failures.push(format!("{}: listed twice", a.id));
            continue;
        }
        for p in &a.pending {
            if form == Form::Final {
                r.failures
                    .push(format!("{}: pending for {p} (--final)", a.id));
            }
            *pending.entry(p.as_str()).or_default() += 1;
        }
        for why in check_action(a, &pages, &routes, &contract, &offered) {
            r.failures.push(format!("{}: {why}", a.id));
        }
    }
    if form == Form::Gate {
        for (s, n) in pending {
            let noun = if n == 1 { "action" } else { "actions" };
            r.notices
                .push(format!("{s} pending for {n} {noun} (pending in {FILE})"));
        }
    }
    r.failures.extend(unlisted(&file.action, &offered));

    for f in &file.field {
        let why = if !seen.insert(f.id.as_str()) {
            Err("listed twice".to_owned())
        } else {
            placed(&f.id, &f.page, &pages).and_then(|()| source(&contract, &routes, &f.source))
        };
        if let Err(why) = why {
            r.failures.push(format!("{}: {why}", f.id));
        }
    }
    Ok(r)
}

fn read(root: &Path, rel: &str) -> Result<String, String> {
    fs::read_to_string(root.join(rel)).map_err(|e| format!("cannot read {rel}: {e}"))
}

/// Lowercase words of `[a-z][a-z0-9_]*` joined by dots, at least `words`.
fn is_id(id: &str, words: usize) -> bool {
    let parts: Vec<&str> = id.split('.').collect();
    parts.len() >= words
        && parts.iter().all(|w| {
            w.starts_with(|c: char| c.is_ascii_lowercase())
                && w.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
}

/// An id of two or more words led by a page the file lists.
fn placed(id: &str, page: &str, pages: &BTreeSet<&str>) -> Result<(), String> {
    if !is_id(id, 2) {
        return Err("id is not lowercase words joined by dots".to_owned());
    }
    if !pages.contains(page) {
        return Err(format!("page {page} is not listed"));
    }
    if id.split('.').next() != Some(page) {
        return Err(format!("id is not led by its page {page}"));
    }
    Ok(())
}

/// The failures of `a`: the first rule of its shape it breaks, else one
/// per key a surface lacks.
fn check_action(
    a: &Action,
    pages: &BTreeSet<&str>,
    routes: &BTreeMap<&str, &RouteSpec>,
    contract: &Contract,
    offered: &[(Surface, Offered)],
) -> Vec<String> {
    match shape(a, pages, routes, contract) {
        Ok(surfaces) => presence(a, &surfaces, offered),
        Err(why) => vec![why],
    }
}

/// The surfaces of `a` once its keys and route hold.
fn shape(
    a: &Action,
    pages: &BTreeSet<&str>,
    routes: &BTreeMap<&str, &RouteSpec>,
    contract: &Contract,
) -> Result<BTreeSet<Surface>, String> {
    placed(&a.id, &a.page, pages)?;
    let mut surfaces = BTreeSet::new();
    for name in &a.surfaces {
        let s = Surface::parse(name).ok_or_else(|| format!("unknown surface {name}"))?;
        if !surfaces.insert(s) {
            return Err(format!("surface {name} listed twice"));
        }
    }
    if surfaces.is_empty() {
        return Err("surfaces is empty".to_owned());
    }
    let listed = |p: &String| Surface::parse(p).is_some_and(|s| surfaces.contains(&s));
    if let Some(p) = a.pending.iter().find(|p| !listed(p)) {
        return Err(format!(
            "pending names {p}, which is not among its surfaces"
        ));
    }
    let commands = a.cli.as_ref().map(Commands::paths).unwrap_or_default();
    if surfaces.contains(&Surface::Cli) == commands.is_empty() {
        return Err("cli holds the command path exactly when cli is a surface".to_owned());
    }

    if a.route.is_empty() {
        if a.no_route.as_deref().is_none_or(str::is_empty) {
            return Err("an empty route needs no_route = \"<why no route>\"".to_owned());
        }
        return Ok(surfaces);
    }
    if a.no_route.is_some() {
        return Err("no_route is only for an action without a route".to_owned());
    }
    let route = routes
        .get(a.route.as_str())
        .ok_or_else(|| format!("route {} is not in {CONTRACT}", a.route))?;
    match (a.local, refuses_devices(route, contract)) {
        (true, false) => Err(format!(
            "local = true, but route {} takes any caller: a device may call it",
            a.route
        )),
        (false, true) if local_caller(route) => Err(format!(
            "route {} takes a local caller only: the action needs local = true",
            a.route
        )),
        _ => Ok(surfaces),
    }
}

/// The route's caller is `local` or `socket`: a device never reaches it.
fn local_caller(route: &RouteSpec) -> bool {
    matches!(route.caller.as_str(), "local" | "socket")
}

/// Whether `route` refuses a device caller, for all of its fields
/// ([`local_caller`]) or for some: its request object, or an object
/// below it, lists `local_only` fields. Read from those fields only, never
/// from a note: a note is prose and says nothing a check may rely on.
fn refuses_devices(route: &RouteSpec, contract: &Contract) -> bool {
    local_caller(route)
        || route
            .request
            .as_deref()
            .is_some_and(|r| lists_local_only(contract, r, &mut BTreeSet::new()))
}

/// `name` or an object one of its fields holds lists a `local_only` field.
fn lists_local_only<'a>(
    contract: &'a Contract,
    name: &'a str,
    seen: &mut BTreeSet<&'a str>,
) -> bool {
    let Some(object) = contract.objects.get(name) else {
        return false;
    };
    if !seen.insert(name) {
        return false;
    }
    !object.local_only.is_empty()
        || object.fields.values().any(|ty| {
            let inner = ty
                .strip_prefix("array<")
                .or_else(|| ty.strip_prefix("map<"))
                .and_then(|t| t.strip_suffix('>'))
                .unwrap_or(ty);
            lists_local_only(contract, inner, seen)
        })
}

/// One failure per key a surface that exists lacks, and per pending
/// surface that offers every key already.
fn presence(
    a: &Action,
    surfaces: &BTreeSet<Surface>,
    offered: &[(Surface, Offered)],
) -> Vec<String> {
    let mut out = Vec::new();
    for (s, o) in offered {
        let Offered::Found(Found { keys, .. }) = o else {
            continue;
        };
        if !surfaces.contains(s) {
            continue;
        }
        let wanted = match (s, &a.cli) {
            (Surface::Cli, Some(cli)) => cli.paths(),
            _ => vec![a.id.as_str()],
        };
        let missing: Vec<&str> = wanted
            .into_iter()
            .filter(|k| !keys.contains_key(*k))
            .collect();
        if a.pending.iter().any(|p| p == s.name()) {
            if missing.is_empty() {
                out.push(format!(
                    "pending for {} but offered there: drop it from pending",
                    s.name()
                ));
            }
        } else {
            out.extend(missing.into_iter().map(|k| scan::looked_in(*s, k)));
        }
    }
    out
}

/// One failure per key a surface offers that no action names for it, led
/// by the key and naming where it was found.
fn unlisted(actions: &[Action], offered: &[(Surface, Offered)]) -> Vec<String> {
    let mut named: BTreeMap<Surface, BTreeSet<&str>> = BTreeMap::new();
    let mut ids = BTreeSet::new();
    for a in actions {
        ids.insert(a.id.as_str());
        for s in a.surfaces.iter().filter_map(|n| Surface::parse(n)) {
            let keys = named.entry(s).or_default();
            match (s, &a.cli) {
                (Surface::Cli, Some(cli)) => keys.extend(cli.paths()),
                (Surface::Cli, None) => {}
                _ => {
                    keys.insert(a.id.as_str());
                }
            }
        }
    }
    let mut out = Vec::new();
    for (s, o) in offered {
        let Offered::Found(found) = o else { continue };
        let listed = named.get(s);
        for (key, place) in &found.keys {
            if found.exempt.contains(key) || listed.is_some_and(|k| k.contains(key.as_str())) {
                continue;
            }
            out.push(match s {
                Surface::Cli => {
                    format!("{key}: printed by {place}, but no action of {FILE} names it")
                }
                _ if ids.contains(key.as_str()) => format!(
                    "{key}: offered in {place}, but the action does not name {}",
                    s.name()
                ),
                _ => format!("{key}: offered in {place}, but is no action of {FILE}"),
            });
        }
    }
    out
}

/// Checks a field source `<route>` or `<route>:<path>`.
fn source(c: &Contract, routes: &BTreeMap<&str, &RouteSpec>, src: &str) -> Result<(), String> {
    let (id, path) = match src.split_once(':') {
        Some((id, path)) => (id, Some(path)),
        None => (src, None),
    };
    let route = routes
        .get(id)
        .ok_or_else(|| format!("route {id} is not in {CONTRACT}"))?;
    let Some(path) = path else {
        return Ok(());
    };
    if path.is_empty() {
        return Err(format!("{src}: the path after the colon is empty"));
    }
    let answer = if route.lane.is_some() {
        &route.result
    } else {
        &route.response
    };
    let answer = answer
        .as_deref()
        .ok_or_else(|| format!("route {id} answers no JSON object to name a field of"))?;
    // An answer of alternatives (`A|B`) holds the path when one of them does.
    let mut first = None;
    for ty in answer.split('|') {
        match walk(c, src, ty, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                first.get_or_insert(e);
            }
        }
    }
    Err(first.unwrap_or_default())
}

/// Follows `path` from the object `ty` through the contract's objects.
fn walk(c: &Contract, src: &str, ty: &str, path: &str) -> Result<(), String> {
    let mut ty = ty.to_owned();
    for seg in path.split('.') {
        let object = c
            .objects
            .get(&ty)
            .ok_or_else(|| format!("{src}: {ty} is no object, {seg} cannot follow"))?;
        let name = seg.trim_end_matches(['[', ']', '{', '}']);
        let mut field_ty = object
            .fields
            .get(name)
            .ok_or_else(|| format!("{src}: {ty} has no field {name}"))?
            .clone();
        let mut rest = &seg[name.len()..];
        while !rest.is_empty() {
            let (open, inner) = if let Some(r) = rest.strip_prefix("[]") {
                rest = r;
                ("array<", "[]")
            } else if let Some(r) = rest.strip_prefix("{}") {
                rest = r;
                ("map<", "{}")
            } else {
                return Err(format!("{src}: {seg} ends in neither [] nor {{}}"));
            };
            field_ty = field_ty
                .strip_prefix(open)
                .and_then(|t| t.strip_suffix('>'))
                .map(str::to_owned)
                .ok_or_else(|| format!("{src}: {name} is {field_ty}, not a fit for {inner}"))?;
        }
        ty = field_ty;
    }
    Ok(())
}
