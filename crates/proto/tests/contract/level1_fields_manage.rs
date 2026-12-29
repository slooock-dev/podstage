//! Level 1 rows of the sandbox jobs, setup and settings routes
//! (`web/routes_manage.py` of REF). Format: `level1_fields.rs`.

use super::level1_fields::{Row, row};

pub fn rows() -> Vec<Row> {
    vec![
        // sandbox_delete, sandboxes.delete_sandbox
        row(
            "DELETE /api/v1/sandboxes/{name}",
            "delete_data:b|n",
            "job:s name:s home:s data_deleted:b",
        ),
        // sandbox_clear_overlay, sandboxes.clear_overlay (result null)
        row("POST /api/v1/sandboxes/{name}/clear-overlay", "", "job:s"),
        // sandbox_sizes, sandboxes.sizes
        row(
            "GET /api/v1/sandboxes/{name}/sizes",
            "",
            "job:s home:i|n overlay:i|n",
        ),
        // sandbox_host_login, sandboxes.host_login_prepare and _finish
        row(
            "POST /api/v1/sandboxes/{name}/host-login",
            "confirm_desktop_steam:b|n always_close_desktop_steam:b|n",
            "job:s rc:i",
        ),
        // steam_library, sandboxes.steam_library
        row("GET /api/v1/steam/library", "", "[].appid:i [].name:s"),
        // home_root, setup.move_home_root (result a bare string)
        row("POST /api/v1/settings/home-root", "path:s", "job:s"),
        // doctor, setup.doctor
        row(
            "GET /api/v1/doctor",
            "",
            "job:s [].group:s [].checks:lo [].checks.@CHECK",
        ),
        // setup_plan, setup.setup_plan(ensure_web=False)
        row(
            "GET /api/v1/setup/plan",
            "",
            "job:s web:o|n web.decision:s|n web.error:s|n checks:lo checks.@CHECK
             staged:ms commands:ls ufw_checks:ls",
        ),
        // doctor_fix, setup.fix_plan and setup.run_fix
        row(
            "POST /api/v1/doctor/fix",
            "check:s show:b|n",
            "job:s commands:ls needs_root:b fix:s|n done:b output:s",
        ),
        // doctor_fix_all, setup.fix_all
        row(
            "POST /api/v1/doctor/fix-all",
            "",
            "job:s done:ls failed:ms skipped:ms root:lo root.checks:ls root.commands:ls",
        ),
        // doctor_applied, setup.mark_applied
        row("POST /api/v1/doctor/applied", "check:s", ""),
        // settings_get, setup.settings
        row("GET /api/v1/settings", "", "@SETTINGS"),
        // settings_patch, setup.update_settings
        row(
            "PATCH /api/v1/settings",
            "@SETTINGS_PATCH",
            "@SETTINGS restart:ls",
        ),
        // image_build, setup.build_image (result a bare string)
        row("POST /api/v1/image/build", "backend:s", "job:s"),
        // image_prune, setup.prune_images
        row("POST /api/v1/image/prune", "", "job:s count:i freed:i"),
        // update_check, setup.check_update, update.UpdateInfo
        row(
            "POST /api/v1/update",
            "",
            "current:s latest:s is_newer:b url:s mentions_image_rebuild:b",
        ),
        // uninstall_inventory, teardown.Artifact
        row(
            "GET /api/v1/uninstall",
            "",
            "[].key:s [].label:s [].present:b [].detail:s [].root:b [].shared:b",
        ),
        // uninstall
        row(
            "POST /api/v1/uninstall",
            "sandboxes:b|n shared:b|n",
            "commands:ls needs_root:b unit:s delay_s:i",
        ),
        // web_status, setup.web_status, service.status
        row(
            "GET /api/v1/web/status",
            "",
            "enabled:b|n unit:b active:b bind:s port:i url:s|n display:b",
        ),
    ]
}
