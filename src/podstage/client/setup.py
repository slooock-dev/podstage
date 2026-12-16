"""The first-run steps of the client, without Qt: place the AppImage (off
SteamOS with a menu entry), sign in at a host (with an invite code, or by
asking the host for access), find or install Moonlight, create the Steam
shortcut, and check that a Gaming Mode start has all of it.

Steam rewrites ``shortcuts.vdf`` from memory on exit, so the shortcut is
written only after Steam closed (:func:`create_shortcut`). Gaming Mode
starts Steam again by itself; in Desktop Mode the on-screen keyboard comes
from Steam, so every text the assistant needs is collected before Steam
closes.
"""

import argparse
import contextlib
import filecmp
import os
import re
import shutil
import subprocess
import tempfile
import threading
import time
from collections.abc import Callable, Mapping
from pathlib import Path
from typing import Any

from .. import resources
from . import moonlight, selfupdate, shortcut, state, steaminput
from .api import ApiError, HostApi, HostUnreachable, Unauthorized, normalize_host
from .state import ClientState

# Read at call time; tests point it at a fake file.
OS_RELEASE = Path("/etc/os-release")
STEAM_WAIT = 60
ADD_TOOL = "steamos-add-to-steam"
MENU_ENTRY = "podstage-client.desktop"
_ADD_TIMEOUT = 60
# The assistant's steps in order. The sign-in comes before Moonlight: the
# invite code lasts 15 minutes, the flatpak download can take longer.
STEPS = ("place", "host", "moonlight", "shortcut", "done")
# A download named by the host (web.clientpkg.invite_name), with the
# suffix a browser adds to a second download of the same name: " (1)",
# "(1)", "-1". The code part is the invite alphabet only.
_INVITE_FILE = re.compile(
    r"^podstage-client_([A-Za-z0-9.-]+)_(\d{1,5})_([A-HJKMNP-Z2-9]{6})(?:[ _-]?\(?\d+\)?)?\.AppImage$")


class SetupError(Exception):
    """A step did not complete. ``code``: ``not_appimage``, ``no_moonlight``,
    ``not_podstage``, ``steam_running``, ``steam_flatpak``, one of
    :func:`ensure_moonlight`'s or of :func:`request_access`'s; the UI
    words it."""

    def __init__(self, code: str, detail: str = "") -> None:
        super().__init__(f"{code}: {detail}" if detail else code)
        self.code = code
        self.detail = detail


def parse_args(argv: list[str]) -> argparse.Namespace:
    """``--host`` and ``--code`` prefill the assistant (``install.sh`` passes
    both). Needs no Qt: ``client --help`` runs without its libraries."""
    parser = argparse.ArgumentParser(
        prog="podstage client",
        description="The podstage client for Linux, made for the Steam Deck: start a host's sandboxes and "
                    "stream them with Moonlight. Steam starts it through launch.sh.")
    parser.add_argument("--host", default="", help="host address to sign in at")
    parser.add_argument("--code", default="", help="invite code from podstage web invite")
    return parser.parse_args(argv)


def prefill_from_name(path: str) -> tuple[str, str]:
    """``(host:port, code)`` from the file name of an invite download
    (``$APPIMAGE``), ``("", "")`` for any other name."""
    m = _INVITE_FILE.match(os.path.basename(path))
    if m is None or not 0 < int(m[2]) < 65536:
        return "", ""
    return f"{m[1]}:{m[2]}", m[3]


def prefill(st: ClientState, path: str) -> tuple[str, str]:
    """:func:`prefill_from_name`, unless ``st`` holds a token for that host.
    The downloaded file keeps its name: without this, every later start of
    it would open the assistant with a spent code."""
    host, code = prefill_from_name(path)
    if host and st.token:
        try:
            if normalize_host(host) == st.host:
                return "", ""
        except ValueError:
            return "", ""
    return host, code


# -- place ---------------------------------------------------------------------

