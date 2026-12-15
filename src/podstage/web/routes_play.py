"""Auth routes, the job poll and the play routes.

Auth and jobs are group ``core``: they name no action, so the play/manage
parity rules do not apply. A token leaves the server only in the pairing
answer's body and its ``Set-Cookie``; no response here carries a
``Location``.

Each play route names the action it calls; ``tests/test_web_parity.py``
holds those names equal to ``actions.PUBLIC``. Actions are called through
their module (``play.start``), never bound at import, so a test's
monkeypatch reaches them. Every start or login is asked as a remote caller:
closing the desktop Steam needs ``confirm_desktop_steam``; a desktop Steam
with the sandbox's account takes it or ``leave_out_taken_over``.
"""

import os
import stat
import threading
from collections.abc import Callable
from pathlib import Path

from .. import config
from ..core import monitor
from ..core.actions import (
    Blocked,
    FieldErrors,
    NotFound,
    StartRequest,
    app_config,
    play,
    sandboxes,
)
from ..core.jobs import JobContext, LaneBusy
from . import auth
from .router import HttpError, Request, Response, Route, host_port, json_response


def _device(req: Request) -> dict:
    if req.device is None:          # the server's auth step runs first
        raise HttpError(401, "unauthorized")
    return req.device


def pair(req: Request) -> Response:
    data = req.json()
    code, device = data.get("code"), data.get("device")
    if not isinstance(device, str):
        raise auth.AuthError("bad_device", "device name must be text")
    token = auth.redeem(code if isinstance(code, str) else "", device)
    resp = json_response({"token": token})
    resp.headers.append(("Set-Cookie", auth.cookie_header(token)))
    return resp


def invite(req: Request) -> Response:
    """A new invite; ``{"link": true}`` makes it a link invite for the
    calling device, whose id comes from its token, never from the body."""
    link = req.json().get("link") is True
    me = _device(req)
    inv = auth.create_invite(link=me["id"] if link else "")
    body = {"code": inv["code"], "url": f"http://{host_port(req)}/i/{inv['code']}",
            "expires": inv["expires"]}
    if link:
        body["device"] = me["name"]
    return json_response(body)


def devices(req: Request) -> Response:
    return json_response({"devices": auth.devices(), "current": _device(req)["id"]})


def delete_device(req: Request) -> Response:
    dev_id = req.params["id"]
    # By id only: revoke() also matches names, the route names an id.
    if not any(d["id"] == dev_id for d in auth.devices()) or not auth.revoke(dev_id):
        raise HttpError(404, "not_found")
    resp = json_response({})
    if dev_id == _device(req)["id"]:
        resp.headers.append(("Set-Cookie", auth.clear_cookie_header()))
    return resp


def logout(req: Request) -> Response:
    """Signs out the caller's token only: a client linked to the same
    device stays signed in."""
    _device(req)
    auth.sign_out(auth.token_from(req.headers))
    resp = json_response({})
    resp.headers.append(("Set-Cookie", auth.clear_cookie_header()))
    return resp


# -- jobs ----------------------------------------------------------------------

def job(req: Request) -> Response:
    found = req.app.jobs.get(req.params["id"])
    if found is None:
        raise HttpError(404, "not_found", "unknown or expired job")
    return json_response(found.to_dict())


def _session_lane_free(req: Request) -> None:
    """409 ``busy`` with the running job before any gate is probed: the
    session lock that job holds would otherwise come back as a ``busy``
    blocker without the job to follow."""
    for j in req.app.jobs.active():
        if j.lane == "session":
            raise HttpError(409, "busy", f"job {j.id} ({j.kind}) is running", job=j.id)


def _submit(req: Request, kind: str, fn: Callable[[JobContext], object],
            sandbox: str = "") -> Response:
    try:
        submitted = req.app.jobs.submit("session", kind, fn, sandbox=sandbox)
    except LaneBusy as exc:
        raise HttpError(409, "busy", str(exc), job=exc.job.id) from None
    return json_response({"job": submitted.id}, 202)


# -- play ------------------------------------------------------------------------

_ANSWERS = ("force", "close_sandbox_steam", "confirm_desktop_steam",
            "leave_out_taken_over")


def _sandbox_error(value: object) -> str:
    return "" if isinstance(value, str) and value else "required"


def _query_sandbox(req: Request) -> str:
    name = req.query.get("sandbox", "")
    if not name:
        raise FieldErrors({"sandbox": "required"})
    return name


def _body_sandbox(data: dict) -> str:
    name = data.get("sandbox")
    if err := _sandbox_error(name):
        raise FieldErrors({"sandbox": err})
    return str(name)


