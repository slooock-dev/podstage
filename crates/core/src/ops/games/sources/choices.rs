//! The start files a scan row offers: the row as the listing fills it, once
//! per start file.

use podstage_proto::api::StartChoice;

use crate::config::Config;
use crate::games::model::Roots;
use crate::sources::Found;

use super::{Seen, completed};

/// The choices of `found`: its start files that can be added, empty with
/// fewer than two. Call before the row joins `seen`, or its own start file
/// reads as a duplicate of itself.
pub(super) fn of(cfg: &Config, roots: &Roots, seen: &Seen, found: &Found) -> Vec<StartChoice> {
    if !found.row.blocked.is_empty() {
        return Vec::new();
    }
    let out: Vec<StartChoice> = found
        .starts
        .iter()
        .filter(|s| s.row.blocked.is_empty())
        .filter_map(|start| {
            let row = completed(cfg, roots, seen, start);
            Some(StartChoice {
                target: row.r#ref.target?,
                start_file: row.start_file?,
                start_kind: row.start_kind?,
                kind: row.kind,
                runs_with: row.runs_with,
                prefix: row.prefix,
                notes: row.notes,
                duplicate: row.duplicate,
                warnings: row.warnings,
            })
        })
        .collect();
    if out.len() < 2 { Vec::new() } else { out }
}
