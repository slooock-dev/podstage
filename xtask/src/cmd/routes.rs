//! `cargo xtask routes [--root PATH] [--write]`: the route table
//! `crates/proto/src/api/routes.rs`, generated from the routes of
//! `contracts/client-v2.json`. With `--write` it writes the file; without,
//! it fails when the file is not what the contract gives (the `contracts`
//! gate step runs that check). One line per route, the builders of
//! `crates/proto/src/api/mod.rs`; a code is the `Code` variant of its
//! name, so a name `Code` lacks fails the build of proto. A field no
//! builder expresses fails here, named.

use std::fs;
use std::path::Path;

use serde_json::Value;

const CONTRACT: &str = "contracts/client-v2.json";
pub const TABLE: &str = "crates/proto/src/api/routes.rs";

const HEADER: &str = "\
//! The route table: every route of `contracts/client-v2.json`, in the
//! file's order. Generated from the contract by `cargo xtask routes
//! --write`; do not edit. The `contracts` gate step fails while this file
//! is not what the contract gives.

use crate::codes::Code::*;

use super::{Lane, Media, Method, Route};

/// Every route of `contracts/client-v2.json`, in the file's order.
#[rustfmt::skip]
pub static ROUTES: &[Route] = &[
";

/// `cargo xtask routes [--root PATH] [--write]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let (root, given) = super::options(args, &["--write"])?;
    if given.contains(&"--write") {
        let table = generate(&read(&root.join(CONTRACT))?)?;
        return fs::write(root.join(TABLE), table)
            .map_err(|e| format!("cannot write {TABLE}: {e}"));
    }
    check(&root)
}

/// Fails unless the table file is what the contract gives.
pub fn check(root: &Path) -> Result<(), String> {
    let want = generate(&read(&root.join(CONTRACT))?)?;
    if read(&root.join(TABLE))? != want {
        return Err(format!(
            "{TABLE} is not the table of {CONTRACT}; run `cargo xtask routes --write`"
        ));
    }
    Ok(())
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// The table file for the contract text `contract`.
pub fn generate(contract: &str) -> Result<String, String> {
    let value: Value =
        serde_json::from_str(contract).map_err(|e| format!("cannot parse {CONTRACT}: {e}"))?;
    let routes = value["routes"]
        .as_array()
        .ok_or_else(|| format!("{CONTRACT} has no routes"))?;
    let mut out = HEADER.to_owned();
    for route in routes {
        let id = route["id"].as_str().unwrap_or("?");
        let line = line(route).map_err(|e| format!("{CONTRACT}: route {id}: {e}"))?;
        out.push_str(&format!("    {line},\n"));
    }
    out.push_str("];\n");
    Ok(out)
}

fn text<'a>(route: &'a Value, field: &str) -> Result<&'a str, String> {
    route[field]
        .as_str()
        .ok_or_else(|| format!("{field} is no string"))
}

fn optional<'a>(route: &'a Value, field: &str) -> Result<Option<&'a str>, String> {
    match &route[field] {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s)),
        _ => Err(format!("{field} is neither a string nor null")),
    }
}

/// `resolution_needed` as `ResolutionNeeded`.
fn variant(name: &str) -> String {
    name.split('_')
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map_or_else(String::new, |c| {
                c.to_ascii_uppercase().to_string() + chars.as_str()
            })
        })
        .collect()
}

fn codes(route: &Value, field: &str) -> Result<Vec<String>, String> {
    let list = route[field]
        .as_array()
        .ok_or_else(|| format!("{field} is no list"))?;
    list.iter()
        .map(|c| {
            c.as_str()
                .map(variant)
                .ok_or_else(|| format!("{field}: a code is no string"))
        })
        .collect()
}

