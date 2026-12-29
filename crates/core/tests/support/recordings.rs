//! The recordings under `tests/golden`, and the reference's
//! `CompatToolMapping` writes replayed through `vdf::Doc`.

use std::fs;
use std::path::{Path, PathBuf};

use podstage_core::steam::vdf;
use serde_json::Value as Json;

pub fn golden() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden")
}

pub fn read(path: &Path) -> Vec<u8> {
    fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub fn json(path: &Path) -> Json {
    serde_json::from_slice(&read(path)).unwrap()
}

/// Folders directly under `dir`, sorted.
pub fn dirs(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
        .collect();
    out.sort();
    out
}

/// Files under `dir` whose name ends with `suffix`, sorted.
pub fn files(dir: &Path, suffix: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for entry in fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                todo.push(path);
            } else if path.to_string_lossy().ends_with(suffix) {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

pub fn doc(bytes: &[u8]) -> vdf::Doc {
    vdf::Doc::parse(bytes).unwrap_or_else(|e| panic!("{e}\n{}", text(bytes)))
}

fn set(bytes: &[u8], path: &[&str], value: &str) -> Vec<u8> {
    doc(bytes)
        .set(path, value)
        .unwrap_or_else(|e| panic!("{e}"))
}

fn remove(bytes: &[u8], path: &[&str]) -> Vec<u8> {
    doc(bytes).remove(path)
}

fn under<'a>(path: &[&'a str], more: &[&'a str]) -> Vec<&'a str> {
    [path, more].concat()
}

pub const SANDBOX_CFG: &str = "tree/sessions/stream-a/.local/share/Steam/config/config.vdf";
pub const HOST_CFG: &str = "tree/home/player1/.local/share/Steam/config/config.vdf";
const MAPPING: [&str; 5] = [
    "InstallConfigStore",
    "Software",
    "Valve",
    "Steam",
    "CompatToolMapping",
];

/// The reference's `set_compat_mappings(home, wanted, drop)` as
/// single-value sets and removals: the global default first when the block
/// is missing, each wanted entry as Steam writes a per-title choice, then
/// the drops.
pub fn replay_set(input: &[u8], args: &Json) -> Vec<u8> {
    let wanted = args["wanted"].as_object().unwrap();
    let mut out = input.to_vec();
    if !wanted.is_empty() && doc(&out).keys(&MAPPING).is_none() {
        for (key, value) in [
            ("name", "proton_experimental"),
            ("config", ""),
            ("priority", "75"),
        ] {
            out = set(&out, &under(&MAPPING, &["0", key]), value);
        }
    }
    for (app, tool) in wanted {
        let tool = tool.as_str().unwrap();
        for (key, value) in [("name", tool), ("config", ""), ("priority", "250")] {
            out = set(&out, &under(&MAPPING, &[app, key]), value);
        }
    }
    for app in args["drop"].as_array().unwrap() {
        out = remove(&out, &under(&MAPPING, &[app.as_str().unwrap()]));
    }
    out
}

/// Turns the mapping block of `input` into the one of `want` with sets and
/// removals only: entries `want` lacks and the input's entries past the
/// longest run in `want`'s order go, then every value of `want`'s entries
/// is set in order (a no-op where it holds already, a new line where not).
pub fn replay_mirror(input: &[u8], want: &[u8]) -> Vec<u8> {
    let target = doc(want);
    let Some(entries) = target.keys(&MAPPING) else {
        return match doc(input).keys(&MAPPING) {
            Some(_) => remove(input, &MAPPING),
            None => input.to_vec(),
        };
    };
    let have: Vec<String> = doc(input)
        .keys(&MAPPING)
        .unwrap_or_default()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let kept: Vec<&String> = have
        .iter()
        .filter(|k| entries.contains(&k.as_str()))
        .collect();
    let run = kept
        .iter()
        .zip(&entries)
        .take_while(|(a, b)| a.as_str() == **b)
        .count();
    let mut out = input.to_vec();
    for key in &have {
        if !entries.contains(&key.as_str()) || kept[run..].contains(&key) {
            out = remove(&out, &under(&MAPPING, &[key]));
        }
    }
    for entry in &entries {
        let path = under(&MAPPING, &[entry]);
        let leaves = target.keys(&path).unwrap();
        for leaf in &leaves {
            let value = target.get(&under(&path, &[leaf])).unwrap();
            out = set(&out, &under(&path, &[leaf]), value);
        }
        let now: Vec<String> = doc(&out)
            .keys(&path)
            .unwrap()
            .into_iter()
            .map(str::to_owned)
            .collect();
        for leaf in now.iter().filter(|l| !leaves.contains(&l.as_str())) {
            out = remove(&out, &under(&path, &[leaf]));
        }
    }
    out
}
