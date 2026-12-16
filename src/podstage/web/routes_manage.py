"""Manage routes: what the desktop window controls beyond playing.

Each route names the action it calls; ``tests/test_web_parity.py`` holds
those names equal to ``actions.PUBLIC``. Actions are called through their
module, never bound at import, so a test's monkeypatch reaches them.

Delete, clear overlay, size measurement, image build and prune, a doctor
fix, Fix all and the sandbox move run as ``maintenance`` jobs, the doctor as a
``checks`` job; uninstall runs in a transient unit (:func:`uninstall`). Their refusals (unknown sandbox, a session that may
use it) answer before a job is submitted; the action checks again inside
the job.

The service never runs a root step: a root fix and an uninstall answer
with the commands for the user. Nothing here rewrites or restarts the
service's own unit (``web.enabled``, the ``podstage web enable`` fix,
:func:`service.ensure_default`): that ends the page that asks.

Games: the folder scan, the save folder search and the takeover preview walk
host folders and run as ``checks`` jobs; the takeover itself is a game save
and answers like one (409 ``confirm_needed``). A game PATCH or POST body holds the entry's fields plus
``confirm``, the codes answered (409 ``confirm_needed`` names the open
ones). Artwork is served only for a file the game's config references.
An upload is the raw picture (``image/png``/``image/jpeg``) on its own route
with the artwork cap; every other route keeps the 1 MiB JSON cap, which
bounds an own copy edited as text (``games.OWN_TEXT_MAX``).

The visible host login is a ``session`` job for as long as its Steam stays
open: it spawns Steam on the host's screen, so it is refused without a
display, and a running desktop Steam is closed only on
``confirm_desktop_steam``.
"""

import os
import stat
import subprocess
import threading
from collections.abc import Callable

from ..core import backends
from ..core import doctor as _doctor
from ..core.actions import (
    ActionError,
    Blocked,
    FieldErrors,
    NotFound,
    app_config,
    games,
    play,
    sandboxes,
    setup,
    takeover,
)
from ..core.jobs import JobContext, LaneBusy
from . import service
from .router import HttpError, Request, Response, Route, json_response, split_host

# The uninstall starts this long after its answer: the answer, with the
# root commands, must reach the page before the removal stops the web unit
# and deletes the device store.
UNINSTALL_DELAY_S = 5
UNINSTALL_UNIT = "podstage-uninstall"


def web_credentials(req: Request) -> Response:
    """The sunshine web UI login. POST, so the password is never the answer
    to a GET a browser or proxy might keep (every ``/api/`` answer is
    ``no-store`` as well). The URL names the host the request reached: the
    Host guard has checked it against this host's names."""
    host, _ = split_host(req.headers.get("Host", ""))
    return json_response(play.web_credentials(req.params["name"], host=host))


def _maintenance(req: Request, kind: str, fn: Callable[[JobContext], object],
                 sandbox: str = "", lane: str = "maintenance") -> Response:
    try:
        submitted = req.app.jobs.submit(lane, kind, fn, sandbox=sandbox)
    except LaneBusy as exc:
        raise HttpError(409, "busy", str(exc), job=exc.job.id) from None
    return json_response({"job": submitted.id}, 202)


def _existing(req: Request) -> str:
    name = req.params["name"]
    if app_config().get(name) is None:
        raise NotFound(detail=f"no sandbox '{name}'")
    return name


def sandbox_delete(req: Request) -> Response:
    """The web service never runs a root step: a deletion that needs root
    fails its job with the command to run, and keeps the sandbox."""
    delete_data = req.json().get("delete_data", False)
    name = req.params["name"]
    sandboxes.check_delete(name, delete_data)
    return _maintenance(req, "delete", lambda _ctx: sandboxes.delete_sandbox(
        name, delete_data, root_ok=False), name)


def sandbox_clear_overlay(req: Request) -> Response:
    req.json()
    name = _existing(req)
    sandboxes.ensure_stopped(name)
    sandboxes.ensure_sandbox_steam_closed(name)
    return _maintenance(req, "clear_overlay", lambda _ctx: sandboxes.clear_overlay(name), name)


def sandbox_sizes(req: Request) -> Response:
    name = _existing(req)
    return _maintenance(req, "sizes", lambda _ctx: sandboxes.sizes(name), name)


