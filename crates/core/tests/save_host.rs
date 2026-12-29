//! Save sync on the host and the reconcile of a session (inventory
//! F-SAV-01 to F-SAV-08, R-SAV-15 to R-SAV-23, R-SAV-26): the plan of a
//! start, the watcher and the final reconcile, the status, the save
//! commands and the save folder candidates.

#[path = "saves/bench.rs"]
mod bench;
#[allow(dead_code)] // the replay with the service calls is the part used here
#[path = "saves/golden.rs"]
mod golden;
#[path = "prefix/support.rs"]
mod support;

#[path = "save_host/command_rules.rs"]
mod command_rules;
#[path = "save_host/golden_rules.rs"]
mod golden_rules;
#[path = "save_host/guard_rules.rs"]
mod guard_rules;
#[path = "save_host/lock_rules.rs"]
mod lock_rules;
#[path = "save_host/merge_rules.rs"]
mod merge_rules;
#[path = "save_host/placement_rules.rs"]
mod placement_rules;
#[path = "save_host/plan_rules.rs"]
mod plan_rules;
#[path = "save_host/reconcile_rules.rs"]
mod reconcile_rules;
#[path = "save_host/scope_rules.rs"]
mod scope_rules;
#[path = "save_host/signals.rs"]
mod signals;
