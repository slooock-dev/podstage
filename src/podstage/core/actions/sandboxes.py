"""Sandbox profiles: create, edit, rename, delete, list, measure, and the
visible Steam login on the host's screen.

Every check runs here, once for every front end; the CLI and the web
service send the raw values and print or return the field errors.
Confirmations stay with the front ends: an action here does what it is
asked once its rules hold.
"""

import dataclasses
import os
import re
import unicodedata
from collections.abc import Iterator
from contextlib import ExitStack, contextmanager
from pathlib import Path

from ... import config
from .. import backends, locks, log, monitor, provisioner, runtime, sandbox
from ..session import DESKTOP_STEAM_CLOSE_FAILED, DESKTOP_STEAM_LOGIN_REFUSAL, Session
from . import app_config, public
from .types import ActionError, Blocked, Blocker, FieldErrors, NotFound

_log = log.get("sandboxes")

# Where the local X servers listen (X11 convention, display :N -> X<N>).
X11_SOCKET_DIR = Path("/tmp/.X11-unix")
# DISPLAY: [host]:number[.screen]
_DISPLAY = re.compile(r"([^:]*):(\d+)(?:\.\d+)?")

# Fields a save may set (the desktop editor's); the rest of a profile keeps
# its value (or default).
_SAVABLE = ("name", "resolution", "dynamic_resolution", "backend",
            "sunshine_port_base", "app_ids", "extra_mounts", "library_rw",
            "moonshine_keyboard_layout", "moonshine_keyboard_variant")
