"""Everything a player does: start, stop, pair, watch, tune.

``start_check`` is the one place that decides whether a start may run; it
reports every gate as a :class:`Blocker` and front ends answer the
overridable ones through fields of the :class:`StartRequest`.
``Session.start`` keeps its own raises as the last line of defence.

Writes go through :func:`config.update` and never touch a passed ``cfg``: a
desktop page whose config was changed in memory stops adopting foreign
writes, so it reloads after the action instead.
"""

import json
import re
import subprocess
import time
import unicodedata
from collections.abc import Callable, Sequence
from dataclasses import asdict, dataclass, replace
from datetime import datetime
from pathlib import Path
from typing import Any

from ... import config
from .. import (
    backends,
    games,
    locks,
    monitor,
    moonshine_api,
    runtime,
    sandbox,
    sunshine_api,
    takeover,
)
from ..session import (
    DESKTOP_STEAM_CLOSE_FAILED,
    DESKTOP_STEAM_LOGIN_REFUSAL,
    DESKTOP_STEAM_REFUSAL,
    DesktopSteamError,
    HostLockError,
    Session,
)
from . import app_config, public
from .sandboxes import XKB_NAME, ensure_stopped, sandbox_dict, session_locked
from .types import (
    BLOCKER_CODES,
    ActionError,
    Blocked,
    Blocker,
    FieldErrors,
    NotFound,
    StartRequest,
)

# The app every backend offers; Moonlight starts it by this name.
MOONLIGHT_APP = "Steam Big Picture"
# Strict preview mode: a frame older than this (or three capture intervals)
# counts as stale.
THUMB_MAX_AGE_S = 45
JOURNAL_MATCH = f"CONTAINER_NAME={runtime.CONTAINER_NAME}"

# A streamed login bootstraps Steam in the container and provisions nothing,
# so the setup and host-lock gates do not apply. Its desktop_steam_account
# has no answer: it writes no shortcuts, so those of the last session stay
# and would launch next to the desktop Steam.
_LOGIN_GATES = ("seat_rule", "sandbox_steam_open", "resolution_needed",
                "desktop_steam", "desktop_steam_account", "other_session",
                "image_missing", "busy")


def _sandbox(name: str, cfg: config.AppConfig) -> config.SessionConfig:
    sc = cfg.get(name)
    if sc is None:
        raise NotFound(detail=f"no sandbox '{name}'")
    return sc


def _session(name: str, cfg: config.AppConfig) -> Session:
    return Session(_sandbox(name, cfg), app_config=cfg)


def _busy() -> Blocker:
    return Blocker("busy", locks.SESSION_BUSY)


def _other_session(client: str | None) -> Blocker:
    who = f" (client '{client}')" if client else ""
    return Blocker("other_session", "a podstage session is already "
                   f"running{who}; stop it first")


def needs_login(sc: config.SessionConfig) -> bool:
    """True while ``sc``'s sandbox is not set up or has no Steam login: the
    ``not_set_up`` and ``no_login`` gates, from two file reads. Per-poll safe
    on the GUI thread; no podman."""
    home = sc.home_dir()
    return not sandbox.is_bootstrapped(home) or not sandbox.steam_logged_in(home)


