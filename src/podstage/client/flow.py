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

A streamed login turns into the regular session here: the host cannot see
a stream end (unconnected UDP), the client can. Once the host reports the
login session's Steam login for :data:`LOGIN_SETTLE_S`, the flow ends
Moonlight, runs ``finish_login`` and streams the library session; a login
stream the user quits after the login landed is finished without a new
stream.

A session that has drawn no frame yet gives Moonlight no picture: Steam
updates on the first start and draws nothing for minutes. sunshine without
dynamic resolution starts Steam with the container; moonshine, and
sunshine with dynamic resolution, start it once a client connects.
Moonlight ending with its no-video error while the host reports no first
frame starts a wait for it (:func:`_wait_ready`); once a frame exists the
flow streams again, once.
Both are needed: the host's report lags the real first frame by a
capture interval, so a quit without that error stays a quit.

Pairing is judged by ``moonlight list`` only: Moonlight saves a pairing
once the user confirms its success dialog, so neither the host's answer nor
the end of ``pair`` proves it.

Moonlight saves each host with the address and port it reached it at.
``pair`` looks the address up among them and adds the host anew only when
none matches; an entry an older server left there (a removed sandbox, a
backend switch) never comes online, as another server answers. The request
then reaches the host only if mDNS finds the new server within Moonlight's
seek timeout. A failed pair names that entry (``stale_host``): deleting it
in Moonlight is the only way out, and the plain ``pair_failed`` gives none.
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
    "start_failed",        # error=<the job's error sentence>, log=<its last log line, if any>
    "connecting",          # asking Moonlight whether it is paired
    "no_address",          # the host named no LAN address
    "stream_unreachable",  # Moonlight got no answer from the host's stream
    "pairing",             # PIN shown, waiting for the host to see the request
    "confirm_pair",        # host verified the PIN: "Confirm with A" on Moonlight's dialog
    "pin_at_host",         # pin=<PIN>: several requests wait, enter the PIN at the host
    "pair_failed",
    "stale_host",          # name=<old server>: Moonlight holds its entry at this address
    "stream_failed",       # error=<Moonlight's last failure line>, when it printed one
    "checking",            # a short or failed stream ended: asking the host about the session
    "session_ended",       # the host's session ended while streaming
    "login_done",          # the streamed login landed; finish_login replaces the session
    "stream_ended",        # error=<the termination line>: Moonlight outlived its stream
    "getting_ready",       # the session has drawn nothing yet; Ui.cancelled ends the wait
    "not_ready",           # still nothing after READY_WAIT_S: connect once the preview shows Steam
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
# How long the host reports a login session's Steam login before the flow
# ends its stream: Steam still writes its first session files right after
# the sign-in. Above HOST_MAX_AGE_S, so stale answers from the login
# session alone never end the library stream that replaced it.
LOGIN_SETTLE_S = 10.0
_DRAIN_S = 2.0             # for Moonlight's output once it ended
# How long the flow waits for a session's first frame (Steam's first start
# updates the client, minutes on a slow line).
READY_WAIT_S = 600.0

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
# A stream that got no picture: moonlight-common-c's ML_ERROR_NO_VIDEO_TRAFFIC
# termination, or Moonlight's own sentence for it.
_NO_VIDEO = re.compile(r"Connection terminated: -100\b|No video received from host")
# Moonlight polling a saved host entry whose address another server
# answers: the server found, then the one the entry was saved for.
_UNEXPECTED = re.compile(r'Found unexpected PC "([^"]*)" looking for "([^"]*)"')
_NAME_MAX = 64
# The provisioner's summary in a start or login job's log (core.runtime),
# the one log line the client words as a step. Other lines are host
# diagnostics in English; web and desktop show them. A changed prefix
# drops the step silently: the status text alone remains.
_PROVISIONED = re.compile(r"\[podstage\] provisioned: (\d+) games\b")
# Moonlight's "HH:MM:SS - <level>: " line prefix.
_PREFIX = re.compile(r"^(?:\d+:\d\d:\d\d - )?(?:Qt \w+|SDL \w+ \(\d+\)): *")
_FAILURE_MAX = 200
# A failed job's last log line on the session screen: one row at 1280 px.
_LOG_LINE_MAX = 100