def steam_library(_req: Request) -> Response:
    return json_response(sandboxes.steam_library())


def _spawn_steam(launch: dict) -> int:
    """Run the host-login Steam until it exits; its exit code. Its output
    stays out of the service's journal: Steam logs into the sandbox HOME.
    The Steam runs in the web unit's cgroup: stopping or restarting the unit
    kills it without a shutdown and ``host_login_finish`` does not run (the
    next session start provisions)."""
    return subprocess.run(launch["argv"], env=launch["env"], stdin=subprocess.DEVNULL,
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                          check=False).returncode


def sandbox_host_login(req: Request) -> Response:
    """``{confirm_desktop_steam, always_close_desktop_steam}``. The gates
    answer before the job; the job checks them again, spawns Steam and
    provisions after it exits."""
    data = req.json()
    answers = {k: data.get(k, False)
               for k in ("confirm_desktop_steam", "always_close_desktop_steam")}
    errors = {k: "must be true or false" for k, v in answers.items() if not isinstance(v, bool)}
    if errors:
        raise FieldErrors(errors)
    name = _existing(req)
    if not sandboxes.host_display():
        raise ActionError("no_display", "the web service has no X11 display (DISPLAY "
                          "with its socket) to open Steam on; use the streamed login", 409)
    _no_session_job(req, "busy")
    blockers = sandboxes.host_login_check(name, remote=True, **answers)
    if blockers:
        raise Blocked(blockers)

    def run(_ctx: JobContext) -> dict:
        launch = sandboxes.host_login_prepare(name, remote=True, **answers)
        rc = _spawn_steam(launch)
        sandboxes.host_login_finish(name)
        return {"rc": rc}

    return _maintenance(req, "host_login", run, name, lane="session")


# -- setup ---------------------------------------------------------------------

def doctor(req: Request) -> Response:
    return _maintenance(req, "doctor", lambda _ctx: setup.doctor(), lane="checks")


def setup_plan(req: Request) -> Response:
    return _maintenance(req, "setup_plan", lambda _ctx: setup.setup_plan(ensure_web=False),
                        lane="checks")


def _check(data: dict) -> str:
    check = data.get("check")
    if not isinstance(check, str) or not check:
        raise FieldErrors({"check": "required"})
    return check


def doctor_fix(req: Request) -> Response:
    """A root fix answers 200 with its commands and runs nothing; any other
    fix runs as a job. Which one it is takes a doctor run in the request:
    the fix comes from the host's own checks, never from the body. With
    ``"show": true`` nothing runs: a check that no longer has a root fix
    answers ``{"commands": [], "needs_root": false, "fix": ...}``. The
    ``podstage web enable`` fix rewrites and restarts this service's unit:
    refused with 409 ``own_unit``."""
    data = req.json()
    check = _check(data)
    show = data.get("show", False)
    if not isinstance(show, bool):
        raise FieldErrors({"show": "must be true or false"})
    plan = setup.fix_plan(check)
    if plan["root"]:
        return json_response({"commands": plan["commands"], "needs_root": True})
    if show:
        return json_response({"commands": [], "needs_root": False, "fix": plan["fix"]})
    if plan["fix"] == _doctor.WEB_ENABLE_FIX:
        raise ActionError("own_unit", "the web service does not rewrite its own unit: "
                          "run podstage web enable on the host", 409)
    if plan["fix"] == _doctor.DESKTOP_ENTRIES_FIX:
        raise ActionError("own_unit", "the web service has no desktop launcher: "
                          "run podstage desktop refresh on the host", 409)
    return _maintenance(req, "fix", lambda _ctx: setup.run_fix(check))


def doctor_fix_all(req: Request) -> Response:
    """Fix all as a ``maintenance`` job (kind ``fix_all``): the fixes that
    need no root run on the host, nothing root runs. The web enable and
    the desktop entry refresh are skipped (``own_unit`` on their own). The
    job's result::

        {"done": [check, ...],                   # fixed
         "failed": {check: output, ...},         # ran and failed
         "skipped": {check: reason, ...},        # image, stale, mixed, host-only
         "root": [{"checks": [check, ...],       # one item per root step,
                   "commands": [line, ...]}]}    # its sudo lines to copy
    """
    req.json()

    def run(_ctx: JobContext) -> dict:
        res = setup.fix_all(None, remote=True)
        return {k: res[k] for k in ("done", "failed", "skipped", "root")}

    return _maintenance(req, "fix_all", run)


