//! Level 1 rows of the game and save routes (`web/routes_manage.py` of
//! REF). Format: `level1_fields.rs`.

use super::level1_fields::{Row, row};

/// The answer of a game add, save or sandbox switch.
const SAVED: &str = "game:o game.@ENTRY game.@ITEM";

pub fn rows() -> Vec<Row> {
    let saved = format!(
        "{SAVED} library_rw:ls pinned:s unpinned:s new_shortcut_id:b dropped_own:ls \
         own_errors:ls"
    );
    vec![
        // games_list, games.list_games
        row("GET /api/v1/games", "", "[].@ENTRY [].@ITEM"),
        // game_add, games.add_game
        row(
            "POST /api/v1/games",
            "id:s|n name:s target:s @GAME_OPT appears_in:ls|n confirm:ls|n",
            &saved,
        ),
        // game_patch, games.save_game
        row(
            "PATCH /api/v1/games/{id}",
            "name:s|n target:s|n @GAME_OPT appears_in:ls|n confirm:ls|n",
            &saved,
        ),
        // game_delete, games.delete_game (delete_prefix from the query)
        row(
            "DELETE /api/v1/games/{id}",
            "delete_prefix:b|n",
            "id:s sandbox_count:i own_errors:ls prefix_deleted:b prefix_error:s|n",
        ),
        // game_proton_change_clear, games.clear_proton_change
        row("DELETE /api/v1/games/{id}/proton-change", "", "id:s"),
        // game_sandbox_patch, games.set_sandbox
        row(
            "PATCH /api/v1/sandboxes/{name}/games/{id}",
            "shown:b|n autostart:b|n confirm:ls|n",
            &format!("{SAVED} autostart_from:s"),
        ),
        // game_sources, addgames.sources
        row(
            "POST /api/v1/game-sources/{source}",
            "dirs:ls|n",
            "job:s [].@SOURCE_ROW",
        ),
        // games_batch, addgames.add_batch
        row(
            "POST /api/v1/games/batch",
            "items:lo items.source:s items.ref:s|ms items.prefix:s|n items.name:s|n
             items.save:b|n confirm:ls|n",
            "job:s added_items:lo added_items.index:i added_items.id:s skipped:lo
             skipped.ref:s|ms skipped.index:i skipped.code:s skipped.detail:s
             library_rw:ls pinned:ms notes:lo notes.ref:s|ms notes.index:i notes.id:s
             notes.code:s notes.detail:s notes.reason:s|n notes.why:s|n",
        ),
        // game_prefix, games_prefix.set_prefix
        row(
            "POST /api/v1/games/{id}/prefix",
            "mode:s from_sandbox:s|n keep_sync:b|n",
            &format!("job:s @REPORT pinned:s {SAVED}"),
        ),
        // game_detach, games_prefix.detach
        row(
            "POST /api/v1/games/{id}/detach",
            "",
            &format!("job:s @REPORT {SAVED}"),
        ),
        // game_update_from_source, games_prefix.update_from_source
        row(
            "POST /api/v1/games/{id}/update-from-source",
            "apply:b|n confirm:ls|n",
            "job:s source:s changes:ml prefix_note:o|n prefix_note.code:s
             prefix_note.detail:s applied:b new_shortcut_id:b",
        ),
        // game_backups, games_prefix.list_backups (measure from the query)
        row(
            "GET /api/v1/games/{id}/backups",
            "measure:b|n",
            "[].@BACKUP",
        ),
        // game_backup_delete, games_prefix.delete_backup
        row(
            "DELETE /api/v1/games/{id}/backups/{index}",
            "path:s|n",
            "job:s @BACKUP",
        ),
        // game_saves, games_saves.saves, savesync.status
        row(
            "GET /api/v1/sandboxes/{name}/games/{id}/saves",
            "",
            "status:s last_sync:f|n pending_resolution:s|n running:o|n running.pid:i
             running.game:s running.since:f running.ns:s|n running.start:s|n
             running.failed_at:f|n running.error:s|n running.fingerprint:s|n
             conflicts:mo conflicts.host_snapshot:s|n conflicts.sandbox_snapshot:s|n
             conflicts.host_mtime:f|n conflicts.sandbox_mtime:f|n snapshots:lo
             snapshots.name:s snapshots.when:f|n snapshots.side:s snapshots.reason:s
             snapshots.held:b problems:ls pairs:lo pairs.host:s pairs.sandbox:s
             pairs.default:s pairs.missing:s pairs.reason:s pairs.status:s scope:s
             sandbox:s save_sync:b",
        ),
        // game_save_command, games_saves.save_command
        row(
            "POST /api/v1/sandboxes/{name}/games/{id}/saves",
            "action:s arg:s|n",
            "message:s",
        ),
        // game_save_candidates, games_saves.save_candidates
        row(
            "POST /api/v1/sandboxes/{name}/games/{id}/save-candidates",
            "prefix:s|n",
            "job:s [].rel:s [].files:i [].size:i [].newest:f [].side:s [].shown:s
             [].sandbox:s [].host:s|n",
        ),
        // game_own_add, games_own.own_add
        row(
            "POST /api/v1/sandboxes/{name}/games/own-add",
            "id:s|n game:o|n game.name:s|n game.target:s|n game.@GAME_OPT path:s",
            "line:s host:s",
        ),
        // game_own_reset, games_own.own_reset
        row(
            "POST /api/v1/sandboxes/{name}/games/{id}/own-reset",
            "path:s",
            "@OWN_STATE",
        ),
        // game_own_file, games_own.own_read (path from the query)
        row(
            "GET /api/v1/sandboxes/{name}/games/{id}/own-file",
            "path:s",
            "path:s host:s text:s size:i source:s max:i newline:s",
        ),
        // game_own_file_write, games_own.own_write
        row(
            "POST /api/v1/sandboxes/{name}/games/{id}/own-file",
            "path:s text:s newline:s|n",
            "@OWN_STATE",
        ),
        // mo2_starts, games_own.mo2_starts (target and args from the query)
        row(
            "GET /api/v1/sandboxes/{name}/mo2",
            "target:s|n args:s|n",
            "mo2:o|n mo2.titles:ls mo2.start:s",
        ),
        // fs_list, games_fs.fs_list (path and kind from the query)
        row(
            "GET /api/v1/fs",
            "path:s|n kind:s|n",
            "path:s parent:s truncated:b entries:lo entries.name:s entries.dir:b",
        ),
        // game_art (image answer): the handler reads no query; the web UI
        // sends v as a cache key (manage/util.mjs).
        row("GET /api/v1/games/{id}/art/{slot}", "v:s|n", ""),
        // game_art_store, games_art.store_art
        row("POST /api/v1/games/{id}/art/{slot}", "", "path:s"),
        // game_art_discard, games_art.discard_art
        row("DELETE /api/v1/games/{id}/art", "", "discarded:i"),
    ]
}