def _check(req: StartRequest, cfg: config.AppConfig, gates: tuple[str, ...],
           what: str, login: bool = False) -> tuple[Session, list[Blocker]]:
    s = _session(req.sandbox, cfg)
    name = s.cfg.name
    out: list[Blocker] = []
    # First and without an answer: a start past it hands the client's
    # keyboard, mouse, touch and pen to the desktop, and nothing reports it.
    if "seat_rule" in gates and (refusal := s.seat_rule_refusal()):
        out.append(Blocker("seat_rule", refusal))
    if needs_login(s.cfg):
        if "not_set_up" in gates and not sandbox.is_bootstrapped(s.home):
            out.append(Blocker("not_set_up", f"Session '{name}' not set up: run "
                               f"'podstage sandbox setup {name}' first"))
        if "no_login" in gates and not sandbox.steam_logged_in(s.home):
            out.append(Blocker("no_login", f"Session '{name}' has no Steam login yet: "
                               f"run 'podstage sandbox setup {name}' (or the GUI's "
                               "Steam login) and log in first"))
    if ("sandbox_steam_open" in gates and not req.close_sandbox_steam
            and s.sandbox_steam_running()):
        out.append(Blocker("sandbox_steam_open", "the sandbox Steam is still open "
                           f"on the desktop; close it before starting the {what}",
                           True))
    if "resolution_needed" in gates and s.cfg.is_ask() and not req.resolution:
        out.append(Blocker("resolution_needed", f"Profile '{name}' has no fixed "
                           "resolution; pass one when starting", True))
    if "host_lock" in gates and not req.force:
        hits = games.host_lock_hits(s.cfg.games)
        if hits:
            out.append(Blocker("host_lock", str(HostLockError(hits)), True))
    # Only a caller away from the host is asked: at the host the setting is
    # the standing answer.
    if ("desktop_steam" in gates and req.remote and cfg.close_desktop_steam
            and not (req.confirm_desktop_steam or req.always_close_desktop_steam
                     or cfg.close_desktop_steam_remote)
            and s._host_steam_running()):
        out.append(Blocker("desktop_steam", "the desktop Steam is running and is "
                           "closed when the session starts", True))
    # Asked of every caller: with close_desktop_steam off nothing closes the
    # desktop Steam, and a start without an answer would leave the
    # taken-over games out without a sign.
    if "desktop_steam_account" in gates and s.desktop_steam_conflict(close=False):
        if login:
            out.append(Blocker("desktop_steam_account", DESKTOP_STEAM_LOGIN_REFUSAL))
        elif not (req.confirm_desktop_steam or req.leave_out_taken_over):
            out.append(Blocker("desktop_steam_account", DESKTOP_STEAM_REFUSAL, True))
    if "other_session" in gates:
        st = runtime.status()
        if st.running:
            out.append(_other_session(st.client))
    if "image_missing" in gates:
        spec = backends.get_or_default(s.cfg.backend)
        if not runtime.image_exists(spec.image):
            out.append(Blocker("image_missing", f"the {spec.label} image "
                               f"({spec.image}) is not built. Run: podstage "
                               f"runtime build --backend {spec.name}"))
    if "busy" in gates and locks.session_busy():
        out.append(_busy())
    return s, out


def _remember_remote_close(req: StartRequest, s: Session) -> None:
    """``always_close_desktop_steam`` stores ``close_desktop_steam_remote``
    once the gates passed: the answer for every later remote start or login."""
    if req.always_close_desktop_steam and not s.app_config().close_desktop_steam_remote:
        config.update(lambda c: setattr(c, "close_desktop_steam_remote", True))


def _close_sandbox_steam(req: StartRequest, s: Session) -> None:
    if req.close_sandbox_steam and not s.close_sandbox_steam():
        raise ActionError("sandbox_steam_close_failed",
                          "the sandbox Steam did not close; close it manually")


def _close_desktop_steam(req: StartRequest, s: Session) -> None:
    """``confirm_desktop_steam`` as the answer to ``desktop_steam_account``:
    close the desktop Steam here, whatever the setting. With the setting on
    there is no such conflict, Session.start closes it itself."""
    if (req.confirm_desktop_steam and s.desktop_steam_conflict(close=False)
            and not s.close_desktop_steam()):
        raise ActionError("desktop_steam_close_failed", DESKTOP_STEAM_CLOSE_FAILED, 409)


def _desktop_steam_refused(s: Session, e: DesktopSteamError, login: bool) -> ActionError:
    """Session's refusal as a code. With close_desktop_steam on it means the
    close failed, refused even when forced; else the desktop Steam (re)started
    with the sandbox's account after the check."""
    if s.app_config().close_desktop_steam:
        return ActionError("desktop_steam_close_failed", str(e), 409)
    return Blocked([Blocker("desktop_steam_account", str(e), not login)])


# The lines of a container log that name why it ended.
_FAILURE_LINE = re.compile(r"\b(error|failed|fatal|panic)", re.IGNORECASE)
_ANSI = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")


def _death_detail(started: object) -> str:
    """Why the session container exited: its last log line since
    ``started`` that names a failure, else its last line."""
    args = ["-o", "cat", "--no-pager", "-n", "200"]
    if isinstance(started, int):
        args.append(f"--since=@{started}")
    out = _run_journal([*args, JOURNAL_MATCH]) or ""
    lines = [_ANSI.sub("", line).strip() for line in out.splitlines()]
    lines = [line for line in lines if line]
    found = next((line for line in reversed(lines) if _FAILURE_LINE.search(line)),
                 lines[-1] if lines else "")
    text = "the session container exited right after its start"
    return f"{text}: {found}" if found else f"{text}; see the session log"


def _settled(s: Session, st: runtime.RuntimeStatus, attach: bool = False) -> None:
    """Raise ``session_died`` when the session just started exits within
    :data:`runtime.SETTLE_S` (:func:`runtime.settle`), with the log line
    that says why. An attached run has ended already."""
    if attach:
        return
    state = runtime.load_state() or {}
    owner = state.get("owner")
    if not isinstance(owner, str) or not owner or state.get("client") != s.cfg.name:
        return
    if not runtime.settle(owner):
        raise ActionError("session_died", _death_detail(state.get("started")), 409)