def doctor_applied(req: Request) -> Response:
    setup.mark_applied(_check(req.json()))
    return json_response({})


def settings_get(_req: Request) -> Response:
    return json_response(setup.settings())


def settings_patch(req: Request) -> Response:
    """``bind``/``port`` apply after a restart of the unit (``restart`` in
    the answer)."""
    data = req.json()
    web = data.get("web")
    if isinstance(web, dict) and "enabled" in web:
        raise FieldErrors({"web.enabled": "switched in the desktop app or with "
                                          "podstage web enable / disable"})
    return json_response(setup.update_settings(data))


def image_build(req: Request) -> Response:
    backend = req.json().get("backend", "")
    if not isinstance(backend, str) or backend not in backends.BACKENDS:
        raise FieldErrors({"backend": "one of " + ", ".join(backends.names())})
    return _maintenance(req, "build", lambda ctx: setup.build_image(
        backend, lambda step: ctx.progress(**step)))


def image_prune(req: Request) -> Response:
    req.json()
    setup.ensure_no_session()
    return _maintenance(req, "prune", lambda _ctx: setup.prune_images())


def _no_session_job(req: Request, code: str = "session_running") -> None:
    """409 ``code`` naming the running session-lane job (start, stop, host
    login)."""
    for j in req.app.jobs.active():
        if j.lane == "session":
            raise HttpError(409, code, f"job {j.id} ({j.kind}) is running", job=j.id)


def home_root(req: Request) -> Response:
    """Refused while a session job runs, not only while a session runs: a
    start between the check and the move would mount a HOME that moves."""
    path = req.json().get("path")
    if not isinstance(path, str) or not path.strip():
        raise FieldErrors({"path": "required"})
    _no_session_job(req)
    setup.ensure_no_session()
    return _maintenance(req, "home_root", lambda _ctx: setup.move_home_root(path))


def update_check(_req: Request) -> Response:
    return json_response(setup.check_update())


def uninstall_inventory(_req: Request) -> Response:
    return json_response(setup.uninstall_inventory())


_uninstall_lock = threading.Lock()


def uninstall(req: Request) -> Response:
    """Answers with the root commands and schedules ``podstage uninstall``
    as a transient unit :data:`UNINSTALL_DELAY_S` seconds later; nothing is
    removed in this process. The removal deletes the device store this page
    signs in with, and from the web unit it stops the unit first: the page
    keeps what this answer holds, there is nothing to poll. The unit runs
    the CLI, which calls :func:`setup.uninstall`. Sandboxes are
    deleted only with ``"sandboxes": true``. A second request answers 409
    ``uninstall_scheduled``."""
    data = req.json()
    sandboxes_too, shared = data.get("sandboxes", False), data.get("shared", False)
    errors = {k: "must be true or false" for k, v in
              (("sandboxes", sandboxes_too), ("shared", shared)) if not isinstance(v, bool)}
    if errors:
        raise FieldErrors(errors)
    with _uninstall_lock:
        if req.app.uninstall_scheduled:
            raise ActionError("uninstall_scheduled",
                              f"already scheduled, its log: journalctl --user -u {UNINSTALL_UNIT}",
                              409)
        for j in req.app.jobs.active():
            if j.lane == "maintenance":
                raise HttpError(409, "busy", f"job {j.id} ({j.kind}) is running", job=j.id)
        steps = setup.uninstall_steps(shared)
        args = ["--yes"] + ([] if sandboxes_too else ["--keep-sandboxes"]) + (
            ["--all"] if shared else [])
        try:
            service.run_detached("uninstall", args, UNINSTALL_UNIT, UNINSTALL_DELAY_S)
        except RuntimeError as exc:
            raise ActionError("handoff_failed", f"{exc}; nothing was removed", 500) from None
        req.app.uninstall_scheduled = True
    return json_response({"commands": steps, "needs_root": bool(steps),
                          "unit": UNINSTALL_UNIT, "delay_s": UNINSTALL_DELAY_S})


def web_status(_req: Request) -> Response:
    return json_response(setup.web_status())


# -- games ---------------------------------------------------------------------

