"""Moonlight on the Deck: find, install, probe, pair, stream, stop.

Every child goes through the injectable ``run`` (the ``subprocess`` module
or a stand-in with ``run`` and ``Popen``), so tests start no Moonlight.

Moonlight only shows a window as a foreground child of the client that
Steam launched; a detached start shows nothing in Gaming Mode and a pair
then never ends. The flatpak's ``flatpak run`` is a wrapper: Moonlight runs
below it inside bwrap, so ending the wrapper alone leaves Moonlight
running. :func:`stop` ends the whole process tree.
"""

import os
import re
import secrets
import shutil
import signal
import subprocess
import threading
import time
from collections.abc import Callable
from pathlib import Path
from typing import Any, NamedTuple

FLATPAK_ID = "com.moonlight_stream.Moonlight"
APP_NAME = "Steam Big Picture"
FLATHUB_REPO = "https://dl.flathub.org/repo/flathub.flatpakrepo"

# Read at call time; tests point it at a fake tree.
PROC = Path("/proc")

_CONF = Path("Moonlight Game Streaming Project", "Moonlight.conf")
_UNIQUE_ID = re.compile(r"[0-9a-fA-F]{16}")

# Bound of the whole Flathub install (runtime plus app, a few hundred MB).
INSTALL_TIMEOUT = 3600.0
_INSTALL_GRACE_S = 5.0

_NOT_PAIRED = "not been paired"
# Moonlight translates its command-line messages: under a German locale the
# sentence above never appears and an unpaired host reads as unreachable, so
# the pairing offer is silently skipped. ``list`` therefore runs in English.
_ENGLISH = {"LC_ALL": "C.UTF-8", "LANGUAGE": "en"}
_DRAIN_S = 2.0


def find(run: Any = subprocess, which: Callable[[str], str | None] = shutil.which) -> list[str] | None:
    """The command that starts Moonlight: the flatpak when installed, else
    a ``moonlight`` on ``PATH``, else None."""
    try:
        if run.run(["flatpak", "info", FLATPAK_ID], capture_output=True,
                   check=False).returncode == 0:
            return ["flatpak", "run", FLATPAK_ID]
    except OSError:
        pass
    path = which("moonlight")
    return [path] if path else None


class InstallResult(NamedTuple):
    """``reason``: ``""`` for a success, ``no_flatpak`` (no ``flatpak`` on
    ``PATH``), ``failed`` (a step failed or ran out of time) or
    ``cancelled``. ``line``: the last non-empty output line, the only
    trace of why flatpak failed."""
    ok: bool
    reason: str
    line: str


def install(on_line: Callable[[str], None] | None = None, run: Any = subprocess,
            cancel: threading.Event | None = None, timeout: float = INSTALL_TIMEOUT) -> InstallResult:
    """Install the flatpak from Flathub for this user. ``on_line`` gets each
    output line. Not ok when flatpak is missing, a step fails, ``cancel``
    is set or the whole install takes longer than ``timeout`` seconds: the
    running step is ended then (SIGTERM, SIGKILL after
    :data:`_INSTALL_GRACE_S`). A stalled download prints nothing, so a
    check between lines alone would never fire."""
    steps = (["flatpak", "remote-add", "--user", "--if-not-exists", "flathub", FLATHUB_REPO],
             ["flatpak", "install", "--user", "-y", "flathub", FLATPAK_ID])
    deadline = time.monotonic() + timeout
    last = ""
    for argv in steps:
        if cancel is not None and cancel.is_set():
            return InstallResult(False, "cancelled", last)
        try:
            proc = run.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        except FileNotFoundError:
            return InstallResult(False, "no_flatpak", last)
        except OSError as exc:
            return InstallResult(False, "failed", str(exc))
        ended, stopped = threading.Event(), threading.Event()
        watch = threading.Thread(target=_watch_install,
                                 args=(proc, cancel, deadline, ended, stopped), daemon=True)
        watch.start()
        try:
            with proc:
                for line in proc.stdout:
                    line = line.rstrip("\n")
                    if line.strip():
                        last = line.strip()
                    if on_line is not None:
                        on_line(line)
                code = proc.wait()
        finally:
            ended.set()
            watch.join()
        if stopped.is_set():
            cancelled = cancel is not None and cancel.is_set()
            return InstallResult(False, "cancelled" if cancelled else "failed", last)
        if code != 0:
            return InstallResult(False, "failed", last)
    return InstallResult(True, "", last)


