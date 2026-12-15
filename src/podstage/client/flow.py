"""The connect flow: from a sandbox tile to a running Moonlight stream.

:func:`connect` runs on a worker thread and reaches the user only through
:class:`Ui`; ``ask`` and ``pick_resolution`` block until answered. It
answers the start refusals itself; every other ``HostApi`` exception
(``Unauthorized``, ``HostUnreachable``, ``ApiError``) and ``TimeoutError``
from a start job past ``wait_job``'s limit propagate to the UI.

The client window is hidden while Moonlight pairs and while it streams:
in Gaming Mode Moonlight's PIN and success dialog only get the pad's A
when Moonlight is alone in front (measured).

A stream that ends with an error (the host's session ended, the network
dropped) leaves Moonlight running behind its error dialog, which in Gaming
Mode never gets the focus: Steam's UI does. Waiting for Moonlight's exit
alone would keep the client hidden until Steam ends it, silently. While
streaming the flow watches the host's session and Moonlight's output and
ends Moonlight itself (:func:`_watch`).

Pairing is judged by ``moonlight list`` only: Moonlight saves a pairing
once the user confirms its success dialog, so neither the host's answer nor
the end of ``pair`` proves it.
"""

import re
import socket
import subprocess
import sys
import threading
import time
from collections.abc import Callable
from dataclasses import dataclass
from typing import Any
from urllib.parse import urlsplit

from . import moonlight
from .api import ApiError, HostApi, HostUnreachable, Unauthorized

RETURNED, CANCELLED, BLOCKED = "returned", "cancelled", "blocked"
PAIR_FAILED, STREAM_FAILED = "pair_failed", "stream_failed"
ENDED = "ended"             # the stream ended on the host or with an error; a status tells

# Keys passed to Ui.status, with their vars. The UI translates each.
STATUS_KEYS = (
    "starting",            # start job submitted; Ui.job carries its steps
    "login",               # streamed Steam login submitted; Ui.job carries its steps
    "blocked",             # code=<blocker code> (ui.codes.blocker_text)
    "start_failed",        # error=<the job's error sentence>
    "connecting",          # asking Moonlight whether it is paired
    "no_address",          # the host named no LAN address
    "stream_unreachable",  # Moonlight got no answer from the host's stream
    "pairing",             # PIN shown, waiting for the host to see the request
    "confirm_pair",        # host verified the PIN: "Confirm with A" on Moonlight's dialog
    "pin_at_host",         # pin=<PIN>: several requests wait, enter the PIN at the host
    "pair_failed",
    "stream_failed",       # error=<Moonlight's last failure line>, when it printed one
    "checking",            # a short or failed stream ended: asking the host about the session
    "session_ended",       # the host's session ended while streaming
    "stream_ended",        # error=<the termination line>: Moonlight outlived its stream
)

# Resolutions offered for a sandbox that asks; the device's own mode comes first.
RESOLUTIONS = ("1920x1080@60", "1920x1080@120", "2560x1440@60", "3840x2160@60")

PROBE_RETRIES = 5          # extra `list` tries while Moonlight gets no answer
PROBE_INTERVAL_S = 2.0
PAIR_WINDOW_S = 20.0       # for the host to see Moonlight's pairing request
SUNSHINE_POLL_S = 0.5
MOONSHINE_POLL_S = 1.0
CONFIRM_WAIT_S = 120.0     # for the user to confirm Moonlight's success dialog
SHORT_RUN_S = 8.0          # a stream that ends sooner counts as failed to start
STREAM_POLL_S = 2.0        # host session and Moonlight output checks while streaming
END_GRACE_S = 5.0          # Moonlight's own exit after its stream tore down
# The oldest snapshot the host's state may answer with (web.sampler: two of
# its 2 s intervals).
HOST_MAX_AGE_S = 4.0
_DRAIN_S = 2.0             # for Moonlight's output once it ended

# moonlight-common-c logs this last when a stream tears down; Moonlight
# exits right after it unless it shows an error dialog.
_TORN_DOWN = "Cleaning up platform..."
# The lines of a stream that ended with an error; other Qt Critical lines
# (audio, decoder) come from streams that work.
_ERRORS = ("Connection terminated", "Error code: ")
# A stream that never started prints no termination line: its last failure
# line names the cause (RTSP handshake, no video). Audio lines come from
# streams that work and never name it.
_FAILURES = re.compile(r"Qt Critical:|SDL Error|failed", re.IGNORECASE)
_NOISE = re.compile(r"audio", re.IGNORECASE)
# Moonlight's "HH:MM:SS - <level>: " line prefix.
_PREFIX = re.compile(r"^(?:\d+:\d\d:\d\d - )?(?:Qt \w+|SDL \w+ \(\d+\)): *")
_FAILURE_MAX = 200