def _game_body(req: Request) -> tuple[dict, list]:
    data = req.json()
    return data, data.pop("confirm", [])


def games_list(req: Request) -> Response:
    return json_response(games.list_games(req.params["name"]))


def game_add(req: Request) -> Response:
    data, confirm = _game_body(req)
    return json_response(games.add_game(req.params["name"], data, confirm), 201)


def game_patch(req: Request) -> Response:
    data, confirm = _game_body(req)
    return json_response(games.save_game(req.params["name"], data, req.params["id"],
                                         confirm))


def game_delete(req: Request) -> Response:
    req.json()
    return json_response(games.delete_game(req.params["name"], req.params["id"]))


def games_copy(req: Request) -> Response:
    data = req.json()
    return json_response(games.copy_games(req.params["name"], data.get("ids", []),
                                          data.get("to", "")))


def games_scan(req: Request) -> Response:
    """The folders are checked before the job: a refused one answers 403
    and starts nothing."""
    data = req.json()
    dirs, sandbox = data.get("dirs"), data.get("sandbox", "")
    if not isinstance(dirs, list) or not all(isinstance(d, str) for d in dirs):
        raise FieldErrors({"dirs": "must be a list of folders"})
    if not isinstance(sandbox, str):
        raise FieldErrors({"sandbox": "must be a sandbox name"})
    if sandbox and app_config().get(sandbox) is None:
        raise NotFound(detail=f"no sandbox '{sandbox}'")
    roots = games.fs_roots()
    for d in dirs:
        games.checked_path(d, roots, "dirs")
    return _maintenance(req, "scan", lambda _ctx: games.scan(dirs, sandbox), sandbox,
                        lane="checks")


def game_saves(req: Request) -> Response:
    return json_response(games.saves(req.params["name"], req.params["id"]))


def game_save_command(req: Request) -> Response:
    """``{action, arg}``; runs a ``podman exec`` in a running session."""
    data = req.json()
    message = games.save_command(req.params["name"], req.params["id"],
                                 data.get("action", ""), data.get("arg", ""))
    return json_response({"message": message})


def game_save_candidates(req: Request) -> Response:
    """``{prefix}``: "" the game's own prefix, else a host prefix folder."""
    name, game_id = req.params["name"], req.params["id"]
    prefix = req.json().get("prefix", "")
    if not isinstance(prefix, str):
        raise FieldErrors({"prefix": "must be a path"})
    sc = app_config().get(name)
    if sc is None or sc.game(game_id) is None:
        raise NotFound(detail=f"no game '{game_id}' in '{name}'")
    if prefix:
        games.checked_path(prefix, games.fs_roots(), "prefix")
    return _maintenance(req, "save_candidates",
                        lambda _ctx: games.save_candidates(name, game_id, prefix),
                        name, lane="checks")


def game_own_add(req: Request) -> Response:
    """``{id, game, path}``: ``game`` the editor's fields, ``id`` the
    stored game they edit (absent or "" for a new one)."""
    data = req.json()
    game_id = data.get("id", "")
    if not isinstance(game_id, str):
        raise FieldErrors({"id": "must be a game id"})
    return json_response(games.own_add(req.params["name"], data.get("game", {}),
                                       data.get("path", ""), game_id or None))


def game_own_reset(req: Request) -> Response:
    return json_response(games.own_reset(req.params["name"], req.params["id"],
                                         req.json().get("path", "")))


def game_own_file(req: Request) -> Response:
    return json_response(games.own_read(req.params["name"], req.params["id"],
                                        req.query.get("path", "")))


def game_own_file_write(req: Request) -> Response:
    data = req.json()
    text = data.get("text")
    newline = data.get("newline", "")
    if not isinstance(text, str):
        raise FieldErrors({"text": "must be a string"})
    if not isinstance(newline, str):
        raise FieldErrors({"newline": "must be a string"})
    return json_response(games.own_write(req.params["name"], req.params["id"],
                                         data.get("path", ""), text, newline))


def mo2_starts(req: Request) -> Response:
    return json_response(games.mo2_starts(req.params["name"], req.query.get("target", ""),
                                          req.query.get("args", "")))


def game_art_discard(req: Request) -> Response:
    req.json()
    return json_response(games.discard_art(req.params["name"], req.params["id"]))