def _port_busy(e: runtime.PortBusy) -> ActionError:
    return ActionError("port_busy", str(e), 409, {"port": e.port, "proto": e.proto})


def _result(s: Session, st: runtime.RuntimeStatus) -> dict:
    return {"running": st.running, "sandbox": s.cfg.name,
            "backend": backends.get_or_default(s.cfg.backend).name}


@public("play.start_check")
def start_check(req: StartRequest, cfg: config.AppConfig | None = None) -> list[Blocker]:
    """Every gate that applies and is not answered by ``req``, in
    ``BLOCKER_CODES`` order. Raises :class:`NotFound` for an unknown sandbox."""
    return _check(req, app_config(cfg), BLOCKER_CODES, "stream")[1]


def login_check(req: StartRequest, cfg: config.AppConfig | None = None) -> list[Blocker]:
    """The gates of a streamed login, as :func:`start_check` reports a
    start's. Not public: the login route answers with them itself."""
    return _check(req, app_config(cfg), _LOGIN_GATES, "streamed login", login=True)[1]


@public("play.start")
def start(req: StartRequest, cfg: config.AppConfig | None = None) -> dict:
    """Start the session of ``req.sandbox``. Raises :class:`Blocked` while a
    gate applies, so nothing is touched before every answer is in.

    The host lock is forced: it was checked here, and a game started since is
    the documented gap of :func:`games.host_lock_hits`. The taken-over games
    are left out only on ``leave_out_taken_over``: a desktop Steam with the
    sandbox's account started since the check refuses the start. A failed
    desktop Steam close raises ``desktop_steam_close_failed``, answers or not.
    A stream port held on the host raises ``port_busy``; a session that
    exits right after its start ``session_died`` (:func:`_settled`).
    """
    s, blockers = _check(req, app_config(cfg), BLOCKER_CODES, "stream")
    if blockers:
        raise Blocked(blockers)
    _remember_remote_close(req, s)
    _close_sandbox_steam(req, s)
    _close_desktop_steam(req, s)
    try:
        st = s.start(resolution=req.resolution, app=req.app, attach=req.attach,
                     mode=req.mode, force=True,
                     leave_out_taken_over=req.leave_out_taken_over)
    except locks.LockBusy:
        raise Blocked([_busy()]) from None
    except DesktopSteamError as e:
        raise _desktop_steam_refused(s, e, login=False) from e
    except runtime.PortBusy as e:
        raise _port_busy(e) from e
    _settled(s, st, attach=req.attach)
    return _result(s, st)


@public("play.login")
def login(req: StartRequest, cfg: config.AppConfig | None = None) -> dict:
    """Start the streamed Steam login of ``req.sandbox`` (Big Picture's
    sign-in over the stream). Works on a fresh sandbox. Raises ``port_busy``
    and ``session_died`` as :func:`start` does."""
    s, blockers = _check(req, app_config(cfg), _LOGIN_GATES, "streamed login",
                         login=True)
    if blockers:
        raise Blocked(blockers)
    _remember_remote_close(req, s)
    _close_sandbox_steam(req, s)
    try:
        st = s.login(resolution=req.resolution)
    except locks.LockBusy:
        raise Blocked([_busy()]) from None
    except DesktopSteamError as e:
        raise _desktop_steam_refused(s, e, login=True) from e
    except runtime.PortBusy as e:
        raise _port_busy(e) from e
    _settled(s, st)
    return _result(s, st)


# The start gates of a sandbox whose own session runs: that session does not
# block it (other_session), and holds no lock while it streams (busy).
_RUNNING_GATES = tuple(c for c in BLOCKER_CODES if c not in ("other_session", "busy"))


def _login_request(req: StartRequest, s: Session) -> StartRequest:
    """``req`` with the login session's resolution for a sandbox that asks:
    the regular session continues on the screen the login used."""
    if req.resolution or not s.cfg.is_ask():
        return req
    found = (runtime.load_state() or {}).get("resolution")
    return replace(req, resolution=found) if isinstance(found, str) and found else req


def finish_login_check(req: StartRequest,
                       cfg: config.AppConfig | None = None) -> list[Blocker]:
    """The start gates :func:`finish_login` would raise, nothing touched.
    Raises ``not_login_session`` (409) unless the running session is a
    streamed login of ``req.sandbox``, ``no_login`` (409) until its Steam
    login landed. Not public: the route answers with it before its job."""
    cfg = app_config(cfg)
    s = _session(req.sandbox, cfg)
    st = runtime.status()
    if not (st.running and st.client == s.cfg.name
            and (runtime.load_state() or {}).get("login") is True):
        raise ActionError("not_login_session", f"no streamed login of '{s.cfg.name}' "
                          "is running", 409)
    if not sandbox.steam_logged_in(s.home):
        raise ActionError("no_login", f"the streamed login of '{s.cfg.name}' has no "
                          "Steam login yet", 409)
    return _check(_login_request(req, s), cfg, _RUNNING_GATES, "stream")[1]


