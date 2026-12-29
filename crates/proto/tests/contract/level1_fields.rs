//! The level 1 fields per route that `level1.rs` holds against the change
//! list, walked from the reference handlers to the leaves.
//!
//! A row is a level 1 route with the fields its handler reads from the
//! request (body or query) and the fields of every answer it gives, the job
//! result included (`job` is the 202 answer). An entry is `path:kinds`:
//! `path` joins field names with `.`, `[]` is the element of a bare list,
//! a list or map level inside the path is not written. `kinds` joins with
//! `|` what the field holds: `s` string, `i` integer, `f` number, `b`
//! boolean, `o` object, `l`/`m` followed by the element kind for a list or
//! a map, `n` null or a key the handler leaves out (a request: a key the
//! client may leave out). `<stream>` stands for the stream server name a
//! level 1 field began with; the contract may not spell it. A route whose
//! handler reads and answers no field has no row.
//!
//! `@NAME` (or `prefix.@NAME`) inserts a group below, each path under
//! `prefix.`.

/// One level 1 route: the request fields and the answer fields.
pub struct Row {
    pub route: &'static str,
    pub req: Vec<String>,
    pub ans: Vec<String>,
}

/// `config.GameEntry` as `dataclasses.asdict` gives it (`games.list_games`,
/// the `game` of every game answer); `saves` through `SavePair.to_dict`.
const ENTRY: &str = "id:s name:s kind:s target:s args:s workdir:s env:ms compat_tool:s
    prefix:s mounts:ls art:ms host_lock:s saves:lo saves.host:s saves.sandbox:s|n
    shared_prefix:s own_files:ls desktop_appid:i source:s source_ref:s
    prefix_per_sandbox:b umu_legacy_prefix:b proton_drift_ok:b save_sync:b";

/// What `games._item` adds to an entry.
const ITEM: &str = "prefix_kind:s shared_blocked:s desktop:b takes_over:b has_source:b
    prefix_shown:s problems:ls appears_in:lo appears_in.sandbox:s appears_in.autostart:b
    appears_in.status:s appears_in.left_out:s hidden_in:ls sandbox_count:i
    lock:o|n lock.game:s|n lock.session:s|n lock.since:s|n lock.pid:i|n
    proton_change:o|n proton_change.from:s proton_change.to:s proton_change.sandbox:s
    proton_change.older:b proton_change.at:s backups:i saves_status:s|ms art_slots:ls
    mo2:o|n mo2.titles:ls mo2.start:s";

/// The editor's fields a game add, save or `own_add` takes (`_SAVABLE`
/// without `id`, `name` and `target`).
const GAME_OPT: &str = "kind:s|n env:ms|n mounts:ls|n art:ms|n source:s|n saves:lo|n
    saves.host:s saves.sandbox:s|n own_files:ls|n desktop_appid:i|n proton_drift_ok:b|n
    save_sync:b|n args:s|n workdir:s|n compat_tool:s|n prefix:s|n host_lock:s|n
    shared_prefix:s|n mo2_start:s|n source_ref:s|n";

/// `games.entry_data`: an entry without `id`, every key present.
const ENTRY_DATA: &str = "name:s kind:s target:s env:ms mounts:ls art:ms source:s saves:lo
    saves.host:s saves.sandbox:s|n own_files:ls desktop_appid:i proton_drift_ok:b
    save_sync:b args:s workdir:s compat_tool:s prefix:s host_lock:s shared_prefix:s
    source_ref:s";

/// `sandboxes.sandbox_dict`: `config.SessionConfig` with its games.
const SANDBOX: &str = "name:s resolution:s dynamic_resolution:b app_ids:li backend:s
    <stream>_port_base:i home:s <stream>_extra:ms <stream>_fec_percent:i
    <stream>_keyboard_layout:s <stream>_keyboard_variant:s
    <stream>_disconnect_grace_min:i preview_interval_s:i extra_mounts:ls library_rw:b
    stream_name:s games:lo games.@ENTRY autostart_game:s hidden_games:ls steam:b
    surface:s";

/// A sandbox PATCH body: `tune.PATCHABLE` and `sandboxes._SAVABLE`.
const SANDBOX_PATCH: &str = "name:s|n resolution:s|n dynamic_resolution:b|n backend:s|n
    <stream>_port_base:i|n app_ids:li|n extra_mounts:ls|n library_rw:b|n
    <stream>_keyboard_layout:s|n <stream>_keyboard_variant:s|n steam:b|n
    preview_interval_s:i|n stream_name:s|n <stream>_extra:ms|n <stream>_fec_percent:i|n
    <stream>_disconnect_grace_min:i|n surface:s|n";

/// A start body (`routes_play._start_request`).
const START: &str = "sandbox:s resolution:s|n surface:s|n force:b|n close_sandbox_steam:b|n
    confirm_desktop_steam:b|n leave_out_taken_over:b|n always_close_desktop_steam:b|n";

/// `types.Blocker.to_dict`.
const BLOCKER: &str = "code:s detail:s overridable:b";