# The answer of the desktop_steam question that also stores "always close".
ALWAYS = "always"

# Start refusals the user can answer, and the start field that answers each.
# Both desktop Steam questions close it; the client never leaves taken-over
# games out.
_ANSWERS = {"sandbox_steam_open": "close_sandbox_steam", "resolution_needed": "resolution",
            "host_lock": "force", "desktop_steam": "confirm_desktop_steam",
            "desktop_steam_account": "confirm_desktop_steam"}


@dataclass
class Ui:
    status: Callable[..., None]                       # (text_key, **vars)
    # (question_key, **vars) -> yes, no, or ALWAYS (desktop_steam only)
    ask: Callable[..., bool | str]
    pick_resolution: Callable[[list[str]], str | None]
    show_pin: Callable[[str], None]
    hide_window: Callable[[], None]
    show_window: Callable[[], None]
    job: Callable[[dict], None]
    # True once the user cancelled the wait for the first frame.
    cancelled: Callable[[], bool] = lambda: False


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
    server: str = ""            # the name the host's server announces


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
    :data:`PAIR_FAILED`, :data:`STREAM_FAILED`, :data:`ENDED`. A login session
    continues into the regular one (module docstring). ``answers``: start fields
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
    elif session.get("login") and session.get("logged_in"):
        # A login session whose login landed: no stream of it first.
        refused = _finish_login(api, sandbox, ui, screen)
        if refused:
            return refused

    info = api.connect(sandbox)
    address = pick_address(api.base, info.get("addresses") or [])
    if not address:
        ui.status("no_address")
        return STREAM_FAILED
    link = _Link(api, sandbox, ui, cmd, address, int(info["port"]),
                 str(info.get("backend") or ""), pointer, run, sleep, clock,
                 server=str(info.get("name") or ""))

    ui.status("connecting")
    refused = _ready(link)
    if refused:
        return refused

    repaired = False
    waited = False                 # the wait for the first frame ran for this session
    while True:
        host = _HostWatch(link)
        ran = _stream(link, screen, host)
        if ran is None:
            return STREAM_FAILED
        seconds, how, out = ran
        if how == "login":
            # The library session is the same sandbox, paired already, but
            # its server answers only once the container booted.
            refused = _finish_login(api, sandbox, ui, screen) or _ready(link)
            if refused:
                return refused
            waited = False         # a new session: its own first frame
            continue
        if how == "host":
            ui.status("session_ended")
            return ENDED
        if not waited and out.no_video and host.first_frame is False:
            waited = True
            ready = _wait_ready(link)
            if ready:
                return ready
            ui.status("connecting")
            continue
        if seconds >= SHORT_RUN_S and not out.error:
            if host.signed_in:
                return _finish_login(api, sandbox, ui, screen) or RETURNED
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
    return _run_job(api, sandbox, ui, screen, api.login if login else api.start,
                    "login" if login else "starting", blockers, answers)


def _finish_login(api: HostApi, sandbox: str, ui: Ui,
                  screen: tuple[int, int, int]) -> str:
    """``finish_login`` for the login session of ``sandbox``: empty once the
    regular session runs, else the flow's result. Its gates arrive as the
    submit's refusal and are answered as a start's. A refusal or a failed
    job: empty while ``sandbox`` runs its regular session (another front end
    continued first); ``not_login_session`` (the lost race, also raised
    inside the job) else ends in :data:`ENDED` with ``session_ended``."""
    ui.status("login_done")

    def lost(code: str) -> str | None:
        """After a refusal or failed job: empty when ``sandbox`` runs its
        regular session; :data:`ENDED` with a status for a lost race
        (``not_login_session``); None leaves a failed job to its status."""
        session = api.state().get("session") or {}
        if (session.get("running") and session.get("sandbox") == sandbox
                and not session.get("login")):
            return ""
        if code != "not_login_session":
            return None
        ui.status("session_ended")
        return ENDED

    try:
        return _run_job(api, sandbox, ui, screen, api.finish_login, "", [], {},
                        failed=lambda final: lost(str(final.get("code") or "")))
    except ApiError as exc:
        if exc.code != "not_login_session":
            raise
        return lost(exc.code) or ""