@public("play.finish_login")
def finish_login(req: StartRequest, cfg: config.AppConfig | None = None) -> dict:
    """Replace the streamed login of ``req.sandbox`` with its regular
    session: :func:`stop`, then :func:`start`, which provisions the library
    the login created. Refuses as :func:`finish_login_check` and raises
    :class:`Blocked` before anything stops; a gate that comes up between the
    stop and the start refuses the start with the login session gone. A
    sandbox that asks for its resolution keeps the login's, read before the
    stop clears the state file. The stop takes only the checked session: a
    continue from another front end that won the race leaves its regular
    session running and this one answers ``not_login_session``."""
    cfg = app_config(cfg)
    s = _session(req.sandbox, cfg)
    started = (runtime.load_state() or {}).get("started")
    req = _login_request(req, s)
    blockers = finish_login_check(req, cfg)
    if blockers:
        raise Blocked(blockers)
    try:
        s.stop(started=started if isinstance(started, int) else -1)
    except locks.LockBusy:
        raise Blocked([_busy()]) from None
    except runtime.SessionChanged:
        raise ActionError("not_login_session", f"the streamed login of '{s.cfg.name}' "
                          "was replaced since the check", 409) from None
    return start(req, cfg)


@public("play.stop")
def stop(sandbox: str, cfg: config.AppConfig | None = None) -> bool:
    """Stop the session of ``sandbox``; True if a container was stopped. A
    session owned by another sandbox is left running."""
    s = _session(sandbox, app_config(cfg))
    st = runtime.status()
    if st.running and st.client and st.client != s.cfg.name:
        raise ActionError("other_session", f"the running session belongs to "
                          f"'{st.client}'; stop it with: podstage session stop "
                          f"{st.client}", 409, {"owner": st.client})
    try:
        return s.stop()
    except locks.LockBusy:
        raise Blocked([_busy()]) from None


@public("play.gamepad_reconnect")
def gamepad_reconnect(hold_ms: int = 3000) -> None:
    """Fake an unplug and replug of the streamed gamepads
    (:func:`runtime.gamepad_reconnect`). Blocks for the hold. Raises
    ``gamepad_reconnect_failed`` with the reason: no session, input mirror
    off, no gamepad, image without the helper."""
    try:
        runtime.gamepad_reconnect(hold_ms)
    except RuntimeError as e:
        raise ActionError("gamepad_reconnect_failed", str(e), 409) from e


# -- connect info and pairing ------------------------------------------------

@public("play.connect_info")
def connect_info(sandbox: str, cfg: config.AppConfig | None = None) -> dict:
    """What a Moonlight client needs to find and start this sandbox's stream.
    ``name`` is the host name the backend announces (``stream_name`` wins);
    ``web_port`` is None for a backend without a web UI."""
    sc = _sandbox(sandbox, app_config(cfg))
    spec = backends.get_or_default(sc.backend)
    name = runtime.advertised_name(runtime.RuntimeOptions(
        home_dir=sc.home_dir(), backend=spec.name, client=sc.name,
        stream_name=sc.stream_name))
    return {"name": name, "addresses": runtime.lan_ips(),
            "port": sc.sunshine_port_base, "app": MOONLIGHT_APP,
            "backend": spec.name, "web_port": spec.web_port(sc.sunshine_port_base)}


@public("play.pairings")
def pairings(sandbox: str, cfg: config.AppConfig | None = None) -> list[dict]:
    """The pairing requests sunshine waits on, ``[{id, name, address}]``.
    Empty for moonshine (no such API) and while the API is unreachable."""
    sc = _sandbox(sandbox, app_config(cfg))
    web = backends.get_or_default(sc.backend).web_port(sc.sunshine_port_base)
    if web is None:
        return []
    try:
        pending = sunshine_api.pending_pairings(web)
    except sunshine_api.SunshineApiError:
        return []
    return [{k: str(p.get(k) or "") for k in ("id", "name", "address")}
            for p in pending]