# Start refusals the user can answer, and the start field that answers each.
# Both desktop Steam questions close it; the client never leaves taken-over
# games out.
_ANSWERS = {"sandbox_steam_open": "close_sandbox_steam", "resolution_needed": "resolution",
            "host_lock": "force", "desktop_steam": "confirm_desktop_steam",
            "desktop_steam_account": "confirm_desktop_steam"}


@dataclass
class Ui:
    status: Callable[..., None]                       # (text_key, **vars)
    ask: Callable[..., bool]                          # (question_key, **vars)
    pick_resolution: Callable[[list[str]], str | None]
    show_pin: Callable[[str], None]
    hide_window: Callable[[], None]
    show_window: Callable[[], None]
    job: Callable[[dict], None]


@dataclass
class _Link:
    """One sandbox's stream as Moonlight reaches it."""

    api: HostApi
    sandbox: str
    ui: Ui
    cmd: list[str]
    address: str
    port: int
    backend: str
    pointer: str
    run: Any
    sleep: Callable[[float], None]
    clock: Callable[[], float]


def connect(api: HostApi, sandbox: str, ui: Ui, *, cmd: list[str],
            screen: tuple[int, int, int] = (1280, 800, 60), login: bool = False,
            answers: dict | None = None, pointer: str = "game",
            run: Any = subprocess, sleep: Callable[[float], None] = time.sleep,
            clock: Callable[[], float] = time.monotonic) -> str:
    """Start ``sandbox`` when it does not stream yet, pair Moonlight when
    needed and run the stream until it ends. ``screen`` is the device's
    ``(width, height, fps)``. With ``login`` a missing session is started as
    the streamed Steam login (``session/login``), which works before the
    sandbox has a login; a session of this sandbox that runs already (the
    login after a failed pairing) is joined like any other. One of
    :data:`RETURNED`, :data:`CANCELLED`, :data:`BLOCKED`,
    :data:`PAIR_FAILED`, :data:`STREAM_FAILED`, :data:`ENDED`. ``answers``: start fields
    the user gave on the screen (``leave_out_taken_over``), sent with the
    first check. ``pointer``: the stream's mouse mode
    (:func:`moonlight.stream_argv`)."""
    session = api.state().get("session") or {}
    if not (session.get("running") and session.get("sandbox") == sandbox):
        if session.get("running"):
            ui.status("blocked", code="other_session")
            return BLOCKED
        refused = _start(api, sandbox, ui, screen, login, answers)
        if refused:
            return refused

    info = api.connect(sandbox)
    address = pick_address(api.base, info.get("addresses") or [])
    if not address:
        ui.status("no_address")
        return STREAM_FAILED
    link = _Link(api, sandbox, ui, cmd, address, int(info["port"]),
                 str(info.get("backend") or ""), pointer, run, sleep, clock)

    ui.status("connecting")
    paired = _probe(link)
    if paired is None:
        ui.status("stream_unreachable")
        return STREAM_FAILED
    if not paired and not _pair(link):
        return PAIR_FAILED

    repaired = False
    while True:
        host = _HostWatch(link)
        ran = _stream(link, screen, host)
        if ran is None:
            return STREAM_FAILED
        seconds, how, out = ran
        if how == "host":
            ui.status("session_ended")
            return ENDED
        if seconds >= SHORT_RUN_S and not out.error:
            # A quit, also one that took past the grace: back at once. The
            # session screen's own polling shows a session that ended.
            return RETURNED
        # The host's answer decides the message only from here on.
        ui.status("checking")
        if _ended_on_host(host):
            ui.status("session_ended")
            return ENDED
        if how == "torn_down" and out.error:
            ui.status("stream_ended", error=out.error)
            return ENDED
        if seconds >= SHORT_RUN_S:
            return RETURNED            # Moonlight exited by itself after its own dialog
        # The stream did not start. Torn down, Moonlight's own error dialog
        # never got the focus: without a status the failure stays silent.
        failure = {"error": out.reason} if out.reason else {}
        if repaired:
            ui.status("stream_failed", **failure)
            return STREAM_FAILED
        paired = moonlight.is_paired(cmd, address, link.port, run=run)
        if paired is True:
            if how == "torn_down":
                ui.status("stream_failed", **failure)
                return STREAM_FAILED
            return RETURNED            # Moonlight exited by itself after its own dialog
        if paired is None:
            ui.status("stream_unreachable")
            return STREAM_FAILED
        repaired = True
        if not _pair(link):
            return PAIR_FAILED


