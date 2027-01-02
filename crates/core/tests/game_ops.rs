//! The game operations: list, add, save, membership, delete, the kept data
//! of removed games, the probes of one game, the prefix switch with its
//! appid carry, source rows, batch add, update from source, detach and the
//! backups. Two sandboxes, stream-a and stream-b (`pfx::fix`); podman
//! answers from the testkit's table, `/proc` from a scripted one.

#[path = "game_ops/bound.rs"]
mod bound;
#[path = "game_ops/common.rs"]
mod common;
#[path = "game_ops/desk.rs"]
mod desk;

#[path = "game_ops/add.rs"]
mod add;
#[path = "game_ops/batch.rs"]
mod batch;
#[path = "game_ops/copied.rs"]
mod copied;
#[path = "game_ops/delete.rs"]
mod delete;
#[path = "game_ops/desk_rows.rs"]
mod desk_rows;
#[path = "game_ops/desktop.rs"]
mod desktop;
#[path = "game_ops/detach.rs"]
mod detach;
#[path = "game_ops/detach_carry.rs"]
mod detach_carry;
#[path = "game_ops/kept.rs"]
mod kept;
#[path = "game_ops/linked.rs"]
mod linked;
#[path = "game_ops/membership.rs"]
mod membership;
#[path = "game_ops/race.rs"]
mod race;
#[path = "game_ops/save.rs"]
mod save;
#[path = "game_ops/start_choice.rs"]
mod start_choice;
#[path = "game_ops/switch.rs"]
mod switch;
#[path = "game_ops/takeover.rs"]
mod takeover;
#[path = "game_ops/update.rs"]
mod update;
#[path = "game_ops/wine_saves.rs"]
mod wine_saves;

use crate::game_steam::world;
use crate::prefix::support as pfx;