@public("play.web_credentials")
def web_credentials(sandbox: str, host: str = "",
                    cfg: config.AppConfig | None = None) -> dict:
    """The sunshine web UI of ``sandbox``: ``url`` on ``host`` (default: the
    first LAN address) and the login every sandbox shares
    (:func:`config.sunshine_web_credentials`). A web caller passes the name
    it reached this host by: the first LAN address may be a container
    bridge the device cannot reach. Raises ``no_web_ui`` for a backend
    without a web UI."""
    sc = _sandbox(sandbox, app_config(cfg))
    spec = backends.get_or_default(sc.backend)
    port = spec.web_port(sc.sunshine_port_base)
    if port is None:
        raise ActionError("no_web_ui", f"the {spec.label} backend has no web UI")
    host = host or next(iter(runtime.lan_ips()), "localhost")
    if ":" in host:
        host = f"[{host}]"
    user, password = config.sunshine_web_credentials()
    return {"url": f"https://{host}:{port}", "user": user, "password": password}


_PIN = re.compile(r"[0-9]{4}")
_CLIENT_ID = re.compile(r"[0-9a-fA-F]{16}")
DEVICE_NAME_MAX = 64
# How long a remote pairing waits for the device to reach the pairing state.
# Moonlight finishes the handshake only once its success dialog is
# confirmed (32 s measured on the Deck); a shorter wait reports a pairing
# that completes afterwards as failed.
PAIR_CONFIRM_S = 60.0


def _waiting_client_id() -> str:
    """The id moonshine waits a PIN for in the running session's log, else
    the fixed legacy id. The journal match spans every past session, so the
    read starts at the state file's ``started``."""
    started = (runtime.load_state() or {}).get("started")
    if isinstance(started, int | float):
        out = _run_journal([JOURNAL_MATCH, "--since", f"@{int(started)}", "-o", "cat"])
        if found := moonshine_api.waiting_client_id((out or "").splitlines()):
            return found
    return moonshine_api.MOONLIGHT_CLIENT_ID


@public("play.pair")
def pair(sandbox: str, pin: str, name: str = "", pairing_id: str = "",
         client_id: str = "", cfg: config.AppConfig | None = None,
         timeout: float = 10.0) -> bool:
    """Submit the PIN Moonlight shows. True once the device is in the
    sandbox's pairing state, False when the handshake never completed.

    ``name`` labels the device in sunshine (default: the sandbox name);
    ``pairing_id`` picks one of :func:`pairings`. moonshine records neither.
    ``client_id`` is the Moonlight's own id (16 hex digits), which moonshine
    needs with the PIN. Empty takes the newest id moonshine's log of the
    running session waits on (:func:`moonshine_api.waiting_client_id`), else
    :data:`moonshine_api.MOONLIGHT_CLIENT_ID`, which a Moonlight with a random
    per-install id never matches; a changed log wording falls back to it
    silently.
    No pending request, an unknown ``pairing_id`` or an unreachable server
    raise ``pair_failed`` with the server's sentence; a front end that waits
    for the client's request treats it as "not yet". ``timeout`` bounds the
    wait for the device in the pairing state (remote callers: PAIR_CONFIRM_S).
    """
    errors = {}
    if not isinstance(pin, str) or not _PIN.fullmatch(pin):
        errors["pin"] = "must be four digits"
    if err := _text_error(name, DEVICE_NAME_MAX):
        errors["name"] = err
    if not isinstance(pairing_id, str):
        errors["pairing_id"] = "must be a string"
    if not isinstance(client_id, str) or (client_id and not _CLIENT_ID.fullmatch(client_id)):
        errors["client_id"] = "must be 16 hex digits"
    if errors:
        raise FieldErrors(errors)
    sc = _sandbox(sandbox, app_config(cfg))
    home, base = sc.home_dir(), sc.sunshine_port_base
    try:
        if backends.get_or_default(sc.backend).name == backends.MOONSHINE.name:
            return moonshine_api.pair_verified(
                pin, home, port=base,
                unique_id=client_id or _waiting_client_id(), timeout=timeout)
        return sunshine_api.pair_verified(pin, name or sc.name, home,
                                          web_port=base + 1,
                                          pairing_id=pairing_id, timeout=timeout)
    except (sunshine_api.SunshineApiError, moonshine_api.MoonshineApiError) as e:
        raise ActionError("pair_failed", str(e), 409) from e


# -- preview -----------------------------------------------------------------

@dataclass
class Preview:
    """The sandbox's preview frame. Show it only when ``reason`` is empty;
    ``reason`` is ``stopped`` (this sandbox does not stream), ``off``
    (interval 0), ``getting_ready`` (a client launched the app, which drew
    nothing yet: Steam may be updating) or ``waiting`` (no frame of this
    session yet, or a stale one). ``path`` and ``mtime`` are set for an
    existing frame of a streaming sandbox, stale or not."""

    path: Path | None
    mtime: float
    stale: bool
    reason: str