# -- start ---------------------------------------------------------------------

def presets(screen: tuple[int, int, int]) -> list[str]:
    own = "{}x{}@{}".format(*screen)
    return [own, *(p for p in RESOLUTIONS if p != own)]


def _start(api: HostApi, sandbox: str, ui: Ui, screen: tuple[int, int, int],
           login: bool = False, preset: dict | None = None) -> str:
    """Empty once the start (or login) job is done; else the flow's result.
    A login has no check route: its gates arrive as the submit's refusal."""
    answers: dict = dict(preset or {})
    blockers = [] if login else api.check(sandbox, **answers)
    submit = api.login if login else api.start
    while True:
        refused = _answer(ui, sandbox, blockers, answers, screen)
        if refused:
            return refused
        try:
            job = submit(sandbox, **answers)
            break
        except ApiError as exc:
            if exc.code == "busy":
                ui.status("blocked", code="busy")
                return BLOCKED
            if exc.code != "blocked" or not exc.blockers:
                raise
            blockers = exc.blockers     # a gate that came up after the check
    ui.status("login" if login else "starting")
    final = api.wait_job(job, on_update=ui.job)
    if final.get("state") == "done":
        return ""
    found = final.get("blockers") or []
    if final.get("state") == "blocked" and found and isinstance(found[0], dict):
        ui.status("blocked", code=found[0].get("code", ""))
    else:
        ui.status("start_failed", error=str(final.get("error") or ""))
    return BLOCKED


def _answer(ui: Ui, sandbox: str, blockers: list[dict], answers: dict,
            screen: tuple[int, int, int]) -> str:
    """Ask the user for each blocker in ``blockers`` and add the answers.
    :data:`BLOCKED` for a blocker without an answer or one answered already
    (asking again would loop), :data:`CANCELLED` when the user declines."""
    for b in blockers:
        code = b.get("code")
        if code not in _ANSWERS or _ANSWERS[code] in answers or b.get("overridable") is False:
            ui.status("blocked", code=code)
            return BLOCKED
    for b in blockers:
        code = b["code"]
        if code == "resolution_needed":
            value = ui.pick_resolution(presets(screen))
            if not value:
                return CANCELLED
            answers["resolution"] = value
        elif ui.ask(code, sandbox=sandbox, detail=str(b.get("detail") or "")):
            answers[_ANSWERS[code]] = True
        else:
            return CANCELLED
    return ""


# -- address -------------------------------------------------------------------

def pick_address(base: str, addresses: list) -> str:
    """The stream address: the host part of ``base`` when the host lists
    it (the client reached the host there), else the first one. Never the
    mDNS name. Empty without any."""
    found = [a for a in addresses if isinstance(a, str) and a]
    host = urlsplit(base).hostname or ""
    if host in found:
        return host
    return found[0] if found else ""


def local_address(address: str) -> str:
    """This device's IPv4 address on the route to ``address``; a UDP
    connect sends nothing. Empty when there is no route."""
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.connect((address, 9))
            return s.getsockname()[0]
    except OSError:
        return ""


# -- pairing -------------------------------------------------------------------

def _probe(link: _Link) -> bool | None:
    for attempt in range(PROBE_RETRIES + 1):
        if attempt:
            link.sleep(PROBE_INTERVAL_S)
        paired = moonlight.is_paired(link.cmd, link.address, link.port, run=link.run)
        if paired is not None:
            return paired
    return None