def _watch_install(proc, cancel: threading.Event | None, deadline: float,
                   ended: threading.Event, stopped: threading.Event) -> None:
    """End ``proc`` once ``cancel`` is set or ``deadline`` passed, unless it
    ``ended`` first. flatpak runs unsandboxed: the process is the step."""
    while not ended.wait(0.2 if time.monotonic() < deadline else 0):
        if (cancel is not None and cancel.is_set()) or time.monotonic() >= deadline:
            stopped.set()
            proc.send_signal(signal.SIGTERM)
            if not ended.wait(_INSTALL_GRACE_S):
                proc.send_signal(signal.SIGKILL)
            return


def is_paired(cmd: list[str], address: str, port: int, timeout: float = 15,
              run: Any = subprocess) -> bool | None:
    """Whether this Moonlight is paired with the host at ``address:port``.

    True: ``list`` exits 0 and names :data:`APP_NAME`. A pair whose success
    dialog was never confirmed also exits 0 but lists no app; that is False,
    like a non-zero exit saying ``not been paired``. None: no answer
    (unreachable, timeout, Moonlight missing). A ``list`` past ``timeout``
    is ended with :func:`stop`.
    """
    try:
        proc = run.Popen(cmd + ["list", f"{address}:{port}"], stdout=subprocess.PIPE,
                         stderr=subprocess.PIPE, text=True, errors="replace",
                         env={**os.environ, **_ENGLISH})
    except OSError:
        return None
    try:
        out, err = proc.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        stop(proc)
        try:
            # Bounded: a survivor still holding the pipe would block for good.
            proc.communicate(timeout=_DRAIN_S)
        except subprocess.TimeoutExpired:
            pass
        return None
    if proc.returncode == 0:
        return any(line.strip() == APP_NAME for line in out.splitlines())
    # Measured: the sentence comes on stdout; stderr is checked as well.
    return False if _NOT_PAIRED in out + err else None


def pair_process(cmd: list[str], address: str, port: int, pin: str, run: Any = subprocess):
    """Start ``pair`` with ``pin`` as a child of this process (see the
    module note). It saves the pairing and exits only once the user
    confirms Moonlight's success dialog. Its log comes on ``stdout`` (stderr
    merged), which the caller must drain: a full pipe blocks Moonlight."""
    return run.Popen(cmd + ["pair", f"{address}:{port}", "--pin", pin],
                     stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                     errors="replace")


def unique_id(cmd: list[str], home: Path | None = None) -> str:
    """The id this Moonlight sends the host (``uniqueid`` under
    ``[General]`` in Moonlight.conf), random per install. moonshine takes a
    PIN only for the id of the waiting request. The config of the install
    ``cmd`` starts is read first, the other one after it. Moonlight writes
    the id on its first run: empty before that, and when the value is not
    16 hex digits."""
    base = Path.home() if home is None else home
    flatpak = base / ".var" / "app" / FLATPAK_ID / "config" / _CONF
    native = base / ".config" / _CONF
    for path in (flatpak, native) if FLATPAK_ID in cmd else (native, flatpak):
        value = _general_value(path, "uniqueid")
        if value is not None:
            return value if _UNIQUE_ID.fullmatch(value) else ""
    return ""


def _general_value(path: Path, key: str) -> str | None:
    """``key`` in the ``[General]`` section of a QSettings INI file; None
    when the file or the key is missing."""
    try:
        text = path.read_text(errors="replace")
    except OSError:
        return None
    section = ""
    for line in text.splitlines():
        line = line.strip()
        if line.startswith("[") and line.endswith("]"):
            section = line[1:-1]
        elif section == "General" and "=" in line:
            name, _, value = line.partition("=")
            if name.strip() == key:
                return value.strip()
    return None