@public("play.preview")
def preview(sandbox: str, cfg: config.AppConfig | None = None) -> Preview:
    """The preview frame the in-container loop writes to
    ``<home>/.cache/podstage/thumb.png``. Whether this sandbox streams comes
    from the session state file: a file read, no podman call, so a desktop
    page can ask on every poll.

    With ``preview_keep_last`` a frame counts until the next session starts:
    wlr-screencopy delivers no frame while the picture is static, and under
    moonshine gamescope exists only while a client is connected. Without it a
    frame older than a few capture cycles is stale.
    """
    cfg = app_config(cfg)
    sc = _sandbox(sandbox, cfg)
    state = runtime.load_state() or {}
    if state.get("client") != sc.name:
        return Preview(None, 0.0, True, "stopped")
    if sc.preview_interval_s <= 0:
        return Preview(None, 0.0, True, "off")
    path = sc.home_dir() / runtime.THUMB_FILE
    try:
        mtime = path.stat().st_mtime
    except OSError:
        mtime = None
    started = state.get("started", 0)
    if mtime is None or mtime < started:
        ready = runtime.app_launched({"home_dir": str(sc.home_dir()), "started": started})
        reason = "getting_ready" if ready else "waiting"
        return Preview(None if mtime is None else path, mtime or 0.0, True, reason)
    if cfg.preview_keep_last:
        stale = False
    else:
        stale = time.time() - mtime >= max(THUMB_MAX_AGE_S, sc.preview_interval_s * 3)
    return Preview(path, mtime, stale, "waiting" if stale else "")


# -- quality and sandbox patches ---------------------------------------------

STREAM_NAME_MAX = 63
_EXTRA_KEY = re.compile(r"[a-z][a-z0-9_]{0,63}")
# Saved, never pushed to a running sunshine: a pinned ds4/ds5 needs the host
# /dev bound at container start, so a live push claims a pad the session
# cannot create.
_START_ONLY = frozenset({"gamepad"})


def _text_error(value: object, max_len: int) -> str:
    """Why ``value`` is no acceptable user text: not a string, too long, or
    holding a control or format character (Unicode category C*)."""
    if not isinstance(value, str):
        return "must be a string"
    if len(value) > max_len:
        return f"at most {max_len} characters"
    if any(unicodedata.category(c).startswith("C") for c in value):
        return "no control characters"
    return ""


def _extra_error(value: object) -> str:
    """sunshine.conf lines reach the container as ``key = value`` pairs
    joined by ';' (runtime.sunshine_extra_env): a ';' or a line break in a
    value would add a line of its own."""
    if not isinstance(value, dict):
        return "must be an object of strings"
    for k, v in value.items():
        if not isinstance(k, str) or not _EXTRA_KEY.fullmatch(k):
            return f"invalid key {k!r}"
        if err := _text_error(v, 256):
            return f"{k}: {err}"
        if ";" in v:
            return f"{k}: no ';'"
    return ""


def _int_in(lo: int, hi: int) -> Callable[[object], str]:
    def check(value: object) -> str:
        if not isinstance(value, int) or isinstance(value, bool):
            return "must be an integer"
        return "" if lo <= value <= hi else f"must be {lo} to {hi}"
    return check


def _pattern(rx: re.Pattern) -> Callable[[object], str]:
    def check(value: object) -> str:
        if not isinstance(value, str) or not rx.fullmatch(value):
            return f"must match {rx.pattern}"
        return ""
    return check


# The fields a sandbox patch may set, each with its check.
_PATCHABLE: dict[str, Callable[[object], str]] = {
    "backend": lambda v: "" if isinstance(v, str) and v in backends.BACKENDS
    else "one of " + ", ".join(backends.names()),
    "preview_interval_s": _int_in(0, 300),
    "stream_name": lambda v: _text_error(v, STREAM_NAME_MAX),
    "sunshine_extra": _extra_error,
    "moonshine_fec_percent": _int_in(-1, 100),
    "moonshine_keyboard_layout": _pattern(XKB_NAME),
    "moonshine_keyboard_variant": _pattern(XKB_NAME),
    "moonshine_disconnect_grace_min": _int_in(1, 240),
    "dynamic_resolution": lambda v: "" if isinstance(v, bool) else "must be true or false",
}


# What update_sandbox takes; the sandbox PATCH route sends anything else to
# sandboxes.save_sandbox.
PATCHABLE = frozenset(_PATCHABLE)