/// Every progress a job reports: `_say`, the batch, `image.BuildStep`.
const PROGRESS: &str = "text:s index:i|n total:i|n fraction:f|n image:s|n cached:b|n";

/// The extras an `ActionError` carries into a job (`jobs.Job.extra`).
const EXTRA: &str = "confirm:ls|n sandboxes:ls|n autostart_from_name:s|n owner:s|n
    clear:s|n lock:s|n port:i|n proto:s|n name:s|n old:s|n";

/// A job row of the state (`routes_play.state`).
const JOB_ROW: &str = "id:s lane:s kind:s sandbox:s state:s progress:o|n progress.@PROGRESS
    started:f";

/// `setup._check_dict`.
const CHECK: &str = "name:s status:s detail:s fix:s group:s root:b fix_all:b";

/// `setup.settings`.
const SETTINGS: &str = "language:s close_desktop_steam:b close_desktop_steam_remote:b
    preview_keep_last:b mouse_keyboard:b perf_metrics:b guide_hold_ms:i experimental:mb
    game_dirs:ls web:o web.enabled:b|n web.bind:s web.port:i web.access_requests:b
    home_root:s retired_port_bases:li";

/// A settings PATCH body (`setup._settings_errors`; `web.enabled` refused).
const SETTINGS_PATCH: &str = "language:s|n close_desktop_steam:b|n
    close_desktop_steam_remote:b|n preview_keep_last:b|n mouse_keyboard:b|n
    perf_metrics:b|n guide_hold_ms:i|n experimental:mb|n game_dirs:ls|n web:o|n
    web.bind:s|n web.port:i|n web.access_requests:b|n";

/// `games_prefix._backup_dict`.
const BACKUP: &str = "index:i path:s shown:s sandbox:s why:s size:i measured:s";

/// `games_prefix._report`.
const REPORT: &str = "moved:ll backups:lo backups.id:s backups.@BACKUP waiting:ll notes:ll
    failed:ll summary:ls";

/// `games_own._own_state`.
const OWN_STATE: &str = "path:s host:s copy:s copied:b desktop_missing:b not_regular:b
    live:b";

/// `addgames._row`.
const SOURCE_ROW: &str = "ref:s|ms source:s name:s kind:s runs_with:s prefix_choices:ls
    prefix:s note:s sandboxes_note:ls duplicate:b blocked:s save_hint:s entry:o
    entry.@ENTRY_DATA default_pick:b";

fn group(name: &str) -> &'static str {
    match name {
        "ENTRY" => ENTRY,
        "ITEM" => ITEM,
        "GAME_OPT" => GAME_OPT,
        "ENTRY_DATA" => ENTRY_DATA,
        "SANDBOX" => SANDBOX,
        "SANDBOX_PATCH" => SANDBOX_PATCH,
        "START" => START,
        "BLOCKER" => BLOCKER,
        "PROGRESS" => PROGRESS,
        "EXTRA" => EXTRA,
        "JOB_ROW" => JOB_ROW,
        "CHECK" => CHECK,
        "SETTINGS" => SETTINGS,
        "SETTINGS_PATCH" => SETTINGS_PATCH,
        "BACKUP" => BACKUP,
        "REPORT" => REPORT,
        "OWN_STATE" => OWN_STATE,
        "SOURCE_ROW" => SOURCE_ROW,
        other => panic!("no group {other}"),
    }
}

/// The entries of `text`, groups inserted.
fn entries(text: &str, prefix: &str, out: &mut Vec<String>) {
    for tok in text.split_whitespace() {
        match tok.split_once('@') {
            Some((under, name)) => entries(group(name), &format!("{prefix}{under}"), out),
            None => out.push(format!("{prefix}{tok}")),
        }
    }
}

pub fn row(route: &'static str, req: &str, ans: &str) -> Row {
    let (mut r, mut a) = (Vec::new(), Vec::new());
    entries(req, "", &mut r);
    entries(ans, "", &mut a);
    Row {
        route,
        req: r,
        ans: a,
    }
}