def _start_request(data: dict) -> StartRequest:
    """The request a start or login body describes. Other keys (``remote``,
    ``attach``, ``app``) are not taken from a client."""
    errors = {}
    if err := _sandbox_error(data.get("sandbox")):
        errors["sandbox"] = err
    resolution = data.get("resolution")
    if resolution is not None and (err := sandboxes.resolution_error(resolution, allow_ask=False)):
        errors["resolution"] = err
    answers = {k: data.get(k, False) for k in _ANSWERS}
    errors.update({k: "must be true or false" for k, v in answers.items()
                   if not isinstance(v, bool)})
    if errors:
        raise FieldErrors(errors)
    return StartRequest(str(data["sandbox"]), resolution=resolution or None,
                        remote=True, **answers)


def state(req: Request) -> Response:
    snap = req.app.sampler.get()
    body = _state_cache.get(snap, lambda: play.state(snap))
    jobs = []
    for j in req.app.jobs.active():
        d = j.to_dict()
        jobs.append({k: d[k] for k in ("id", "lane", "kind", "sandbox", "state", "progress",
                                       "started")})
    return json_response({**body, "jobs": jobs})


class _StateCache:
    """``play.state`` once per sampler snapshot and config revision. It probes
    every sandbox's gates (pgrep, podman image exists, /proc), so per poll it
    would run several processes for each viewer. Held while computing:
    viewers arriving together share one result."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._snap: monitor.Snapshot | None = None
        self._rev = ""
        self._body: dict = {}

    def get(self, snap: monitor.Snapshot, compute: Callable[[], dict]) -> dict:
        rev = config.revision()
        with self._lock:
            if self._snap is not snap or self._rev != rev:
                self._body = compute()
                self._snap, self._rev = snap, rev
            return self._body


_state_cache = _StateCache()


def session_check(req: Request) -> Response:
    blockers = play.start_check(_start_request(req.json()))
    return json_response({"blockers": [b.to_dict() for b in blockers]})


def session_start(req: Request) -> Response:
    sr = _start_request(req.json())
    _session_lane_free(req)
    blockers = play.start_check(sr)
    if blockers:
        raise Blocked(blockers)
    return _submit(req, "start", lambda _ctx: play.start(sr), sr.sandbox)


def session_login(req: Request) -> Response:
    sr = _start_request(req.json())
    _session_lane_free(req)
    blockers = play.login_check(sr)
    if blockers:
        raise Blocked(blockers)
    return _submit(req, "login", lambda _ctx: play.login(sr), sr.sandbox)


def session_stop(req: Request) -> Response:
    name = _body_sandbox(req.json())
    if app_config().get(name) is None:
        raise NotFound(detail=f"no sandbox '{name}'")
    return _submit(req, "stop", lambda _ctx: play.stop(name), name)


def session_connect(req: Request) -> Response:
    return json_response(play.connect_info(_query_sandbox(req)))


def session_pairings(req: Request) -> Response:
    return json_response(play.pairings(_query_sandbox(req)))


def session_pair(req: Request) -> Response:
    data = req.json()
    paired = play.pair(_body_sandbox(data), data.get("pin", ""), name=data.get("name", ""),
                       pairing_id=data.get("pairing_id", ""),
                       client_id=data.get("client_id", ""), timeout=play.PAIR_CONFIRM_S)
    return json_response({"paired": paired})


def gamepad_reconnect(req: Request) -> Response:
    req.json()
    return _submit(req, "gamepad_reconnect", lambda _ctx: play.gamepad_reconnect())


THUMB_MAX = 8 << 20


def _open_thumb(path: Path) -> int:
    """fd of the frame at ``<home>/.cache/podstage/thumb.png``. The three
    components under the sandbox HOME are written from inside the
    container, so none of them is followed as a symlink: a planted link
    would serve any file the host user can read. O_NONBLOCK keeps a planted
    FIFO from holding the request thread."""
    *dirs, leaf = path.parts[-3:]
    fd = os.open(path.parents[2], os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC)
    try:
        for part in dirs:
            nxt = os.open(part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC,
                          dir_fd=fd)
            os.close(fd)
            fd = nxt
        return os.open(leaf, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC,
                       dir_fd=fd)
    finally:
        os.close(fd)


def _read_all(fd: int, size: int) -> bytes:
    chunks, left = [], size
    while left > 0:
        chunk = os.read(fd, left)
        if not chunk:
            break
        chunks.append(chunk)
        left -= len(chunk)
    return b"".join(chunks)


def session_preview(req: Request) -> Response:
    """The selected sandbox's preview frame and nothing else under its HOME.
    The sampler gates first: the state file :func:`play.preview` reads still
    names a sandbox whose container died without a stop."""
    name = _query_sandbox(req)
    snap = req.app.sampler.get()
    if not (snap.running and snap.client_profile == name):
        raise HttpError(404, "no_preview", "stopped")
    found = play.preview(name)
    if found.path is None or found.stale:
        raise HttpError(404, "no_preview", found.reason)
    try:
        fd = _open_thumb(found.path)
    except OSError:
        raise HttpError(404, "no_preview", "waiting") from None
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode) or st.st_size > THUMB_MAX:
            raise HttpError(404, "no_preview", "waiting")
        etag = f'"{st.st_mtime_ns:x}-{st.st_size:x}"'
        headers = [("ETag", etag), ("Cache-Control", "private, no-cache")]
        if req.headers.get("If-None-Match") == etag:
            return Response(304, ctype="image/png", headers=headers)
        return Response(body=_read_all(fd, st.st_size), ctype="image/png", headers=headers)
    finally:
        os.close(fd)


def sandbox_list(req: Request) -> Response:
    return json_response(sandboxes.list_sandboxes(snap=req.app.sampler.get()))


# A new sandbox from the web takes these; ports, mounts and library access
# are changed through PATCH, under the rules the desktop app applies.
_CREATE_FIELDS = ("name", "backend", "resolution")


def sandbox_create(req: Request) -> Response:
    data = req.json()
    extra = {k: "set through PATCH" for k in data if k not in _CREATE_FIELDS}
    if extra:
        raise FieldErrors(extra)
    return json_response(sandboxes.save_sandbox(data), 201)


def sandbox_patch(req: Request) -> Response:
    """Session page fields go to ``play.update_sandbox``; a body naming any
    other field (the editor's: name, ports, mounts, games) is a profile
    save, under ``save_sandbox``'s rules, rename included."""
    data = req.json()
    if data.keys() <= play.PATCHABLE:
        return json_response(play.update_sandbox(req.params["name"], data))
    return json_response(sandboxes.save_sandbox(data, original=req.params["name"]))


def sandbox_quality(req: Request) -> Response:
    return json_response(play.apply_quality(req.params["name"], req.json().get("changes", {})))


def logs(req: Request) -> Response:
    limit = req.query.get("limit", "200")
    if not (limit.isascii() and limit.isdigit()):
        raise FieldErrors({"limit": "must be an integer"})
    return json_response(play.logs(cursor=req.query.get("cursor", ""), limit=int(limit)))


def _play(method: str, pattern: str, handler: Callable[[Request], Response],
          action: str) -> Route:
    return Route(method, pattern, handler, action=action, group="play")


ROUTES = [
    Route("POST", "/api/v1/auth/pair", pair, auth=False, group="core"),
    Route("POST", "/api/v1/auth/invite", invite, group="core"),
    Route("GET", "/api/v1/auth/devices", devices, group="core"),
    Route("DELETE", "/api/v1/auth/devices/{id}", delete_device, group="core"),
    Route("POST", "/api/v1/auth/logout", logout, group="core"),
    Route("GET", "/api/v1/jobs/{id}", job, group="core"),
    _play("GET", "/api/v1/state", state, "play.state"),
    _play("POST", "/api/v1/session/check", session_check, "play.start_check"),
    _play("POST", "/api/v1/session/start", session_start, "play.start"),
    _play("POST", "/api/v1/session/login", session_login, "play.login"),
    _play("POST", "/api/v1/session/stop", session_stop, "play.stop"),
    _play("GET", "/api/v1/session/connect", session_connect, "play.connect_info"),
    _play("GET", "/api/v1/session/pairings", session_pairings, "play.pairings"),
    _play("POST", "/api/v1/session/pair", session_pair, "play.pair"),
    _play("GET", "/api/v1/session/preview.png", session_preview, "play.preview"),
    _play("POST", "/api/v1/session/gamepad-reconnect", gamepad_reconnect,
          "play.gamepad_reconnect"),
    _play("GET", "/api/v1/sandboxes", sandbox_list, "sandboxes.list"),
    _play("POST", "/api/v1/sandboxes", sandbox_create, "sandboxes.save"),
    _play("PATCH", "/api/v1/sandboxes/{name}", sandbox_patch, "play.update_sandbox"),
    _play("POST", "/api/v1/sandboxes/{name}/quality", sandbox_quality, "play.apply_quality"),
    _play("GET", "/api/v1/logs", logs, "play.logs"),
]