/// One route as its builder chain.
fn line(route: &Value) -> Result<String, String> {
    let method = match text(route, "method")? {
        "GET" => "Get",
        "POST" => "Post",
        "PATCH" => "Patch",
        "DELETE" => "Delete",
        other => return Err(format!("method {other}")),
    };
    let mut out = format!(
        "Route::new({:?}, Method::{method}, {:?})",
        text(route, "id")?,
        text(route, "path")?
    );
    match text(route, "caller")? {
        "manage" => {}
        "device" => out.push_str(".device()"),
        "open" => out.push_str(".open()"),
        "local" => out.push_str(".local()"),
        "socket" => out.push_str(".socket()"),
        other => return Err(format!("caller {other}")),
    }
    match (text(route, "body")?, method) {
        ("none", "Get") => {}
        ("json", m) if m != "Get" => {}
        ("image", m) if m != "Get" => out.push_str(".image_body()"),
        (body, _) => return Err(format!("body {body} with method {method}")),
    }
    if let Some(request) = optional(route, "request")? {
        out.push_str(&format!(".req({request:?})"));
    }
    let status = route["status"].as_u64().ok_or("status is no number")?;
    let response = optional(route, "response")?;
    let read = optional(route, "read")?;
    if let Some(lane) = optional(route, "lane")? {
        let lane = match lane {
            "session:<sid>" => "Session",
            "maintenance" => "Maintenance",
            "checks" => "Checks",
            other => return Err(format!("lane {other}")),
        };
        if response != Some("JobStarted") || status != 202 {
            return Err("a job route answers 202 JobStarted".to_owned());
        }
        let result = optional(route, "result")?.ok_or("a job route has no result")?;
        out.push_str(&format!(".job(Lane::{lane}, {result:?})"));
        match read {
            Some("jobs.get") => {}
            Some(read) => out.push_str(&format!(".read({read:?})")),
            None => return Err("a job route has no read".to_owned()),
        }
    } else {
        if optional(route, "result")?.is_some() {
            return Err("a result without a lane".to_owned());
        }
        if let Some(response) = response {
            out.push_str(&format!(".res({response:?})"));
        }
        match status {
            200 => {}
            201 => out.push_str(".created()"),
            other => return Err(format!("status {other}")),
        }
        if let Some(read) = read {
            out.push_str(&format!(".read({read:?})"));
        }
    }
    match text(route, "media")? {
        "json" => {}
        "html" => out.push_str(".media(Media::Html)"),
        "png" => out.push_str(".media(Media::Png)"),
        "image" => out.push_str(".media(Media::Image)"),
        "file" => out.push_str(".media(Media::File)"),
        other => return Err(format!("media {other}")),
    }
    for (field, builder) in [("codes", "codes"), ("job_codes", "job_codes")] {
        let list = codes(route, field)?;
        if !list.is_empty() {
            out.push_str(&format!(".{builder}(&[{}])", list.join(", ")));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn route() -> Value {
        json!({
            "id": "a.run", "method": "POST", "path": "/api/v1/a/{sid}/run",
            "caller": "local", "body": "json", "request": "RunRequest",
            "response": "JobStarted", "status": 202, "media": "json",
            "lane": "maintenance", "result": "Ran", "read": "a.get",
            "codes": ["invalid", "port_busy"], "job_codes": ["no_answer"], "note": "x"
        })
    }

    #[test]
    fn test_a_route_becomes_one_builder_line() {
        assert_eq!(
            line(&route()).unwrap(),
            "Route::new(\"a.run\", Method::Post, \"/api/v1/a/{sid}/run\").local()\
             .req(\"RunRequest\").job(Lane::Maintenance, \"Ran\").read(\"a.get\")\
             .codes(&[Invalid, PortBusy]).job_codes(&[NoAnswer])"
        );
        let get = json!({
            "id": "a.list", "method": "GET", "path": "/a", "caller": "open",
            "body": "none", "request": null, "response": null, "status": 200,
            "media": "html", "lane": null, "result": null, "read": null,
            "codes": [], "job_codes": []
        });
        assert_eq!(
            line(&get).unwrap(),
            "Route::new(\"a.list\", Method::Get, \"/a\").open().media(Media::Html)"
        );
        // The builders' own default needs no word; the wider one is named.
        for (caller, word) in [("manage", ""), ("device", ".device()")] {
            let mut r = get.clone();
            r["caller"] = json!(caller);
            assert_eq!(
                line(&r).unwrap(),
                format!("Route::new(\"a.list\", Method::Get, \"/a\"){word}.media(Media::Html)")
            );
        }
    }

    #[test]
    fn test_a_field_no_builder_expresses_fails() {
        for (field, value, why) in [
            ("lane", json!("other"), "lane other"),
            ("status", json!(204), "a job route answers 202 JobStarted"),
            ("body", json!("none"), "body none with method Post"),
            ("read", Value::Null, "a job route has no read"),
            ("caller", json!("anyone"), "caller anyone"),
            ("method", json!("PUT"), "method PUT"),
            ("media", json!("xml"), "media xml"),
            ("lane", Value::Null, "a result without a lane"),
        ] {
            let mut r = route();
            r[field] = value;
            assert_eq!(line(&r).unwrap_err(), why, "{field}");
        }
    }

    #[test]
    fn test_a_stale_table_fails_and_write_fixes_it() {
        let dir = tempfile::tempdir().unwrap();
        let contract = json!({ "routes": [route()] }).to_string();
        fs::create_dir_all(dir.path().join("contracts")).unwrap();
        fs::create_dir_all(dir.path().join(TABLE).parent().unwrap()).unwrap();
        fs::write(dir.path().join(CONTRACT), &contract).unwrap();
        fs::write(dir.path().join(TABLE), "stale").unwrap();
        let err = check(dir.path()).unwrap_err();
        assert!(err.contains("cargo xtask routes --write"), "{err}");
        let root = dir.path().to_string_lossy().into_owned();
        run(&["--root".to_owned(), root, "--write".to_owned()]).unwrap();
        check(dir.path()).unwrap();
        assert!(
            read(&dir.path().join(TABLE))
                .unwrap()
                .contains("Lane::Maintenance")
        );
    }
}