@public("play.update_sandbox")
def update_sandbox(name: str, patch: dict,
                   cfg: config.AppConfig | None = None) -> dict:
    """Set the fields in ``patch`` on sandbox ``name`` in the config file and
    return the sandbox as written. Every key and value is checked before
    anything is written; ``cfg`` is not modified (see module docstring).

    A backend change is refused with ``session_running`` (409) while a
    session may use the sandbox (:func:`sandboxes.ensure_stopped`): the
    running server and its pairings stay the old backend's, the profile
    would name another. It is checked and written under the session lock
    (``busy`` while a start or stop holds it), so no start reads the
    profile in between."""
    if not isinstance(patch, dict):
        raise FieldErrors({"patch": "must be an object"})
    errors = {k: "not a patchable field" for k in patch if k not in _PATCHABLE}
    errors.update({k: err for k, v in patch.items()
                   if k in _PATCHABLE and (err := _PATCHABLE[k](v))})
    if errors:
        raise FieldErrors(errors)

    def apply(c: config.AppConfig) -> dict:
        sc = _sandbox(name, c)
        if patch.get("dynamic_resolution") and sc.is_ask():
            # SessionConfig drops it again on load: "ask" picks a resolution.
            raise FieldErrors({"dynamic_resolution":
                               "a sandbox that asks for its resolution renders at it"})
        for k, v in patch.items():
            setattr(sc, k, dict(v) if isinstance(v, dict) else v)
        return sandbox_dict(sc)

    if "backend" not in patch or patch["backend"] == _sandbox(name, app_config()).backend:
        return config.update(apply)
    with session_locked():
        ensure_stopped(name)
        return config.update(apply)


@public("play.apply_quality")
def apply_quality(sandbox: str, changes: dict[str, str],
                  cfg: config.AppConfig | None = None) -> dict:
    """Save sunshine.conf ``changes`` into the sandbox's ``sunshine_extra``
    and push them to its running session. Saved always; ``applied`` only
    when this sandbox streams and the push worked, ``error`` holds the push
    failure. A backend without a live config API raises ``no_live_config``.
    """
    if err := _extra_error(changes):
        raise FieldErrors({"changes": err})
    if not changes:
        raise FieldErrors({"changes": "nothing to apply"})
    sc = _sandbox(sandbox, app_config(cfg))
    spec = backends.get_or_default(sc.backend)
    web = spec.web_port(sc.sunshine_port_base)
    if not spec.live_config or web is None:
        raise ActionError("no_live_config", f"the {spec.label} backend has no "
                          "live quality settings", 409)

    def save(c: config.AppConfig) -> None:
        _sandbox(sandbox, c).sunshine_extra.update(changes)

    config.update(save)
    live = {k: v for k, v in changes.items() if k not in _START_ONLY}
    st = runtime.status()
    if not live or not st.running or st.client not in (None, "", sc.name):
        return {"saved": True, "applied": False, "error": ""}
    try:
        sunshine_api.set_options(live, web)
        sunshine_api.restart(web)
    except sunshine_api.SunshineApiError as e:
        return {"saved": True, "applied": False, "error": str(e)}
    return {"saved": True, "applied": True, "error": ""}


# -- logs --------------------------------------------------------------------

def journal_tail_args(lines: int = 200) -> list[str]:
    """``journalctl`` arguments that follow the session container's log."""
    return ["-f", "-n", str(lines), "-o", "short-precise", JOURNAL_MATCH]


def _run_journal(args: list[str]) -> str | None:
    """``journalctl`` output, None when it cannot run or fails."""
    try:
        p = subprocess.run(["journalctl", *args], capture_output=True,
                           text=True, timeout=15, check=False)
    except (OSError, subprocess.SubprocessError):
        return None
    return p.stdout if p.returncode == 0 else None


def _journal_time(us: object) -> str:
    try:
        return datetime.fromtimestamp(int(str(us)) / 1e6).astimezone() \
            .isoformat(timespec="milliseconds")
    except (ValueError, OverflowError, OSError):
        return ""


def _journal_text(msg: object) -> str:
    """journald hands a message that is not valid UTF-8 over as a byte list."""
    if isinstance(msg, list):
        try:
            return bytes(msg).decode(errors="replace")
        except (TypeError, ValueError):
            return ""
    return msg if isinstance(msg, str) else ""