# An XKB layout or variant name; moonshine takes it as is.
XKB_NAME = re.compile(r"[A-Za-z0-9_,:()+-]{0,64}")
# A name longer than a route segment could not be addressed over the web.
NAME_MAX = 64
# The desktop dialog's range: rootless podman cannot bind below 1024.
PORT_BASE_MIN, PORT_BASE_MAX = 1024, 64000
PORT_BASE_FIRST = 47989
# Automatic bases are a whole stream port set apart (217 ports, so 300):
# one session runs at a time, but a host-side sunshine or a firewall rule
# for one profile must not catch another's ports.
_OFFSETS = backends.STREAM_TCP_OFFSETS + backends.STREAM_UDP_OFFSETS
PORT_BASE_STEP = -(-(max(_OFFSETS) - min(_OFFSETS) + 1) // 100) * 100


def sandbox_dict(sc: config.SessionConfig) -> dict:
    """The profile as plain data, games included."""
    out = dataclasses.asdict(sc)
    out["games"] = [g.to_dict() for g in sc.games]
    return out


def port_block(base: int, backend: str) -> set[int]:
    """Every port a sandbox with this base uses: the stream ports
    (:func:`backends.stream_ports`) plus the backend's web UI."""
    ports = backends.stream_ports(base)
    web = backends.get_or_default(backend).web_port(base)
    if web is not None:
        ports.add(web)
    return ports


def resolution_error(value: object, allow_ask: bool = True) -> str:
    """Why ``value`` is no resolution: a preset, ``WxH@R`` (or ``ask``)."""
    if not isinstance(value, str):
        return "must be a string"
    if allow_ask and value == "ask":
        return ""
    try:
        dims = config.parse_dimensions(value)
    except (ValueError, TypeError):
        return "must be a preset or WxH@R, e.g. 1920x1080@60"
    return "" if all(d > 0 for d in dims) else "width, height and rate must be positive"


def _has_control(text: str) -> bool:
    return any(unicodedata.category(c).startswith("C") for c in text)


def _name_error(value: object) -> str:
    if not isinstance(value, str):
        return "must be a string"
    if len(value) > NAME_MAX:
        return f"at most {NAME_MAX} characters"
    try:
        config.validate_client_name(value)
    except ValueError:
        return "letters, digits, '-' and '_' only, starting with a letter or digit"
    return ""


def _bool_error(value: object) -> str:
    return "" if isinstance(value, bool) else "must be true or false"


def _app_ids_error(value: object) -> str:
    if not isinstance(value, list) or not all(
            isinstance(a, int) and not isinstance(a, bool) and a > 0 for a in value):
        return "must be a list of Steam AppIDs"
    return ""


def _mounts_error(value: object) -> str:
    if not isinstance(value, list):
        return "must be a list of paths"
    for entry in value:
        if not isinstance(entry, str) or _has_control(entry):
            return f"invalid entry {entry!r}"
        try:
            config.parse_extra_mount(entry)
        except ValueError as e:
            return str(e)
    return ""


def _port_base_error(value: object) -> str:
    if not isinstance(value, int) or isinstance(value, bool):
        return "must be an integer"
    if not PORT_BASE_MIN <= value <= PORT_BASE_MAX:
        return f"must be {PORT_BASE_MIN} to {PORT_BASE_MAX}"
    return ""


def _xkb_error(value: object) -> str:
    if not isinstance(value, str) or not XKB_NAME.fullmatch(value):
        return f"must match {XKB_NAME.pattern}"
    return ""


_CHECKS = {
    "name": _name_error,
    "resolution": resolution_error,
    "dynamic_resolution": _bool_error,
    "backend": lambda v: "" if isinstance(v, str) and v in backends.BACKENDS
    else "one of " + ", ".join(backends.names()),
    "sunshine_port_base": _port_base_error,
    "app_ids": _app_ids_error,
    "extra_mounts": _mounts_error,
    "library_rw": _bool_error,
    "moonshine_keyboard_layout": _xkb_error,
    "moonshine_keyboard_variant": _xkb_error,
}


def _clash(base: int, backend: str, others: list[config.SessionConfig],
           web_port: int) -> str:
    """Why the block of ``base`` cannot be used, ``""`` when it can."""
    block = port_block(base, backend)
    if web_port in block:
        return f"the port block of {base} holds the web service port {web_port}"
    for s in others:
        if block & port_block(s.sunshine_port_base, s.backend):
            return (f"the port block of {base} overlaps sandbox '{s.name}' "
                    f"(base {s.sunshine_port_base})")
    return ""


def _free_base(backend: str, others: list[config.SessionConfig], web_port: int,
               retired: list[int]) -> int | None:
    """The lowest free base on the :data:`PORT_BASE_STEP` grid that is not
    in ``retired``; without one the oldest free base in ``retired``."""
    for base in range(PORT_BASE_FIRST, PORT_BASE_MAX + 1, PORT_BASE_STEP):
        if base not in retired and not _clash(base, backend, others, web_port):
            return base
    return next((b for b in retired if not _port_base_error(b)
                 and not _clash(b, backend, others, web_port)), None)


def free_port_base(cfg: config.AppConfig, backend: str) -> int | None:
    """The base a new profile of ``backend`` gets without one, as of
    ``cfg``: what an editor shows before :func:`save_sandbox` picks it under
    the write lock."""
    return _free_base(backend, cfg.sessions, cfg.web.port, cfg.retired_port_bases)


def port_base_retired(cfg: config.AppConfig, base: int) -> bool:
    """A removed sandbox's server listened at ``base``. Moonlight keeps a
    host entry per address and port and finds a new server there under the
    old entry's identity: pairing it fails until the old host is deleted in
    Moonlight. A front end warns before it saves such a base."""
    return base in cfg.retired_port_bases


def _retire(c: config.AppConfig, base: int) -> None:
    """Append ``base`` to the retired bases as the newest."""
    if base in c.retired_port_bases:
        c.retired_port_bases.remove(base)
    c.retired_port_bases.append(base)


def _sandbox(name: str, cfg: config.AppConfig) -> config.SessionConfig:
    sc = cfg.get(name)
    if sc is None:
        raise NotFound(detail=f"no sandbox '{name}'")
    return sc


def ensure_stopped(name: str) -> None:
    """Raise ``ActionError("session_running")`` (409) while a session runs
    that may use sandbox ``name``: its own, or one whose owner is unknown
    (started through run.sh or ``runtime start`` without a client), which
    may mount any HOME. Asks podman once."""
    st = runtime.status()
    if st.running and st.client in (None, "", name):
        raise ActionError("session_running",
                          f"a session is running (client: {st.client or 'unknown'}); "
                          "stop it first", 409, {"owner": st.client or ""})


def ensure_sandbox_steam_closed(name: str, cfg: config.AppConfig | None = None) -> None:
    """Raise ``ActionError("sandbox_steam_open")`` (409) while the Steam of
    sandbox ``name`` runs on the host (a host login from any front end): it
    writes into the directory a deletion or overlay clear removes. Runs
    pgrep."""
    sc = _sandbox(name, app_config(cfg))
    if Session(sc).sandbox_steam_running():
        raise ActionError("sandbox_steam_open", f"the Steam of sandbox '{sc.name}' is "
                          "open on the host; close it first", 409)


@contextmanager
def session_locked() -> Iterator[None]:
    """Hold the session lock; ``ActionError("busy")`` (409) while a start
    or stop holds it. Only the lock's own LockBusy maps to ``busy``: the
    config file lock raises the same type from inside the block."""
    with ExitStack() as stack:
        try:
            stack.enter_context(locks.session_lock(wait=locks.SESSION_WAIT))
        except locks.LockBusy:
            raise ActionError("busy", locks.SESSION_BUSY, 409) from None
        yield


@public("sandboxes.save")
def save_sandbox(data: dict, original: str | None = None,
                 cfg: config.AppConfig | None = None) -> dict:
    """Create a sandbox profile from ``data``, or with ``original`` change the
    fields ``data`` names on that profile. Returns the profile as written.

    A ``name`` other than ``original`` renames the profile, under the
    session lock (``busy`` while a start or stop holds it): refused while a
    session may use it (:func:`ensure_stopped`). Checked outside the lock, a
    start between check and ``podman run`` would run under the old name
    while the profile has the new one, and the delete guard would no longer
    match it. A ``backend`` change is refused the same way: the running
    server and its pairings stay the old backend's. The renamed profile
    keeps its sandbox directory (``home`` pins the old one); its save vault
    moves after the config write, and a failed move restores the previous
    profile. A name whose vault or default directory another profile holds
    is refused.

    Without ``sunshine_port_base`` a new profile gets the lowest base from
    47989 in steps of :data:`PORT_BASE_STEP` whose port block overlaps no
    other sandbox and not the web service port and that no removed sandbox
    used (:func:`port_base_retired`); once none is left, the oldest retired
    base that is free. A saved base leaves the retired list; a profile
    moved to another base retires its old one, as :func:`delete_sandbox`
    does. Raises :class:`FieldErrors` with one entry per bad
    field and writes nothing then. ``cfg`` is not read: name and port checks
    run on the file under the write lock, where a sandbox another process
    just added is visible.
    """
    if not isinstance(data, dict):
        raise FieldErrors({"data": "must be an object"})
    shape = {k: "not a settable field" for k in data if k not in _SAVABLE}
    shape.update({k: err for k, v in data.items()
                  if k in _CHECKS and (err := _CHECKS[k](v))})
    if original is None and "name" not in data:
        shape["name"] = "required"
    name = data.get("name", original)
    renaming = original is not None and name != original
    switching = (original is not None and "backend" in data and "backend" not in shape
                 and (old := app_config().get(original)) is not None
                 and data["backend"] != old.backend)
    if original is None or not (renaming or switching):
        return config.update(lambda c: _apply_save(c, data, original, shape))
    with session_locked():
        try:
            ensure_stopped(original)
        except ActionError as e:
            if renaming and "name" not in shape:
                shape["name"] = f"cannot rename: {e.detail}"
            if switching:
                shape["backend"] = f"cannot switch: {e.detail}"
        before: list[config.SessionConfig | None] = []

        def apply(c: config.AppConfig) -> dict:
            before.append(c.get(original))
            return _apply_save(c, data, original, shape)

        out = config.update(apply)
        if not renaming:
            return out
        try:
            _move_vault(original, name)
        except OSError as e:
            config.update(lambda c: _restore(c, name, before[-1]))
            raise FieldErrors({"name": f"cannot move the save vault "
                                       f"{config.SAVES_ROOT / original}: {e}"}) from None
        return out


def _restore(c: config.AppConfig, name: str, old: config.SessionConfig | None) -> None:
    """Put the profile saved as ``name`` back to ``old``, in place."""
    sc = c.get(name)
    if sc is not None and old is not None:
        c.sessions[c.sessions.index(sc)] = old


def _apply_save(c: config.AppConfig, data: dict, original: str | None,
                shape: dict[str, str]) -> dict:
    """:func:`save_sandbox`'s write, run under the config lock."""
    name = data.get("name", original)
    renaming = original is not None and name != original
    errors = dict(shape)
    old = c.get(original) if original is not None else None
    if original is not None and old is None:
        raise NotFound(detail=f"no sandbox '{original}'")
    if (old is None or renaming) and "name" not in errors:
        errors.update(_new_name_errors(c, name, old))
    others = [s for s in c.sessions if s.name != (original or name)]
    backend = data.get("backend", old.backend if old else backends.DEFAULT)
    base = data.get("sunshine_port_base", old.sunshine_port_base if old else None)
    if (base is not None and not errors.keys() & {"backend", "sunshine_port_base"}
            and (err := _clash(base, backend, others, c.web.port))):
        errors["sunshine_port_base"] = err
    if errors:
        raise FieldErrors(errors)
    if base is None:
        base = _free_base(backend, others, c.web.port, c.retired_port_bases)
        if base is None:
            raise FieldErrors({"sunshine_port_base": "no free port block left"})
    if base in c.retired_port_bases:
        c.retired_port_bases.remove(base)
    if old is not None and base != old.sunshine_port_base and old.home_dir().is_dir():
        _retire(c, old.sunshine_port_base)
    changes = {k: v for k, v in data.items() if k != "name"}
    changes["sunshine_port_base"] = base
    if old is None:
        sc = config.SessionConfig(name=name, **changes)
        c.upsert(sc)
        return sandbox_dict(sc)
    if renaming:
        changes.update(name=name, home=old.home or old.name)
    # replace() and the constructor both run __post_init__, which turns
    # dynamic_resolution off for an "ask" profile.
    sc = dataclasses.replace(old, **changes)
    c.sessions[c.sessions.index(old)] = sc
    return sandbox_dict(sc)


def _new_name_errors(c: config.AppConfig, name: str,
                     old: config.SessionConfig | None) -> dict[str, str]:
    """Why ``name`` cannot be given to a new profile (``old`` None) or to
    ``old`` by a rename: taken, or for a new profile its default directory
    belongs to another profile (a renamed one keeps its old directory), or
    the name's save vault exists for a rename."""
    if c.get(name) is not None:
        return {"name": f"a sandbox named '{name}' already exists"}
    if old is None:
        home = config.SessionConfig(name=name).home_dir()
        owner = next((s.name for s in c.sessions if s.home_dir() == home), None)
        if owner is not None:
            return {"name": f"its sandbox directory {home} belongs to sandbox '{owner}'"}
    elif config.SAVES_ROOT.joinpath(name).exists():
        return {"name": f"a save vault for '{name}' exists in {config.SAVES_ROOT}"}
    return {}


def _move_vault(old: str, new: str) -> None:
    """Move the save sync vault of ``old`` to ``new``; vaults are kept per
    sandbox name, so a renamed sandbox would otherwise start an empty one
    and lose its snapshots. Raises OSError."""
    src = config.SAVES_ROOT / old
    if src.exists():
        src.rename(config.SAVES_ROOT / new)


def check_delete(name: str, delete_data: bool = False,
                 cfg: config.AppConfig | None = None) -> Path:
    """Every refusal of :func:`delete_sandbox` that needs no write, so a
    front end can ask before its confirmation: unknown sandbox
    (:class:`NotFound`), a session that may use it (:func:`ensure_stopped`),
    its Steam open on the host (:func:`ensure_sandbox_steam_closed`) and, with ``delete_data``, a directory another profile also uses or one
    :func:`sandbox.delete` may not remove (an absolute ``home`` outside the
    sandbox root). Returns the sandbox directory."""
    if not isinstance(delete_data, bool):
        raise FieldErrors({"delete_data": "must be true or false"})
    c = app_config(cfg)
    home = _sandbox(name, c).home_dir()
    ensure_stopped(name)
    ensure_sandbox_steam_closed(name, c)
    if delete_data:
        shared = [s.name for s in c.sessions if s.name != name and s.home_dir() == home]
        if shared:
            raise FieldErrors({"delete_data": f"the sandbox directory is also used by "
                                              f"'{shared[0]}'"})
        try:
            sandbox.deletable(home)
        except ValueError as e:
            raise FieldErrors({"delete_data": str(e)}) from None
    return home


@public("sandboxes.delete")
def delete_sandbox(name: str, delete_data: bool = False,
                   cfg: config.AppConfig | None = None, *, root_ok: bool = True) -> dict:
    """Remove profile ``name``; with ``delete_data`` first its sandbox
    directory and overlay writes (:func:`sandbox.delete`). Everything runs
    under the session lock (``busy`` while a start or stop holds it), the
    checks of :func:`check_delete` first, so no start picks the directory
    while it goes. The profile goes last: a failed data deletion raises
    ``delete_failed`` with the profile kept, so the leftover directory with
    its Steam login stays listed and a retry is one action. ``root_ok``
    False (the web service): no pkexec, see :func:`sandbox.delete`.
    The profile's base is retired (:func:`port_base_retired`) when its
    sandbox directory exists: a server only ran from one, and without one
    Moonlight cannot know it, so the block stays free.
    Returns ``{name, home, data_deleted}``."""
    with session_locked():
        home = check_delete(name, delete_data)
        served = home.is_dir()
        if delete_data:
            try:
                sandbox.delete(home, root_ok=root_ok)
            except (RuntimeError, ValueError) as e:
                raise ActionError("delete_failed", f"{e}; sandbox '{name}' kept, its "
                                  f"data is at {home}", 500) from None

        def drop(c: config.AppConfig) -> None:
            sc = c.get(name)
            if sc is None or not c.remove(name):
                raise NotFound(detail=f"no sandbox '{name}'")
            if served:
                _retire(c, sc.sunshine_port_base)

        config.update(drop)
    return {"name": name, "home": str(home), "data_deleted": delete_data}


@public("sandboxes.clear_overlay")
def clear_overlay(name: str, cfg: config.AppConfig | None = None) -> None:
    """Drop sandbox ``name``'s overlay writes onto the shared libraries
    (:func:`sandbox.clear_overlays`). Same guard as :func:`delete_sandbox`;
    holds the session lock throughout, so no start mounts the uppers while
    they are removed."""
    c = app_config(cfg)
    home = _sandbox(name, c).home_dir()
    with session_locked():
        ensure_stopped(name)
        ensure_sandbox_steam_closed(name, c)
        sandbox.clear_overlays(home)


@public("sandboxes.sizes")
def sizes(name: str, cfg: config.AppConfig | None = None) -> dict:
    """Disk use of sandbox ``name`` in bytes: ``home`` (the directory) and
    ``overlay`` (its writes onto the shared libraries); ``None`` when not
    measurable or the directory does not exist. Runs ``du``, seconds on a
    populated sandbox: call it off a UI thread or as a job."""
    home = _sandbox(name, app_config(cfg)).home_dir()
    if not home.is_dir():
        return {"home": None, "overlay": None}
    return {"home": sandbox.size_bytes(home), "overlay": sandbox.overlay_size_bytes(home)}


@public("sandboxes.steam_library")
def steam_library() -> list[dict]:
    """The host Steam's installed games, ``{appid, name}`` sorted by name:
    what a sandbox's ``app_ids`` select from. Empty when the library cannot
    be read."""
    try:
        games = provisioner.installed_games()
    except (OSError, ValueError):
        return []
    return [{"appid": app_id, "name": title} for app_id, title in games]


def _login(home) -> str:
    if sandbox.steam_logged_in(home):
        return "logged_in"
    return "bootstrapped" if sandbox.is_bootstrapped(home) else "none"


@public("sandboxes.list")
def list_sandboxes(cfg: config.AppConfig | None = None,
                   snap: monitor.Snapshot | None = None) -> list[dict]:
    """Every profile as :func:`sandbox_dict` plus ``home_dir`` (the
    sandbox directory's path), ``login`` (``none``, ``bootstrapped``,
    ``logged_in``), ``paired`` (device names, ids for moonshine) and
    ``running``. ``snap`` answers ``running`` without a podman
    call; without it :func:`runtime.status` is asked once."""
    cfg = app_config(cfg)
    if snap is not None:
        owner = snap.client_profile if snap.running else None
    else:
        st = runtime.status()
        owner = st.client if st.running else None
    out = []
    for sc in cfg.sessions:
        home = sc.home_dir()
        out.append({**sandbox_dict(sc), "home_dir": str(home), "login": _login(home),
                    "paired": sandbox.paired_clients(home, sc.backend),
                    "running": bool(owner) and owner == sc.name})
    return out


# -- visible host login -------------------------------------------------------------

def host_display() -> bool:
    """True when this process can open an X11 window on the host: ``DISPLAY``
    names a remote host, or the socket of the local display exists under
    :data:`X11_SOCKET_DIR`. The Steam client is X11 only, so a
    ``WAYLAND_DISPLAY`` alone does not count (a Wayland session runs
    Xwayland and sets ``DISPLAY``). A user unit started outside the
    graphical session has no ``DISPLAY``; one that outlived a logout keeps a
    ``DISPLAY`` whose socket is gone. Either way a Steam spawned from it
    opens nowhere and exits at once."""
    m = _DISPLAY.fullmatch(os.environ.get("DISPLAY", ""))
    if m is None:
        return False
    host, number = m.groups()
    if host and host != "unix":
        return True
    return (X11_SOCKET_DIR / f"X{number}").exists()


def _host_login_gates(s: Session, remote: bool, confirm_desktop_steam: bool,
                      always_close: bool = False) -> list[Blocker]:
    """The streamed login's gates (actions.play._LOGIN_GATES) that apply to a
    Steam on the host, in that order. No seat rule: this Steam opens on the
    host's display and no client input device exists. ``sandbox_steam_open``
    without an answer: a second ``steam`` hands over to the open one and
    exits at once, and provisioning would run under the running Steam.
    ``desktop_steam`` is asked of a remote caller only, answered by
    ``close_desktop_steam_remote`` or ``always_close`` as for a remote start
    (actions.play._check); ``desktop_steam_account`` has no answer, as for
    the streamed login."""
    out: list[Blocker] = []
    if s.sandbox_steam_running():
        out.append(Blocker("sandbox_steam_open", f"the Steam of sandbox '{s.cfg.name}' "
                           "is already open on the host; close it first"))
    # Only a caller away from the host is asked: at the host the setting is
    # the standing answer.
    cfg = s.app_config()
    if (remote and cfg.close_desktop_steam
            and not (confirm_desktop_steam or always_close or cfg.close_desktop_steam_remote)
            and s._host_steam_running()):
        out.append(Blocker("desktop_steam", "the desktop Steam is running and is "
                           "closed when the Steam login opens", True))
    if s.desktop_steam_conflict(close=False):
        out.append(Blocker("desktop_steam_account", DESKTOP_STEAM_LOGIN_REFUSAL))
    if locks.session_busy():
        out.append(Blocker("busy", locks.SESSION_BUSY))
    return out


def _check_host_login(s: Session, remote: bool, confirm_desktop_steam: bool,
                      always_close: bool = False) -> list[Blocker]:
    # Before the gates: no question is asked while a session runs.
    if runtime.is_running():
        raise ActionError("session_running",
                          "a streaming session is running; stop it before opening the "
                          "sandbox Steam (Steam is single-instance per HOME)", 409)
    return _host_login_gates(s, remote, confirm_desktop_steam, always_close)


def _host_session(name: str, cfg: config.AppConfig | None) -> Session:
    cfg = app_config(cfg)
    return Session(_sandbox(name, cfg), app_config=cfg)


def host_login_check(name: str, *, remote: bool = False, confirm_desktop_steam: bool = False,
                     always_close_desktop_steam: bool = False,
                     cfg: config.AppConfig | None = None) -> list[Blocker]:
    """The gates of :func:`host_login_prepare` that apply, nothing touched.
    Raises ``session_running`` (409) while a session runs. Not public: the
    host-login route answers with them itself."""
    return _check_host_login(_host_session(name, cfg), remote, confirm_desktop_steam,
                             always_close_desktop_steam)


def prepare_host_login(s: Session, *, remote: bool = False,
                       confirm_desktop_steam: bool = False,
                       always_close_desktop_steam: bool = False) -> dict:
    """:func:`host_login_prepare` for a Session the caller built
    (``Session.setup``)."""
    blockers = _check_host_login(s, remote, confirm_desktop_steam, always_close_desktop_steam)
    if blockers:
        raise Blocked(blockers)
    if always_close_desktop_steam and not s.app_config().close_desktop_steam_remote:
        config.update(lambda c: setattr(c, "close_desktop_steam_remote", True))
    # Under the session lock through provisioning: a start in between would
    # provision the same HOME concurrently and put a container next to the
    # opening Steam. The spawn after the return is the caller's, unlocked.
    with session_locked():
        if runtime.is_running():
            raise ActionError("session_running", "a streaming session started; stop "
                              "it before opening the sandbox Steam", 409)
        s.home.mkdir(parents=True, exist_ok=True)
        # The launcher resolves .steam/steam before anything else, so a link
        # escaping the sandbox would launch the desktop install.
        dropped = sandbox.drop_foreign_steam_links(s.home)
        if dropped:
            _log.info(f"Repaired {len(dropped)} sandbox Steam link(s) pointing "
                      f"outside {s.home}")
        # With close_desktop_steam on this closes desktop Steam first: a close
        # that failed leaves the taken-over games on both sides.
        if s.desktop_steam_conflict():
            if s.app_config().close_desktop_steam:
                raise ActionError("desktop_steam_close_failed", DESKTOP_STEAM_CLOSE_FAILED, 409)
            raise Blocked([Blocker("desktop_steam_account", DESKTOP_STEAM_LOGIN_REFUSAL)])
        s.close_host_steam()
        env = sandbox.steam_env(s.home)
        if s.is_bootstrapped():
            # Already logged in once: make games appear now so Proton can be set.
            _log.info("Provisioning configured apps into the isolated library…")
            try:
                s.provision_apps()
            except RuntimeError as e:
                _log.info(f"  (skipped) {e}")
            _log.info("In Steam: right-click each game → Properties → Compatibility →")
            _log.info("force a Proton version. Close Steam when done.")
        else:
            _log.info("First run: Steam bootstraps its runtime and asks you to log in.")
            _log.info("Just log in and close Steam: games get provisioned automatically.")
        return {"argv": ["steam"], "env": env}


def finish_host_login(s: Session) -> None:
    """:func:`host_login_finish` for a Session the caller built."""
    if s.is_bootstrapped():
        s.provision_apps()


@public("sandboxes.host_login_prepare")
def host_login_prepare(name: str, *, remote: bool = False, confirm_desktop_steam: bool = False,
                       always_close_desktop_steam: bool = False,
                       cfg: config.AppConfig | None = None) -> dict:
    """Everything before the visible Steam of sandbox ``name`` opens on the
    host: the gates (:func:`host_login_check`), the sandbox directory, the
    repair of Steam links leaving it, the desktop Steam close per
    ``close_desktop_steam`` and, once bootstrapped, provisioning. Returns
    ``{"argv", "env"}`` of the Steam to spawn; the spawn and the wait for
    its exit are the front end's, :func:`host_login_finish` follows it.

    ``remote``: the caller is not at the host, so closing the desktop Steam
    needs ``confirm_desktop_steam``, ``always_close_desktop_steam`` (which
    also stores ``close_desktop_steam_remote``) or that setting. Raises
    :class:`Blocked`, ``session_running``, ``busy`` and
    ``desktop_steam_close_failed`` (409).
    Holds the session lock until it returns."""
    return prepare_host_login(_host_session(name, cfg), remote=remote,
                              confirm_desktop_steam=confirm_desktop_steam,
                              always_close_desktop_steam=always_close_desktop_steam)


def host_login_finish(name: str, cfg: config.AppConfig | None = None) -> None:
    """After the host-login Steam exited: provision the game library once
    the sandbox is bootstrapped (the first login creates its library).
    Provisioning errors propagate."""
    finish_host_login(_host_session(name, cfg))