def _same(a: Path, b: Path) -> bool:
    try:
        return a.samefile(b) or filecmp.cmp(a, b, shallow=False)
    except OSError:
        return False


def _install_file(src: Path, dst: Path, mode: int = 0o755) -> bool:
    """``dst`` holds ``src``'s bytes with ``mode``. Through a temp file and a
    rename: ``dst`` may be the running client, which cannot be written
    (ETXTBSY) but can be replaced. False when it already did."""
    if _same(src, dst):
        dst.chmod(mode)
        return False
    fd, tmp = tempfile.mkstemp(dir=dst.parent, prefix=f".{dst.name}.")
    os.close(fd)
    try:
        shutil.copyfile(src, tmp)
        os.chmod(tmp, mode)
        os.replace(tmp, dst)
    except BaseException:
        Path(tmp).unlink(missing_ok=True)
        raise
    return True


def place_self(appimage: Path | None = None) -> Path:
    """Copy the running AppImage (``$APPIMAGE``, or ``appimage``) to
    ``DATA_DIR/podstage.AppImage`` and ``launch.sh`` next to it; the
    ``launch.sh`` path. Off SteamOS also the menu entry
    (:func:`write_menu_entry`). Nothing is copied that is already in place.
    A new client drops ``update-pending``: ``launch.sh`` would otherwise
    roll it back to ``.prev``. Raises :class:`SetupError` ``not_appimage``
    when neither names a file."""
    src = appimage if appimage is not None else os.environ.get("APPIMAGE", "")
    if not src or not Path(src).is_file():
        raise SetupError("not_appimage", "podstage was not started from an AppImage")
    d = state.DATA_DIR
    d.mkdir(parents=True, exist_ok=True)
    if _install_file(Path(src), d / selfupdate.CURRENT):
        (d / selfupdate.MARKER).unlink(missing_ok=True)
    launcher = d / selfupdate.LAUNCHER
    _install_file(resources.ROOT / "assets" / "client" / "launch.sh", launcher)
    if not steamos():
        write_menu_entry(launcher)
    return launcher


def placed() -> bool:
    """Whether :func:`place_self` ran before: client and ``launch.sh`` exist."""
    d = state.DATA_DIR
    return (d / selfupdate.CURRENT).is_file() and (d / selfupdate.LAUNCHER).is_file()


def refresh_placed() -> None:
    """A manual start of a set-up client: :func:`place_self` again, so a newer
    download replaces the placed client the menu entry starts. Quiet: a
    start from a checkout has nothing to place, and a failed copy keeps the
    placed client."""
    with contextlib.suppress(SetupError, OSError):
        place_self()


# -- menu entry ----------------------------------------------------------------

def menu_entry_path() -> Path:
    """``$XDG_DATA_HOME/applications/podstage-client.desktop``, next to
    :data:`state.DATA_DIR`."""
    return state.DATA_DIR.parent / "applications" / MENU_ENTRY


def _exec_arg(path: Path) -> str:
    """``path`` as a quoted Exec argument of the desktop entry spec: the
    quoting escapes, then the string escape of the key's value, then
    ``%%`` for field codes."""
    quoted = "".join("\\" + c if c in '"`$\\' else c for c in str(path))
    return '"' + quoted.replace("\\", "\\\\").replace("%", "%%") + '"'


def write_menu_entry(launcher: Path) -> Path:
    """The application menu entry that starts ``launcher`` (``launch.sh``:
    updates and rollback apply), its icon copied next to it: the
    AppImage's own files are gone once it exits. Returns the entry's path."""
    icon = state.DATA_DIR / "icon.png"
    _install_file(resources.ROOT / "assets" / "client" / "icon.png", icon, 0o644)
    text = "\n".join((
        "[Desktop Entry]",
        "Type=Application",
        "Name=podstage client",
        "Comment=Start podstage sandboxes and stream them with Moonlight",
        f"Exec={_exec_arg(launcher)}",
        f"Icon={icon}",
        "Terminal=false",
        "Categories=Game;",
    )) + "\n"
    path = menu_entry_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    try:
        if path.read_text() == text:
            return path
    except (OSError, UnicodeDecodeError):
        pass
    shortcut.atomic_write(path, text.encode(), 0o644)
    return path


