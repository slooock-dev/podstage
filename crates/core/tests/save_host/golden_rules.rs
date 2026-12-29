//! The recordings of 0.10 with service calls (`status`, `request`,
//! `reconcile`), replayed whole through the service's code: the status
//! from the vault folder ([`status::vault_view`]), the request as the
//! engine's vault write ([`engine::request`]), the reconcile as an
//! explicit pass over the one vault.
//!
//! Where the port answers differently by design:
//!
//! | Recording | 0.10 | Port |
//! |-----------|------|------|
//! | every `status` | the stored `pairs` entries | per config pair (`SaveStatus.pairs`); the stored entries are compared in the expected tree's `state.json` |
//! | every `status` | `running` is the whole marker | `game` and `since` only |
//! | every `status` | snapshots oldest first | newest first, each with `held` |
//! | `lock-held`, call 2 | `request` records while the prefix lock is held | the engine's vault write records; the service refuses first (`Code::LockBusy`, `command_rules::test_resolve_while_stopped_refuses_under_a_held_prefix_lock`) |

use std::path::Path;

use podstage_core::error::Result as CoreResult;
use podstage_core::run::Ctx;
use podstage_core::saves::engine;
use podstage_core::saves::reconcile;
use podstage_core::saves::status::{self, VaultView};
use podstage_core::saves::vault::Vault;
use podstage_testkit::covers;
use serde_json::{Map, Value, json};

use super::golden;

struct Port;

impl golden::Service for Port {
    fn call(&self, ctx: &Ctx, vault: &Path, name: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match name {
            "status" => Ok(view_form(&status::vault_view(Some(vault)))),
            "request" => engine::parse_keep(args["keep"].as_str()?)
                .and_then(|keep| engine::request(ctx, &Vault::open(vault)?, keep))
                .map(|()| Value::Null),
            "reconcile" => Ok(json!(
                reconcile::explicit(ctx, &[vault.to_path_buf()], &[]).lines
            )),
            _ => return None,
        })
    }

    /// A recorded status without the stored pairs, its marker as game and
    /// since.
    fn recorded(&self, name: &str, returned: &Value) -> Value {
        if name != "status" {
            return returned.clone();
        }
        let mut out = returned.clone();
        if let Some(map) = out.as_object_mut() {
            map.remove("pairs");
            if let Some(run) = map.get("running").filter(|r| !r.is_null()) {
                let run = json!({"game": run["game"], "since": run["since"]});
                map.insert("running".into(), run);
            }
        }
        out
    }
}

/// The port's vault status in the recording's form; a problem line, which
/// 0.10 had none of, shows as `problems`.
fn view_form(v: &VaultView) -> Value {
    let secs = |t: Option<u64>| t.map(|t| t as f64);
    let conflicts: Map<String, Value> = v
        .conflicts
        .iter()
        .map(|c| {
            let entry = json!({
                "host_mtime": secs(c.host_mtime),
                "host_snapshot": c.host_snapshot,
                "sandbox_mtime": secs(c.sandbox_mtime),
                "sandbox_snapshot": c.sandbox_snapshot,
            });
            (c.pair.to_string(), entry)
        })
        .collect();
    let names: Vec<&str> = v.snapshots.iter().rev().map(|s| s.name.as_str()).collect();
    let mut out = json!({
        "conflicts": conflicts,
        "last_sync": secs(v.last_sync),
        "pending_resolution": v.pending_resolution,
        "running": v.running.as_ref().map(|r| json!({"game": r.game, "since": r.since as f64})),
        "snapshots": names,
        "status": v.status,
    });
    if !v.problems.is_empty() {
        out["problems"] = json!(v.problems);
    }
    out
}

fn case(name: &str) -> std::path::PathBuf {
    golden::cases()
        .into_iter()
        .find(|c| c.ends_with(name))
        .unwrap()
}

/// The cases with service calls match as recorded, apart from the
/// deviations above.
#[test]
fn test_service_recordings_match() {
    covers!("F-SAV-04", "R-SAV-15", "R-SAV-19", "T-SAV-13", "T-SAV-18");
    let mut failed = Vec::new();
    for name in [
        "lock-free-reconcile",
        "lock-held",
        "lock-held-reconcile",
        "request-and-status",
        "pre-both-differ",
        "pre-first-conflict",
        "rebase-no-vault",
        "removed-pair",
        "resolve-keep-host",
        "resolve-keep-sandbox",
        "retention",
    ] {
        let diffs = golden::replay_with(&case(name), &[], None, None, Some(&Port));
        if !diffs.is_empty() {
            failed.push(format!("== {name}\n{}", diffs.join("\n")));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