def _run_job(api: HostApi, sandbox: str, ui: Ui, screen: tuple[int, int, int],
             submit: Callable[..., str], status: str, blockers: list[dict],
             answers: dict,
             failed: Callable[[dict], str | None] | None = None) -> str:
    """Answer ``blockers``, submit and wait for the job; empty once it is
    done. ``status`` is shown while the job runs (empty: keep the shown one).
    ``failed`` gets a failed job's final dict first; a str it returns is
    the result, None leaves the failure to ``start_failed``."""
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
    if status:
        ui.status(status)
    final = api.wait_job(job, on_update=ui.job)
    if final.get("state") == "done":
        return ""
    if failed is not None and final.get("state") == "failed":
        handled = failed(final)
        if handled is not None:
            return handled
    found = final.get("blockers") or []
    if final.get("state") == "blocked" and found and isinstance(found[0], dict):
        ui.status("blocked", code=found[0].get("code", ""))
    else:
        error = str(final.get("error") or "")
        log = [str(x).strip() for x in final.get("log") or [] if str(x).strip()]
        # A session that died names its log line in the error already.
        extra = ({"log": log[-1][:_LOG_LINE_MAX]} if log and log[-1] not in error else {})
        ui.status("start_failed", error=error, **extra)
    return BLOCKED


def job_step(job: dict | None) -> tuple[str, dict]:
    """``(key, vars)`` of the step a running start or login job reached,
    for the UI to word; ``("", {})`` once it ended or while its log names
    no known step. ``library``: games=<count> provisioned."""
    if not job or job.get("state") != "running":
        return "", {}
    for line in reversed([str(x) for x in job.get("log") or []]):
        m = _PROVISIONED.match(line.strip())
        if m:
            return "library", {"games": int(m[1])}
    return "", {}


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
        else:
            reply = ui.ask(code, sandbox=sandbox, detail=str(b.get("detail") or ""))
            if not reply:
                return CANCELLED
            answers[_ANSWERS[code]] = True
            # Also the confirmation: a host without the field still starts.
            if reply == ALWAYS and code == "desktop_steam":
                answers["always_close_desktop_steam"] = True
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

def _ready(link: _Link) -> str:
    """Empty once Moonlight is paired with the running session (pairing when
    needed), else the flow's result."""
    paired = _probe(link)
    if paired is None:
        link.ui.status("stream_unreachable")
        return STREAM_FAILED
    if not paired and not _pair(link):
        return PAIR_FAILED
    return ""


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
    window comes back only once pair has ended or was stopped. A failure
    whose log names a saved entry for another server at this address shows
    ``stale_host`` (module docstring), else ``pair_failed``."""
    pin = moonlight.new_pin()
    link.ui.show_pin(pin)
    link.ui.status("pairing")
    link.ui.hide_window()
    proc = None
    out = None
    try:
        try:
            proc = moonlight.pair_process(link.cmd, link.address, link.port, pin, run=link.run)
        except OSError:
            pass                        # Moonlight did not start
        if proc is not None:
            out = _Output(proc.stdout, link.server)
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
        if out is not None:
            out.join()
        link.ui.show_window()
    if proc is not None and moonlight.is_paired(link.cmd, link.address, link.port,
                                                run=link.run) is True:
        return True
    if out is not None and out.stale:
        link.ui.status("stale_host", name=out.stale)
    else:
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
    stream tore down, ``login`` once a login session's Steam login settled
    (:meth:`_HostWatch.settled`): it is stopped in these cases. ``ended``:
    the clock at Moonlight's end, for ``torn_down`` at the first check that
    saw the teardown."""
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
        if host.settled():
            moonlight.stop(proc)
            return "login", link.clock()


