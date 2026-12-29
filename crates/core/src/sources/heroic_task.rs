//! The play task of a GOG `goggame-<id>.info` and the command line it
//! makes.

use serde_json::Value;

use super::heroic::{dicts, str_of, truthy};

/// The primary file task of a `goggame-<id>.info`, else the first.
pub(super) fn play_task(info: &Value) -> Option<&Value> {
    let tasks: Vec<&Value> = dicts(info.get("playTasks"))
        .into_iter()
        .filter(|t| {
            t.get("type").and_then(Value::as_str).unwrap_or("FileTask") == "FileTask"
                && !str_of(t, "path").is_empty()
        })
        .collect();
    tasks
        .iter()
        .find(|t| truthy(t.get("isPrimary")))
        .or(tasks.first())
        .copied()
}

pub(super) fn task_args(task: Option<&Value>) -> String {
    match task.and_then(|t| t.get("arguments")) {
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| match x {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .map(|w| shell_word(&w))
            .collect::<Vec<_>>()
            .join(" "),
        Some(Value::String(s)) => s.replace('\\', "/"),
        _ => String::new(),
    }
}

/// One word quoted for a shell line (`shlex.join`).
pub(super) fn shell_word(w: &str) -> String {
    if !w.is_empty()
        && w.chars()
            .all(|c| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c))
    {
        w.to_owned()
    } else {
        format!("'{}'", w.replace('\'', "'\"'\"'"))
    }
}

pub(super) fn join(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|a| a.trim())
        .filter(|a| !a.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