def desktop_shortcuts(req: Request) -> Response:
    return json_response(takeover.desktop_shortcuts(
        req.params["name"], req.query.get("game", ""), req.query.get("target", "")))


def _appid(req: Request) -> int:
    raw = req.params["appid"]
    if not raw.isascii() or not raw.isdigit():
        raise FieldErrors({"appid": "must be the shortcut's app id"})
    return int(raw)


def takeover_preview(req: Request) -> Response:
    """``{game, name}``; the shortcut, sandbox and game are checked before
    the job (unknown answers 404, starts nothing)."""
    data = req.json()
    name, appid = req.params["name"], _appid(req)
    game_id, title = data.get("game", ""), data.get("name")
    if not isinstance(game_id, str):
        raise FieldErrors({"game": "must be a game id"})
    if title is not None and not isinstance(title, str):
        raise FieldErrors({"name": "must be a string"})
    listed = takeover.desktop_shortcuts(name, game_id)
    if not any(i["appid"] == appid for i in listed["items"]):
        raise NotFound(detail=f"no desktop shortcut {appid}")
    return _maintenance(req, "takeover_preview",
                        lambda _ctx: takeover.takeover_preview(name, appid, game_id, title),
                        name, lane="checks")


def takeover_apply(req: Request) -> Response:
    """``{game, name, confirm}``: 201 for a new game, 200 for a refill."""
    data = req.json()
    game_id = data.get("game", "")
    res = takeover.take_over(req.params["name"], _appid(req), game_id, data.get("name"),
                             data.get("confirm", []))
    return json_response(res, 200 if game_id else 201)


def fs_list(req: Request) -> Response:
    return json_response(games.fs_list(req.query.get("path", ""),
                                       req.query.get("kind", "dir")))


_IMAGE_TYPES = {".png": "image/png", ".jpg": "image/jpeg"}


def game_art(req: Request) -> Response:
    """The picture ``art[slot]`` names. Opened without following a link
    (a link planted after the check would serve anything the user can
    read) and non-blocking (a FIFO would hold the thread); served only as
    a regular file under :data:`games.ART_MAX` whose bytes are a PNG or
    JPEG."""
    path = games.art_path(req.params["name"], req.params["id"], req.params["slot"])
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
    except OSError:
        raise NotFound(detail="artwork unreadable") from None
    with os.fdopen(fd, "rb") as f:
        st = os.fstat(f.fileno())
        if not stat.S_ISREG(st.st_mode) or st.st_size > games.ART_MAX:
            raise NotFound(detail="artwork is no regular file or too large")
        etag = f'"{st.st_mtime_ns:x}-{st.st_size:x}"'
        headers = [("ETag", etag), ("Cache-Control", "private, no-cache")]
        kind = games.image_suffix(f.read(8))
        if not kind:
            raise NotFound(detail="artwork is no PNG or JPEG")
        if req.headers.get("If-None-Match") == etag:
            return Response(304, ctype=_IMAGE_TYPES[kind], headers=headers)
        f.seek(0)
        return Response(body=f.read(games.ART_MAX), ctype=_IMAGE_TYPES[kind],
                        headers=headers)


def game_art_store(req: Request) -> Response:
    """The picture as the raw body (``image/png`` or ``image/jpeg``; the
    magic bytes decide the type); answers ``{path}``, the staged upload for
    the editor's ``art[slot]``."""
    path = games.store_art(req.params["name"], req.params["id"], req.params["slot"],
                           req.body)
    return json_response({"path": path})


def _manage(method: str, pattern: str, handler: Callable[[Request], Response],
            action: str) -> Route:
    return Route(method, pattern, handler, action=action, group="manage")