def _wait_ready(link: _Link) -> str:
    """After Moonlight ended with its no-video error while the host's last
    answer reported no first frame (a host that does not say never gets
    here): wait for the frame
    with the ``getting_ready`` status. Empty once it exists (stream again),
    :data:`RETURNED` on :attr:`Ui.cancelled` (the session runs on),
    :data:`ENDED` with ``session_ended`` when the session ends and with
    ``not_ready`` after :data:`READY_WAIT_S`."""
    watch = _HostWatch(link)
    link.ui.status("getting_ready")
    end = link.clock() + READY_WAIT_S
    while True:
        if link.ui.cancelled():
            return RETURNED
        if link.clock() >= end:
            link.ui.status("not_ready")
            return ENDED
        link.sleep(STREAM_POLL_S)
        answer = watch.poll()
        if answer and watch.first_frame is not False:
            return ""
        if watch.gone():
            link.ui.status("session_ended")
            return ENDED


class _HostWatch:
    """The host's answers about ``link.sandbox``'s session during one
    stream. One "not running" proves nothing: the state is a snapshot up to
    :data:`HOST_MAX_AGE_S` old (the first poll of a fresh start can predate
    the container), and a failed ``podman inspect`` reads as not running.
    :meth:`gone` holds once the answers said not running, with no running
    one between, over more than :data:`HOST_MAX_AGE_S`: two separate
    snapshots agree then. Stopping a healthy stream on one answer drops the
    player out of the game. A host that does not answer adds nothing.

    ``signed_in``: the last running answer named a login session whose Steam
    login landed; :meth:`settled` once that held for :data:`LOGIN_SETTLE_S`.
    A running answer without it ends the streak. ``first_frame``: that of
    the last running answer (None: the host does not say)."""

    def __init__(self, link: _Link) -> None:
        self.link = link
        self.seen_running = False
        self._first: float | None = None      # the streak of "not running" answers
        self._last = 0.0
        self._signed_in_at: float | None = None
        self.first_frame: bool | None = None

    @property
    def signed_in(self) -> bool:
        return self._signed_in_at is not None

    def settled(self) -> bool:
        return (self._signed_in_at is not None
                and self.link.clock() - self._signed_in_at >= LOGIN_SETTLE_S)

    def poll(self) -> bool | None:
        """Ask once: True running, False not running, None no answer."""
        try:
            session = self.link.api.state().get("session") or {}
        except (ApiError, HostUnreachable, Unauthorized):
            return None
        if session.get("running") and session.get("sandbox") == self.link.sandbox:
            self.seen_running = True
            self._first = None
            found = session.get("first_frame")
            self.first_frame = found if isinstance(found, bool) else None
            if not (session.get("login") and session.get("logged_in")):
                self._signed_in_at = None
            elif self._signed_in_at is None:
                self._signed_in_at = self.link.clock()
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
    the last failure line (:data:`_FAILURES`) that is no audio noise,
    ``no_video`` a stream that got no picture (:data:`_NO_VIDEO`),
    ``stale`` the server a saved entry was made for where ``server`` answers
    now (:data:`_UNEXPECTED`; any server when ``server`` is empty). Another
    server's name there is a stale entry at another address and stays out.
    The thread reads until the pipe closes and survives a failing stderr: a
    pipe nobody drains would block Moonlight."""

    def __init__(self, stream, server: str = "") -> None:
        self.torn_down = False
        self.error = ""
        self.failure = ""
        self.no_video = False
        self.stale = ""
        self._server = server.casefold()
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
            if _NO_VIDEO.search(line):
                self.no_video = True
            found = None if self.stale else _UNEXPECTED.search(line)
            if found and (not self._server or found[1].casefold() == self._server):
                self.stale = found[2][:_NAME_MAX]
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