def stream_argv(cmd: list[str], address: str, port: int, width: int, height: int,
                fps: int, pointer: str = "game") -> list[str]:
    """``pointer`` ``desktop`` streams Moonlight's absolute mouse
    ("optimize mouse for remote desktop"), ``game`` the relative one. Both
    are passed: the flag overrides the mode saved in Moonlight.conf
    (``mouseacceleration``) for this run only; the command line does not
    save it."""
    mouse = "--absolute-mouse" if pointer == "desktop" else "--no-absolute-mouse"
    return cmd + ["stream", f"{address}:{port}", APP_NAME,
                  "--resolution", f"{width}x{height}", "--fps", str(fps), mouse]


def new_pin() -> str:
    return f"{secrets.randbelow(10000):04d}"


def _stat(pid: int | str, root: Path) -> tuple[str, int, int] | None:
    """``(state, ppid, starttime)`` of ``pid``, None when it is gone.
    starttime (field 22, clock ticks since boot) tells a reused pid apart."""
    try:
        stat = (root / str(pid) / "stat").read_text()
    except OSError:
        return None
    # comm may hold spaces and parentheses; the fields after it do not.
    fields = stat.rpartition(")")[2].split()
    try:
        return fields[0], int(fields[1]), int(fields[19])
    except (IndexError, ValueError):
        return None


def descendants(pid: int, proc_root: Path | None = None) -> list[tuple[int, int]]:
    """``(pid, starttime)`` of every process below ``pid``, deepest first,
    from one read of the process table."""
    root = PROC if proc_root is None else proc_root
    children: dict[int, list[int]] = {}
    starts: dict[int, int] = {}
    for entry in root.iterdir():
        if entry.name.isdigit() and (st := _stat(entry.name, root)):
            children.setdefault(st[1], []).append(int(entry.name))
            starts[int(entry.name)] = st[2]
    order: list[int] = []
    queue = [pid]
    while queue:
        for child in sorted(children.get(queue.pop(0), [])):
            if child not in order and child != pid:
                order.append(child)
                queue.append(child)
    return [(p, starts[p]) for p in reversed(order)]


def _alive(pid: int, start: int, root: Path) -> bool:
    """``pid`` is still the process read into the tree and not a zombie."""
    st = _stat(pid, root)
    return st is not None and st[2] == start and st[0] != "Z"


def _send(pid: int, start: int, sig: int, root: Path,
          kill: Callable[[int, int], None] | None) -> None:
    """Signal ``pid`` only while it is the process read into the tree. A
    pidfd pins one process: checked after the open, a pid reused before it
    fails the check, and the signal cannot reach a later reuse. Without
    pidfds (or with ``kill`` injected) a reuse between check and signal
    remains possible."""
    if kill is None and hasattr(os, "pidfd_open"):
        try:
            fd = os.pidfd_open(pid)
        except ProcessLookupError:
            return
        except OSError:
            pass                        # no pidfd support: check and kill
        else:
            try:
                if _alive(pid, start, root):
                    signal.pidfd_send_signal(fd, sig)
            except (ProcessLookupError, PermissionError):
                pass
            finally:
                os.close(fd)
            return
    if not _alive(pid, start, root):
        return
    try:
        (os.kill if kill is None else kill)(pid, sig)
    except (ProcessLookupError, PermissionError):
        pass


def stop(proc, grace: float = 3.0, *, proc_root: Path | None = None,
         kill: Callable[[int, int], None] | None = None,
         sleep: Callable[[float], None] = time.sleep) -> None:
    """End ``proc`` and every process below it: SIGTERM, then SIGKILL to
    what is left after ``grace`` seconds. The tree is read before the first
    signal; a wrapper that ends first would orphan Moonlight out of it. For
    the same reason nothing is done once ``proc`` has ended: what ran below
    it is no longer in its tree. A pid that no longer carries the start time
    it had when the tree was read is never signalled (see :func:`_send`).
    ``kill`` replaces the pidfd signal in tests."""
    if proc.poll() is not None:
        return
    root = PROC if proc_root is None else proc_root
    tree = descendants(proc.pid, root)
    steps = max(1, round(grace / 0.1))
    for sig in (signal.SIGTERM, signal.SIGKILL):
        for pid, start in tree:
            _send(pid, start, sig, root, kill)
        if proc.poll() is None:
            try:
                proc.send_signal(sig)
            except ProcessLookupError:
                pass
        for _ in range(steps):
            if proc.poll() is not None and not any(_alive(p, t, root) for p, t in tree):
                return
            sleep(0.1)
