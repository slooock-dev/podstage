"""Auth routes, the job poll and the play routes.

Auth and jobs are group ``core``: they name no action, so the play/manage
parity rules do not apply. A token leaves the server only in the pairing
answer's body and its ``Set-Cookie``, and in an allowed access request's
poll: in its body, or for a browser poll (``cookie: true``) in its
``Set-Cookie`` only; no response here carries a ``Location``.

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
from . import auth, service
from .router import (
    HttpError,
    Request,
    Response,
    Route,
    host_port,
    json_response,
    split_host,
)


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


def _base_urls(req: Request) -> list[str]:
    """Every base URL devices may reach this host on (``service.base_urls``);
    the address the request used when the config is unreadable."""
    try:
        return service.base_urls(app_config().web)
    except config.ConfigInvalid:
        return [f"http://{host_port(req)}"]


def _device_url(req: Request, bases: list[str]) -> str:
    """The base URL for another device: the address the browser used, which
    reaches this host by definition, unless that is loopback (Manage opened
    as ``localhost`` on the host), then the first of ``bases``. That one can
    be a container bridge: ``urls`` lists the others."""
    host, _ = split_host(req.headers.get("Host", ""))
    if host in ("localhost", "::1") or host.startswith("127."):
        return bases[0]
    return f"http://{host_port(req)}"


def invite(req: Request) -> Response:
    """A new invite; ``{"link": true}`` makes it a link invite for the
    calling device, whose id comes from its token, never from the body.
    ``url`` for the new device (:func:`_device_url`), ``urls`` one per
    base URL."""
    link = req.json().get("link") is True
    me = _device(req)
    inv = auth.create_invite(link=me["id"] if link else "")
    path = f"/i/{inv['code']}"
    bases = _base_urls(req)
    body = {"code": inv["code"], "url": _device_url(req, bases) + path,
            "urls": [b + path for b in bases], "expires": inv["expires"]}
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


# -- access requests -------------------------------------------------------------

def access_request(req: Request) -> Response:
    """Open: a device without a code asks for access. The address shown to
    the host is the socket's (``Request.peer``), the rate limit counts per
    address. 403 ``requests_off`` when ``[web] access_requests`` is off,
    500 ``config_invalid`` when the config is unreadable."""
    if not app_config().web.access_requests:
        raise HttpError(403, "requests_off", "access requests are switched off on the host")
    device = req.json().get("device")
    if not isinstance(device, str):
        raise auth.AuthError("bad_device", "device name must be text")
    return json_response(auth.request_access(device, req.peer))


def access_poll(req: Request) -> Response:
    """Open: the answer for the holder of the poll secret; the token leaves
    once, in this body. With ``"cookie": true`` (a browser) it leaves in the
    HttpOnly ``Set-Cookie`` instead and the body is ``{"state": "allowed"}``:
    page script never sees it. Works with access requests switched off: a
    request already allowed was answered by the host."""
    data = req.json()
    req_id, poll = data.get("id"), data.get("poll")
    if not isinstance(req_id, str) or not isinstance(poll, str):
        return json_response({"state": "unknown"})
    answer = auth.poll_access(req_id, poll)
    if data.get("cookie") is not True or "token" not in answer:
        return json_response(answer)
    resp = json_response({"state": answer["state"]})
    resp.headers.append(("Set-Cookie", auth.cookie_header(answer["token"])))
    return resp


def access_cancel(req: Request) -> Response:
    """Open: the requester withdraws its request, proven by the poll
    secret. Answers ``{}`` whether or not anything was removed: no oracle
    for ids or secrets."""
    data = req.json()
    req_id, poll = data.get("id"), data.get("poll")
    if isinstance(req_id, str) and isinstance(poll, str):
        auth.cancel_request(req_id, poll)
    return json_response({})


def access_requests(_req: Request) -> Response:
    """Pending requests and ``enabled`` (``[web] access_requests``). Off,
    the list is empty: a request filed before the switch is not offered
    and expires on the host; ``podstage web requests`` still lists it."""
    on = app_config().web.access_requests
    return json_response({"enabled": on, "requests": auth.pending_requests() if on else []})


def allow_access(req: Request) -> Response:
    """403 ``requests_off`` while ``[web] access_requests`` is off: the
    switch is final for requests filed before it."""
    if not app_config().web.access_requests:
        raise HttpError(403, "requests_off", "access requests are switched off on the host")
    if not auth.allow_request(req.params["id"]):
        raise HttpError(404, "not_found", "no pending request with this id")
    return json_response({})


def deny_access(req: Request) -> Response:
    if not auth.deny_request(req.params["id"]):
        raise HttpError(404, "not_found", "no pending request with this id")
    return json_response({})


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
            "leave_out_taken_over", "always_close_desktop_steam")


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


def session_finish_login(req: Request) -> Response:
    """The refusals (``not_login_session``, ``no_login``) and the start gates
    answer before the job, as for session/start."""
    sr = _start_request(req.json())
    _session_lane_free(req)
    blockers = play.finish_login_check(sr)
    if blockers:
        raise Blocked(blockers)
    return _submit(req, "finish_login", lambda _ctx: play.finish_login(sr), sr.sandbox)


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
    Route("POST", "/api/v1/auth/request", access_request, auth=False, group="core"),
    Route("POST", "/api/v1/auth/request/poll", access_poll, auth=False, group="core"),
    Route("POST", "/api/v1/auth/request/cancel", access_cancel, auth=False, group="core"),
    Route("GET", "/api/v1/auth/requests", access_requests, group="core"),
    Route("POST", "/api/v1/auth/requests/{id}/allow", allow_access, group="core"),
    Route("POST", "/api/v1/auth/requests/{id}/deny", deny_access, group="core"),
    Route("GET", "/api/v1/jobs/{id}", job, group="core"),
    _play("GET", "/api/v1/state", state, "play.state"),
    _play("POST", "/api/v1/session/check", session_check, "play.start_check"),
    _play("POST", "/api/v1/session/start", session_start, "play.start"),
    _play("POST", "/api/v1/session/login", session_login, "play.login"),
    _play("POST", "/api/v1/session/finish-login", session_finish_login, "play.finish_login"),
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