def _pair(link: _Link) -> bool:
    """One pairing round; True when ``list`` confirms it afterwards. The
    window comes back only once pair has ended or was stopped."""
    pin = moonlight.new_pin()
    link.ui.show_pin(pin)
    link.ui.status("pairing")
    link.ui.hide_window()
    proc = None
    try:
        try:
            proc = moonlight.pair_process(link.cmd, link.address, link.port, pin, run=link.run)
        except OSError:
            pass                        # Moonlight did not start
        if proc is not None:
            outcome = _host_pair(link, pin, proc)
            if outcome == "verified":
                link.ui.status("confirm_pair")
            elif outcome == "at_host":
                link.ui.status("pin_at_host", pin=pin)
            if outcome:
                end = link.clock() + CONFIRM_WAIT_S
                while proc.poll() is None and link.clock() < end:
                    link.sleep(0.5)
    finally:
        if proc is not None and proc.poll() is None:
            moonlight.stop(proc)
        link.ui.show_window()
    if proc is not None and moonlight.is_paired(link.cmd, link.address, link.port,
                                                run=link.run) is True:
        return True
    link.ui.status("pair_failed")
    return False


def _host_pair(link: _Link, pin: str, proc) -> str:
    """Enter ``pin`` at the host once Moonlight's request reaches it.
    ``verified``, ``at_host`` (sunshine holds several requests, none from
    this device: the user enters the PIN at the host) or empty (no request
    within :data:`PAIR_WINDOW_S`, or Moonlight ended)."""
    sunshine = link.backend != "moonshine"
    local = local_address(link.address) if sunshine else ""
    interval = SUNSHINE_POLL_S if sunshine else MOONSHINE_POLL_S
    deadline = link.clock() + PAIR_WINDOW_S
    pending: list = []
    while proc.poll() is None:
        if sunshine:
            pending = link.api.pairings(link.sandbox)
            picked = _pick_request(pending, local)
            if picked and _try_pair(link, pin, picked):
                return "verified"
        elif _try_pair(link, pin, "", moonlight.unique_id(link.cmd)):
            return "verified"
        if link.clock() + interval >= deadline:
            if sunshine and len(pending) > 1 and not _pick_request(pending, local):
                return "at_host"
            return ""
        link.sleep(interval)
    return ""


def _try_pair(link: _Link, pin: str, pairing_id: str, client_id: str = "") -> bool:
    """``pair_failed`` (no request pending yet, unknown id) counts as not yet.
    ``client_id``: this Moonlight's id for moonshine, read on every try
    because Moonlight writes it only once its first run has started."""
    try:
        return link.api.pair(link.sandbox, pin, pairing_id=pairing_id, client_id=client_id)
    except ApiError as exc:
        if exc.code != "pair_failed":
            raise
        return False


def _pick_request(pending: list, local: str) -> str:
    """The id of this device's sunshine request: the one from ``local``,
    else the only one; empty when none or several others wait."""
    found = [p for p in pending if isinstance(p, dict) and p.get("id")]
    for p in found:
        address = str(p.get("address") or "").removeprefix("::ffff:")
        if local and address == local:
            return str(p["id"])
    return str(found[0]["id"]) if len(found) == 1 else ""


# -- stream --------------------------------------------------------------------

def _stream(link: _Link, screen: tuple[int, int, int],
            host: "_HostWatch") -> "tuple[float, str, _Output] | None":
    """Run the stream with the window hidden; ``(seconds, how, output)``,
    None when Moonlight did not start. ``how``: see :func:`_watch`;
    ``seconds`` runs to the teardown when Moonlight outlived it, so the
    grace never makes a stream that did not start look long. The window
    comes back however Moonlight ends."""
    argv = moonlight.stream_argv(link.cmd, link.address, link.port, *screen,
                                 pointer=link.pointer)
    link.ui.hide_window()
    started = link.clock()
    try:
        proc = link.run.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                              text=True, errors="replace")
    except OSError:
        link.ui.show_window()
        link.ui.status("stream_failed")
        return None
    out = _Output(proc.stdout)
    try:
        how, ended = _watch(link, proc, out, host)
    except BaseException:
        moonlight.stop(proc)            # never leave a stream behind the window
        raise
    finally:
        link.ui.show_window()
        out.join()
    return ended - started, how, out


