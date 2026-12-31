//! What the session-files test targets share: the contract, samples, and
//! the reading of a file object's note.

#![allow(dead_code)]

use std::fmt::Debug;

use podstage_proto::contract::{Contract, ObjectSpec};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

pub const CONTRACT: &str = include_str!("../../../../contracts/session-files-v1.json");
pub const HOST_CONTRACT: &str = include_str!("../../../../contracts/host-v3.json");

pub fn contract() -> Contract {
    Contract::load(CONTRACT).unwrap()
}

pub struct Sample {
    pub name: &'static str,
    pub full: Value,
    pub minimal: Value,
    /// Reads a value as the sample's type and writes it again.
    pub rewrite: fn(&Value) -> Result<Value, String>,
}

/// Serialises both values; each must read back equal, or the type writes a
/// field it cannot read.
pub fn sample<T>(name: &'static str, full: T, minimal: T) -> Sample
where
    T: Serialize + DeserializeOwned + PartialEq + Debug,
{
    let full_v = serde_json::to_value(&full).unwrap();
    let minimal_v = serde_json::to_value(&minimal).unwrap();
    assert_eq!(
        serde_json::from_value::<T>(full_v.clone()).unwrap(),
        full,
        "{name}"
    );
    assert_eq!(
        serde_json::from_value::<T>(minimal_v.clone()).unwrap(),
        minimal,
        "{name}"
    );
    Sample {
        name,
        full: full_v,
        minimal: minimal_v,
        rewrite: |v| {
            let t: T = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
            serde_json::to_value(&t).map_err(|e| e.to_string())
        },
    }
}

/// The labels of a file object's note, in this order.
pub const LABELS: [&str; 8] = [
    "Path:",
    "Shape:",
    "Atomic:",
    "Missing:",
    "Empty:",
    "Unparsable:",
    "Unknown keys:",
    "Runtime:",
];

/// Labels that may follow `Runtime:`, in this order.
pub const MORE_LABELS: [&str; 4] = ["Root:", "Guard:", "Time:", "Format:"];

/// The text of `label` in `note`, up to the next label.
pub fn label<'a>(note: &'a str, label: &str) -> Option<&'a str> {
    let start = note.find(label)? + label.len();
    let rest = &note[start..];
    let end = LABELS
        .iter()
        .chain(MORE_LABELS.iter())
        .filter_map(|l| rest.find(l))
        .min()
        .unwrap_or(rest.len());
    Some(rest[..end].trim())
}

pub fn is_file(note: Option<&str>) -> bool {
    note.is_some_and(|n| n.starts_with("Path:"))
}

/// The type a file object names in `Shape:`; `object` for the object itself.
pub fn shape(note: &str) -> &str {
    let text = label(note, "Shape:").unwrap_or("");
    text.split([' ', ',', '.']).next().unwrap_or("")
}

/// The element type of `array<T>` or `map<T>`, else `ty`.
pub fn inner(ty: &str) -> &str {
    ty.strip_prefix("array<")
        .or_else(|| ty.strip_prefix("map<"))
        .and_then(|t| t.strip_suffix('>'))
        .unwrap_or(ty)
}

pub fn files(c: &Contract) -> Vec<(&String, &ObjectSpec)> {
    c.objects
        .iter()
        .filter(|(_, o)| is_file(o.note.as_deref()))
        .collect()
}

pub fn note<'a>(c: &'a Contract, object: &str) -> &'a str {
    c.objects[object].note.as_deref().unwrap_or("")
}

pub fn head<'a>(c: &'a Contract, start: &str) -> &'a str {
    c.notes
        .iter()
        .find(|n| n.starts_with(start))
        .unwrap_or_else(|| panic!("no head note {start}"))
}

pub const JOURNAL_RULE: &str = "Journal paths (normative, R-PFX-07)";
pub const JOURNAL_HEADER: &str = "field | what the host computes | how the file's value is used";

/// The prose before the table and the rows, field to its two cells.
pub fn journal_table() -> (String, Vec<(String, String, String)>) {
    let c = contract();
    let rule = head(&c, JOURNAL_RULE);
    let mut lines = rule.split('\n');
    let prose = lines.next().unwrap().to_owned();
    let header = lines.next().expect("the table follows the prose");
    assert_eq!(header, JOURNAL_HEADER);
    let rows = lines
        .map(|line| {
            let cells: Vec<&str> = line.split(" | ").collect();
            assert_eq!(cells.len(), 3, "a row has three cells: {line}");
            let field = cells[0]
                .strip_prefix('`')
                .and_then(|f| f.strip_suffix('`'))
                .unwrap_or_else(|| panic!("the field in backticks: {line}"));
            (field.to_owned(), cells[1].to_owned(), cells[2].to_owned())
        })
        .collect();
    (prose, rows)
}

pub fn journal_row<'a>(rows: &'a [(String, String, String)], field: &str) -> (&'a str, &'a str) {
    rows.iter()
        .find(|r| r.0 == field)
        .map(|r| (r.1.as_str(), r.2.as_str()))
        .unwrap_or_else(|| panic!("no row {field}"))
}

/// The values a cell names before its first colon, each in backticks.
pub fn named(used: &str) -> Vec<&str> {
    let list = used.split(": ").next().unwrap();
    list.split('`').skip(1).step_by(2).collect()
}