ROUTES = [
    _manage("POST", "/api/v1/sandboxes/{name}/web-credentials", web_credentials,
            "play.web_credentials"),
    _manage("DELETE", "/api/v1/sandboxes/{name}", sandbox_delete, "sandboxes.delete"),
    _manage("POST", "/api/v1/sandboxes/{name}/clear-overlay", sandbox_clear_overlay,
            "sandboxes.clear_overlay"),
    _manage("GET", "/api/v1/sandboxes/{name}/sizes", sandbox_sizes, "sandboxes.sizes"),
    _manage("POST", "/api/v1/sandboxes/{name}/host-login", sandbox_host_login,
            "sandboxes.host_login_prepare"),
    _manage("GET", "/api/v1/steam/library", steam_library, "sandboxes.steam_library"),
    _manage("GET", "/api/v1/doctor", doctor, "setup.doctor"),
    _manage("GET", "/api/v1/setup/plan", setup_plan, "setup.setup_plan"),
    _manage("POST", "/api/v1/doctor/fix", doctor_fix, "setup.run_fix"),
    _manage("POST", "/api/v1/doctor/fix-all", doctor_fix_all, "setup.fix_all"),
    _manage("POST", "/api/v1/doctor/applied", doctor_applied, "setup.mark_applied"),
    _manage("GET", "/api/v1/settings", settings_get, "setup.settings"),
    _manage("PATCH", "/api/v1/settings", settings_patch, "setup.update_settings"),
    _manage("POST", "/api/v1/image/build", image_build, "setup.build_image"),
    _manage("POST", "/api/v1/image/prune", image_prune, "setup.prune_images"),
    _manage("POST", "/api/v1/settings/home-root", home_root, "setup.move_home_root"),
    # POST: the check asks GitHub, and a GET is reachable from a page on
    # another port of this host (cookies ignore ports, Origin is checked on
    # bodies only).
    _manage("POST", "/api/v1/update", update_check, "setup.check_update"),
    _manage("GET", "/api/v1/uninstall", uninstall_inventory, "setup.uninstall_inventory"),
    _manage("POST", "/api/v1/uninstall", uninstall, "setup.uninstall"),
    _manage("GET", "/api/v1/web/status", web_status, "setup.web_status"),
    _manage("GET", "/api/v1/sandboxes/{name}/games", games_list, "games.list"),
    _manage("POST", "/api/v1/sandboxes/{name}/games", game_add, "games.add"),
    _manage("PATCH", "/api/v1/sandboxes/{name}/games/{id}", game_patch, "games.save"),
    _manage("DELETE", "/api/v1/sandboxes/{name}/games/{id}", game_delete, "games.delete"),
    _manage("POST", "/api/v1/sandboxes/{name}/games/copy", games_copy, "games.copy"),
    _manage("POST", "/api/v1/games/scan", games_scan, "games.scan"),
    _manage("GET", "/api/v1/sandboxes/{name}/games/{id}/saves", game_saves, "games.saves"),
    _manage("POST", "/api/v1/sandboxes/{name}/games/{id}/saves", game_save_command,
            "games.save_command"),
    _manage("POST", "/api/v1/sandboxes/{name}/games/{id}/save-candidates",
            game_save_candidates, "games.save_candidates"),
    _manage("POST", "/api/v1/sandboxes/{name}/games/own-add", game_own_add, "games.own_add"),
    _manage("POST", "/api/v1/sandboxes/{name}/games/{id}/own-reset", game_own_reset,
            "games.own_reset"),
    _manage("GET", "/api/v1/sandboxes/{name}/games/{id}/own-file", game_own_file,
            "games.own_read"),
    _manage("POST", "/api/v1/sandboxes/{name}/games/{id}/own-file", game_own_file_write,
            "games.own_write"),
    _manage("GET", "/api/v1/sandboxes/{name}/mo2", mo2_starts, "games.mo2_starts"),
    _manage("DELETE", "/api/v1/sandboxes/{name}/games/{id}/art", game_art_discard,
            "games.discard_art"),
    _manage("GET", "/api/v1/sandboxes/{name}/desktop-shortcuts", desktop_shortcuts,
            "games.desktop_shortcuts"),
    _manage("POST", "/api/v1/sandboxes/{name}/desktop-shortcuts/{appid}/preview",
            takeover_preview, "games.takeover_preview"),
    _manage("POST", "/api/v1/sandboxes/{name}/desktop-shortcuts/{appid}/takeover",
            takeover_apply, "games.takeover"),
    _manage("GET", "/api/v1/fs", fs_list, "games.fs_list"),
    _manage("GET", "/api/v1/sandboxes/{name}/games/{id}/art/{slot}", game_art, "games.art"),
    Route("POST", "/api/v1/sandboxes/{name}/games/{id}/art/{slot}", game_art_store,
          action="games.store_art", group="manage", max_body=games.ART_UPLOAD_MAX,
          body_types=("image/png", "image/jpeg")),
]