def _watch(link: _Link, proc, out: "_Output", host: "_HostWatch") -> tuple[str, float]:
    """Wait for Moonlight; ``(how, ended)``. ``how`` is empty when it ended
    by itself; ``host`` when the host's session stopped running this
    sandbox (:meth:`_HostWatch.gone` after it was seen running),
    ``torn_down`` when Moonlight still ran :data:`END_GRACE_S` after its
    stream tore down: it is stopped in both cases. ``ended``: the clock at
    Moonlight's end, for ``torn_down`` at the first check that saw the
    teardown."""
    torn_down_at = None
    while True:
        try:
            proc.wait(timeout=STREAM_POLL_S)
            return "", link.clock()
        except subprocess.TimeoutExpired:
            pass
        if out.torn_down and torn_down_at is None:
            torn_down_at = link.clock()
        if torn_down_at is not None and link.clock() - torn_down_at >= END_GRACE_S:
            moonlight.stop(proc)
            return "torn_down", torn_down_at
        host.poll()
        if host.seen_running and host.gone():
            moonlight.stop(proc)
            return "host", link.clock()


class _HostWatch:
    """The host's answers about ``link.sandbox``'s session during one
    stream. One "not running" proves nothing: the state is a snapshot up to
    :data:`HOST_MAX_AGE_S` old (the first poll of a fresh start can predate
    the container), and a failed ``podman inspect`` reads as not running.
    :meth:`gone` holds once the answers said not running, with no running
    one between, over more than :data:`HOST_MAX_AGE_S`: two separate
    snapshots agree then. Stopping a healthy stream on one answer drops the
    player out of the game. A host that does not answer adds nothing."""

    def __init__(self, link: _Link) -> None:
        self.link = link
        self.seen_running = False
        self._first: float | None = None      # the streak of "not running" answers
        self._last = 0.0

    def poll(self) -> bool | None:
        """Ask once: True running, False not running, None no answer."""
        try:
            session = self.link.api.state().get("session") or {}
        except (ApiError, HostUnreachable, Unauthorized):
            return None
        if session.get("running") and session.get("sandbox") == self.link.sandbox:
            self.seen_running = True
            self._first = None
            return True
        self._last = self.link.clock()
        if self._first is None:
            self._first = self._last
        return False

    def gone(self) -> bool:
        return self._first is not None and self._last - self._first > HOST_MAX_AGE_S


def _ended_on_host(host: _HostWatch) -> bool:
    """After Moonlight ended with a termination line or a short run:
    whether the host's session ended. A running answer counts only once
    asked more than :data:`HOST_MAX_AGE_S` after Moonlight's end: an
    earlier one can be a snapshot from before it.
    Asks until such an answer or :meth:`_HostWatch.gone`; no answer, or
    none settled within twice :data:`HOST_MAX_AGE_S` plus two polls (a
    stale running streak, then a not running one), counts as running.
    Moonlight already exited, so a stream that never saw a running answer
    may count as ended as well."""
    link = host.link
    ended = link.clock()
    deadline = ended + 2 * HOST_MAX_AGE_S + 2 * STREAM_POLL_S
    while True:
        answer = host.poll()
        if answer is None or (answer and link.clock() - ended > HOST_MAX_AGE_S):
            return False
        if host.gone():
            return True
        if link.clock() >= deadline:
            return False
        link.sleep(STREAM_POLL_S)


class _Output:
    """Moonlight's combined output on a daemon thread: every line goes on to
    stderr (the journal keeps it), ``torn_down`` and ``error`` (the
    termination line, :data:`_ERRORS`) record the stream's end, ``failure``
    the last failure line (:data:`_FAILURES`) that is no audio noise. The
    thread reads until the pipe closes and survives a failing stderr: a
    pipe nobody drains would block Moonlight."""

    def __init__(self, stream) -> None:
        self.torn_down = False
        self.error = ""
        self.failure = ""
        self._thread = threading.Thread(target=self._read, args=(stream,), daemon=True)
        self._thread.start()

    def _read(self, stream) -> None:
        for line in stream:
            for marker in _ERRORS if not self.error else ():
                at = line.find(marker)
                if at >= 0:
                    self.error = line[at:].strip()
                    break
            if _FAILURES.search(line) and not _NOISE.search(line):
                self.failure = _PREFIX.sub("", line.strip())[:_FAILURE_MAX]
            if _TORN_DOWN in line:
                self.torn_down = True
            try:
                sys.stderr.write(line)
                sys.stderr.flush()
            except Exception:  # noqa: BLE001, S110 - a None or closed stderr; keep draining
                pass

    @property
    def reason(self) -> str:
        """The termination line, else the last failure line; empty without."""
        return self.error or self.failure

    def join(self) -> None:
        """Bounded: a survivor of Moonlight's tree may still hold the pipe."""
        self._thread.join(_DRAIN_S)