/// Every row, from `web/routes_core.py`, `routes_play.py` and
/// `routes_manage.py` of REF and the actions they call.
pub fn level1_fields() -> Vec<Row> {
    let mut out = vec![
        // routes_core.hello
        row(
            "GET /api/v1/hello",
            "",
            "product:s version:s api:i auth:s host:s client:o|n client.version:s
             client.sha256:s client.size:i lang:s|n access_requests:b",
        ),
        // routes_play.pair, auth.redeem
        row("POST /api/v1/auth/pair", "code:s device:s", "token:s"),
        // routes_play.access_request, auth.request_access
        row(
            "POST /api/v1/auth/request",
            "device:s",
            "id:s poll:s check:i",
        ),
        // routes_play.access_poll, auth.poll_access
        row(
            "POST /api/v1/auth/request/poll",
            "id:s poll:s cookie:b|n",
            "state:s token:s|n",
        ),
        // routes_play.access_cancel
        row("POST /api/v1/auth/request/cancel", "id:s poll:s", ""),
        // routes_play.invite, auth.create_invite
        row(
            "POST /api/v1/auth/invite",
            "link:b|n",
            "code:s url:s urls:ls expires:f device:s|n",
        ),
        // routes_play.devices, auth.devices
        row(
            "GET /api/v1/auth/devices",
            "",
            "devices:lo devices.id:s devices.name:s devices.created:i current:s",
        ),
        // routes_play.access_requests, auth.pending_requests
        row(
            "GET /api/v1/auth/requests",
            "",
            "enabled:b requests:lo requests.id:s requests.name:s requests.address:s
             requests.created:i requests.check:i",
        ),
        // routes_play.job, jobs.Job.to_dict
        row(
            "GET /api/v1/jobs/{id}",
            "",
            "id:s lane:s kind:s sandbox:s state:s progress:o|n progress.@PROGRESS log:ls
             result:o|l|s|b|n blockers:lo blockers.@BLOCKER error:s code:s extra:o
             extra.@EXTRA started:f finished:f|n",
        ),
        // routes_play.state, play.state, monitor.Snapshot
        row(
            "GET /api/v1/state",
            "",
            "session:o session.running:b session.sandbox:s|n session.backend:s|n
             session.since:i|n session.surface:s|n session.game:o|n session.game.app_id:i
             session.game.name:s session.perf:o|n session.perf.samples:i
             session.perf.fps:f|n session.gpu:o|n session.gpu.name:s
             session.gpu.util_pct:i|n session.gpu.mem_used_mb:i|n
             session.gpu.mem_total_mb:i|n session.gpu.encoder_sessions:i|n
             session.host:o|n session.host.cpu_pct:f|n session.host.mem_used_mb:i|n
             session.host.mem_total_mb:i|n session.desktop_steam:b
             session.desktop_games:ls session.login:b session.logged_in:b
             session.first_frame:b|n session.launch:o|n session.launch.app:s
             session.launch.state:s session.launch.since:i session.launch.name:s|n
             sandboxes:lo sandboxes.name:s sandboxes.backend:s sandboxes.steam:b
             sandboxes.surface:s sandboxes.resolution:s sandboxes.dynamic_resolution:b
             sandboxes.mo2_window:b sandboxes.state:s sandboxes.blockers:lo
             sandboxes.blockers.@BLOCKER jobs:lo jobs.@JOB_ROW config_rev:s
             conversion_unsaved:b encoder:s",
        ),
        // routes_play.session_check, play.start_check
        row(
            "POST /api/v1/session/check",
            "@START",
            "blockers:lo blockers.@BLOCKER",
        ),
        // routes_play.session_start, play.start (job result play._result)
        row(
            "POST /api/v1/session/start",
            "@START",
            "job:s running:b sandbox:s backend:s",
        ),
        // routes_play.session_stop, play.stop (job result a bare boolean)
        row("POST /api/v1/session/stop", "sandbox:s", "job:s"),
        // routes_play.session_login, play.login (job result play._result)
        row(
            "POST /api/v1/session/login",
            "@START",
            "job:s running:b sandbox:s backend:s",
        ),
        // routes_play.session_finish_login, play.finish_login (job result
        // play._result)
        row(
            "POST /api/v1/session/finish-login",
            "@START",
            "job:s running:b sandbox:s backend:s",
        ),
        // routes_play.session_connect, pairing.connect_info
        row(
            "GET /api/v1/session/connect",
            "sandbox:s",
            "name:s addresses:ls port:i app:s backend:s web_port:i|n",
        ),
        // routes_play.session_preview (answer image/png)
        row("GET /api/v1/session/preview.png", "sandbox:s", ""),
        // routes_play.sandbox_list, sandboxes.list_sandboxes
        row(
            "GET /api/v1/sandboxes",
            "",
            "[].@SANDBOX [].home_dir:s [].login:s [].paired:ls [].running:b",
        ),
        // routes_play.sandbox_create, sandboxes.save_sandbox
        row(
            "POST /api/v1/sandboxes",
            "name:s backend:s|n resolution:s|n steam:b|n",
            "@SANDBOX",
        ),
        // routes_play.sandbox_patch, tune.update_sandbox or sandboxes.save_sandbox
        row(
            "PATCH /api/v1/sandboxes/{name}",
            "@SANDBOX_PATCH",
            "@SANDBOX",
        ),
        // routes_play.session_pairings, play.pairings
        row(
            "GET /api/v1/session/pairings",
            "sandbox:s",
            "[].id:s [].name:s [].address:s",
        ),
        // routes_play.session_pair, play.pair
        row(
            "POST /api/v1/session/pair",
            "sandbox:s pin:s name:s|n pairing_id:s|n client_id:s|n",
            "paired:b",
        ),
        // routes_play.logs, logs.logs
        row(
            "GET /api/v1/logs",
            "cursor:s|n limit:i|n",
            "lines:lo lines.t:s lines.msg:s cursor:s",
        ),
    ];
    out.extend(super::level1_fields_manage::rows());
    out.extend(super::level1_fields_games::rows());
    out
}