# -- Moonlight -----------------------------------------------------------------

def ensure_moonlight(on_line: Callable[[str], None] | None = None,
                     cancel: threading.Event | None = None) -> list[str]:
    """The Moonlight command; installs the flatpak first when none is found.
    ``on_line`` gets the install's output, ``cancel`` ends it. Raises
    :class:`SetupError` with the install's reason (``no_flatpak``,
    ``failed``, ``cancelled``) and its last output line as the detail, or
    ``no_moonlight`` when an install that succeeded left none to find."""
    cmd = moonlight.find()
    if cmd is not None:
        return cmd
    result = moonlight.install(on_line, cancel=cancel)
    if not result.ok:
        raise SetupError(result.reason, result.line)
    cmd = moonlight.find()
    if cmd is None:
        raise SetupError("no_moonlight", "Moonlight is still missing after the install")
    return cmd


# -- host ----------------------------------------------------------------------

def sign_in(host: str, code: str, device: str) -> ClientState:
    """Redeem ``code`` at ``host`` as ``device`` and save the state. Raises
    ``ValueError`` for an address :func:`normalize_host` refuses,
    :class:`SetupError` ``not_podstage`` when the answer is not podstage's
    hello, and the API's errors (``HostUnreachable``, ``ApiError`` with
    ``bad_code``, ``no_invite`` or ``bad_device``). Moonlight pairings of
    another host are forgotten."""
    api = HostApi(normalize_host(host))
    hello = api.hello()
    if hello.get("product") != "podstage":
        raise SetupError("not_podstage", f"{api.base} is not a podstage host")
    token = api.pair_device(code.strip(), device.strip())
    return _keep(api.base, token, device.strip())


def _keep(base: str, token: str, device: str) -> ClientState:
    """Save a new sign-in; pairings of another host are forgotten."""
    st = ClientState.load()
    if st.host != base:
        st.paired = {}
    st.host, st.token, st.device = base, token, device
    st.save()
    return st


def takes_requests(host: str) -> bool:
    """Whether ``host`` answers as podstage and announces access requests
    in its hello. False for a bad address, no answer or any error: the
    assistant then offers the code only."""
    try:
        hello = HostApi(normalize_host(host), timeout=3.0).hello()
    except (ValueError, HostUnreachable, ApiError, Unauthorized):
        return False
    return hello.get("product") == "podstage" and hello.get("access_requests") is True


def request_access(host: str, device: str, *, wait: float = 300, interval: float = 2,
                   cancel: threading.Event | None = None,
                   sleep: Callable[[float], object] = time.sleep,
                   on_check: Callable[[int], None] | None = None,
                   clock: Callable[[], float] = time.monotonic) -> ClientState:
    """Ask ``host`` for access as ``device`` without a code and wait for the
    host's answer: polls every ``interval`` s for up to ``wait`` s of
    ``clock`` time (a poll that times out counts with its full length), then
    saves the state like :func:`sign_in`. ``on_check(number)`` once the
    request stands, before the first poll: the user compares it with the
    number the host shows. A poll the host does not answer is tried again
    within the wait. Raises :class:`SetupError` ``not_podstage``,
    ``unsupported`` (hello does not announce ``access_requests``),
    ``denied``, ``expired`` (by the host or the wait), ``unknown`` (the
    host no longer knows the request, or allowed it without a token) and
    ``cancelled`` (the request is withdrawn on the host, best effort); the
    request's own refusals as ``ApiError``."""
    api = HostApi(normalize_host(host))
    hello = api.hello()
    if hello.get("product") != "podstage":
        raise SetupError("not_podstage", f"{api.base} is not a podstage host")
    if hello.get("access_requests") is not True:
        raise SetupError("unsupported", f"{api.base} takes no access requests")
    device = device.strip()
    req = api.request_access(device)
    if on_check is not None:
        on_check(req["check"])
    deadline = clock() + wait
    while True:
        if cancel is not None and cancel.is_set():
            # Best effort: left behind, the request holds the host's one
            # pending slot and stays offered there until it expires.
            with contextlib.suppress(HostUnreachable, ApiError, Unauthorized):
                api.cancel_access(req["id"], req["poll"])
            raise SetupError("cancelled")
        try:
            answer = api.poll_access(req["id"], req["poll"])
        except HostUnreachable:
            answer = {"state": "pending"}
        state_ = answer.get("state")
        if state_ == "allowed":
            token = answer.get("token")
            if not isinstance(token, str) or not token:
                raise SetupError("unknown", "allowed without a token")
            return _keep(api.base, token, device)
        if state_ in ("denied", "expired"):
            raise SetupError(state_)
        if state_ != "pending":
            raise SetupError("unknown", "the host no longer knows this request")
        if clock() >= deadline:
            raise SetupError("expired", f"no answer within {wait:g} s")
        sleep(interval)