@public("play.logs")
def logs(cursor: str = "", limit: int = 200) -> dict:
    """Session container log lines after ``cursor`` (the last ``limit`` lines
    without one), at most ``limit`` (clamped to 1..1000) per call; with a
    cursor journalctl pages forward from it. Returns the lines and the cursor
    to pass next; on failure no lines and the same cursor."""
    try:
        limit = max(1, min(1000, int(limit)))
    except (TypeError, ValueError):
        raise FieldErrors({"limit": "must be an integer"}) from None
    if not isinstance(cursor, str):
        raise FieldErrors({"cursor": "must be a string"})
    args = ["-o", "json", "--no-pager", "-n", str(limit)]
    if cursor:
        args.append(f"--after-cursor={cursor}")
    out = _run_journal([*args, JOURNAL_MATCH])
    if out is None:
        return {"lines": [], "cursor": cursor}
    lines, last = [], cursor
    for raw in out.splitlines():
        try:
            entry = json.loads(raw)
        except json.JSONDecodeError:
            continue
        if not isinstance(entry, dict):
            continue
        lines.append({"t": _journal_time(entry.get("__REALTIME_TIMESTAMP")),
                      "msg": _journal_text(entry.get("MESSAGE"))})
        last = str(entry.get("__CURSOR") or last)
    return {"lines": lines, "cursor": last}


# -- state -------------------------------------------------------------------

def _plain(obj: Any) -> dict | None:
    return asdict(obj) if obj is not None else None


def _mo2_window(g: config.GameEntry) -> bool:
    """``g`` starts ``ModOrganizer.exe`` without a ``moshortcut://`` title:
    MO2's own window, a desktop program. From the entry alone, no file read."""
    return (games.target(g).replace("\\", "/").rsplit("/", 1)[-1].lower() == "modorganizer.exe"
            and not takeover.mo2_start(g.args))


@public("play.state")
def state(snap: monitor.Snapshot | None = None,
          cfg: config.AppConfig | None = None,
          active_jobs: Sequence[dict] = ()) -> dict:
    """The running session, every sandbox with its start blockers, the
    active jobs, the config revision and the encoder family whose quality
    knobs apply (``nvenc`` or ``vaapi``, the desktop page's rule).

    ``session.desktop_steam`` (desktop Steam runs with the session's
    account) and ``session.desktop_games`` (names of the session's games
    running on the desktop) are the desktop page's warning bar.
    ``mo2_window`` of a sandbox: one of its games starts MO2's own window
    (:func:`_mo2_window`); the Deck client suggests its desktop pointer then.
    ``dynamic_resolution``: the session renders at the connecting client's
    mode, ``resolution`` is only the canvas before a connect.
    ``session.login``: the session is a streamed login; ``session.logged_in``:
    its Steam login landed, :func:`finish_login` applies (both from ``snap``).
    ``session.first_frame``: the session has drawn a frame
    (:func:`runtime.first_frame`), None while stopped or without a preview.

    Blockers are those of a remote start. The running sandbox does not block
    itself (``other_session``, ``busy``); every other one carries both from
    ``snap`` and one lock probe instead of a podman call per sandbox.
    ``snap`` defaults to :func:`monitor.snapshot`, which blocks ~0.4 s.
    """
    cfg = app_config(cfg)
    snap = snap if snap is not None else monitor.snapshot()
    since = None
    if snap.running:
        st = runtime.load_state() or {}
        if st.get("client") == snap.client_profile:
            since = st.get("started")
    gates = _RUNNING_GATES
    busy = locks.session_busy()
    sandboxes = []
    for sc in cfg.sessions:
        running = snap.running and snap.client_profile == sc.name
        blockers = _check(StartRequest(sc.name, remote=True), cfg, gates, "stream")[1]
        if not running:
            if snap.running:
                blockers.append(_other_session(snap.client_profile))
            if busy:
                blockers.append(_busy())
        blockers.sort(key=lambda b: BLOCKER_CODES.index(b.code))
        sandboxes.append({
            "name": sc.name, "backend": backends.get_or_default(sc.backend).name,
            "resolution": sc.resolution, "dynamic_resolution": sc.dynamic_resolution,
            "mo2_window": any(_mo2_window(g) for g in sc.games),
            "state": "running" if running else "blocked" if blockers else "ready",
            "blockers": [b.to_dict() for b in blockers]})
    return {
        "session": {"running": snap.running,
                    "sandbox": snap.client_profile if snap.running else None,
                    "backend": snap.backend or None, "since": since,
                    "game": _plain(snap.game), "perf": _plain(snap.perf),
                    "gpu": _plain(snap.gpu), "host": _plain(snap.host),
                    "desktop_steam": bool(snap.running and snap.desktop_steam),
                    "desktop_games": list(snap.desktop_games) if snap.running else [],
                    "login": bool(snap.running and snap.login),
                    "logged_in": bool(snap.running and snap.login and snap.logged_in),
                    "first_frame": snap.first_frame if snap.running else None},
        "sandboxes": sandboxes,
        "jobs": list(active_jobs),
        "config_rev": config.revision(),
        "encoder": "vaapi" if runtime.gpu_vendor() in runtime.MESA_VENDORS else "nvenc",
    }