def steamos() -> bool:
    """Whether :data:`OS_RELEASE` names SteamOS."""
    try:
        lines = OS_RELEASE.read_text().splitlines()
    except (OSError, UnicodeDecodeError):
        lines = []
    for line in lines:
        key, _, value = line.partition("=")
        if key.strip() == "ID" and value.strip().strip("\"'") == "steamos":
            return True
    return False


def default_device_name() -> str:
    """``steamdeck`` on SteamOS, else ``client``. Never the machine's host
    name: the device list at the host is visible to every signed-in device."""
    return "steamdeck" if steamos() else "client"


# -- shortcut ------------------------------------------------------------------

def create_shortcut(ask_close_steam: Callable[[], bool], run: Any = subprocess,
                    which: Callable[[str], str | None] = shutil.which) -> dict[str, str]:
    """Write the shortcut for every Steam account; account path -> result
    (:func:`shortcut.install_all`), and for each account whose shortcut was
    written its Steam Input layout: configset path -> result
    (:func:`steaminput.install_all`). While Steam runs ``ask_close_steam``
    decides: no returns ``{}`` with nothing written. Steam still running
    after :data:`STEAM_WAIT` s: ``steamos-add-to-steam`` adds ``launch.sh``
    through the running Steam (no artwork, no Steam Input layout: the
    layout file is Steam's while it runs) and the result is
    ``{"fallback": <its output>}``; without the tool :class:`SetupError`
    ``steam_running``. ``{}`` also means no account was found. Only the
    Steam flatpak installed: :class:`SetupError` ``steam_flatpak`` before
    Steam is asked to close; its sandbox cannot run ``launch.sh``, and it
    has no ``steam -shutdown`` on the host."""
    launcher = state.DATA_DIR / selfupdate.LAUNCHER
    if not shortcut.steam_roots() and shortcut.flatpak_steam():
        raise SetupError("steam_flatpak", "only the Steam flatpak is installed")
    if shortcut.steam_running(run=run):
        if not ask_close_steam():
            return {}
        if not shortcut.shutdown_steam(STEAM_WAIT, run=run):
            tool = which(ADD_TOOL)
            if tool is None:
                raise SetupError("steam_running", f"Steam did not close within {STEAM_WAIT} s")
            try:
                out = run.run([tool, str(launcher)], capture_output=True, text=True,
                              errors="replace", timeout=_ADD_TIMEOUT, check=False)
            except (OSError, subprocess.SubprocessError) as exc:
                raise SetupError("steam_running", f"{ADD_TOOL}: {exc}") from None
            return {"fallback": ((out.stdout or "") + (out.stderr or "")).strip()}
    out = shortcut.install_all(launcher, resources.ROOT / "assets" / "client")
    written = [Path(k) for k, v in out.items() if v in shortcut.WRITTEN]
    return {**out, **steaminput.install_all(written)}


def steam_present(which: Callable[[str], str | None] = shutil.which) -> bool:
    """Whether a Steam the client can start is installed: a native Steam
    tree or ``steam`` on ``PATH``. The Steam flatpak alone does not count:
    :func:`start_steam` cannot start it."""
    return bool(shortcut.steam_roots()) or which("steam") is not None


def start_steam(run: Any = subprocess) -> None:
    """Start Steam detached: it outlives the client."""
    with contextlib.suppress(OSError):
        run.Popen(["steam"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                  stderr=subprocess.DEVNULL, start_new_session=True)


# -- paste ---------------------------------------------------------------------

def clean_paste(text: str, allowed: str, max_len: int, upper: bool) -> str:
    """Pasted ``text`` as a character picker takes it: stripped, in the
    entry's case (upper case for ``upper``, else lower case, as typed keys
    are), characters outside ``allowed`` dropped, cut to ``max_len``."""
    text = text.strip()
    text = text.upper() if upper else text.lower()
    return "".join(c for c in text if c in allowed)[:max(0, max_len)]


def address_from_paste(text: str) -> str:
    """``host[:port]`` of a pasted address or URL: scheme, path, query and
    fragment dropped (``http://192.168.1.50:47800/client`` gives
    ``192.168.1.50:47800``). Left in, :func:`clean_paste` drops only the
    characters outside the picker and glues the rest into a wrong host."""
    text = re.sub(r"^[A-Za-z][A-Za-z0-9+.-]*://", "", text.strip())
    return re.split(r"[/?#]", text, maxsplit=1)[0]


# -- check ---------------------------------------------------------------------

def verify(st: ClientState | None = None, find: Callable[[], list[str] | None] | None = None,
           env: Mapping[str, str] | None = None) -> list[str]:
    """What a Gaming Mode start misses, in this order: ``launcher`` (not
    started through ``launch.sh``: the shortcut, Steam Input layout and
    rollback do not apply), ``token`` (no host or token saved),
    ``moonlight``. Whether the token is still valid only the host can tell."""
    env = os.environ if env is None else env
    st = ClientState.load() if st is None else st
    missing = []
    if not env.get("PODSTAGE_LAUNCHER"):
        missing.append("launcher")
    if not (st.host and st.token):
        missing.append("token")
    if (moonlight.find() if find is None else find()) is None:
        missing.append("moonlight")
    return missing


def gaming_mode(env: Mapping[str, str] | None = None) -> bool:
    """Whether gamescope's session runs this process (SteamOS Gaming Mode)."""
    env = os.environ if env is None else env
    return env.get("XDG_CURRENT_DESKTOP", "").lower() == "gamescope"


def start_mode(st: ClientState, host: str = "", code: str = "",
               find: Callable[[], list[str] | None] | None = None,
               env: Mapping[str, str] | None = None) -> tuple[str, list[str]]:
    """``("assistant" | "missing" | "tiles", missing)`` for a start.
    Prefilled host or code (``install.sh``, :func:`prefill`): the
    assistant. Nothing missing: the tiles. Started through ``launch.sh`` or
    in Gaming Mode: what :func:`verify` misses, never the assistant: the
    shortcut exists, and its step 4 would close the Steam that started this
    process. A manual
    start off SteamOS that misses only the launcher, with the client
    :func:`placed`: the tiles (the caller runs :func:`refresh_placed`).
    Otherwise (a downloaded AppImage opened by hand, on the Deck in Desktop
    Mode) the assistant. Deciding by the launcher first keeps a wrong
    :func:`gaming_mode` answer harmless."""
    env = os.environ if env is None else env
    if host or code:
        return "assistant", []
    missing = verify(st, find=find, env=env)
    if not missing:
        return "tiles", []
    if env.get("PODSTAGE_LAUNCHER") or gaming_mode(env):
        return "missing", missing
    if missing == ["launcher"] and not steamos() and placed():
        return "tiles", []
    return "assistant", []
