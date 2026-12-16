"""Moonlight control of the Deck client (client.moonlight) through fake
children: no Moonlight, flatpak or host is ever reached."""

import io
import os
import signal
import subprocess
import threading
import time
from pathlib import Path

import pytest

from podstage.client import moonlight

_REAL_KILL = os.kill                 # before the autouse fixture replaces it


class FakeProc:
    """A child that ends with ``returncode`` and prints ``out``/``err``.
    ``hang``: communicate with a timeout raises until a signal ends it.
    ``ignore_term``: only SIGKILL ends it."""

    def __init__(self, pid=100, returncode=0, out="", err="", hang=False, ignore_term=False):
        self.pid = pid
        self._rc = returncode
        self.out, self.err = out, err
        self.hang, self.ignore_term = hang, ignore_term
        self.ended = not hang
        self.returncode = returncode if self.ended else None
        self.signals: list[int] = []
        self.timeouts: list[float | None] = []
        self.stdout = io.StringIO(out)

    def communicate(self, timeout=None):
        self.timeouts.append(timeout)
        if not self.ended and timeout is not None:
            raise subprocess.TimeoutExpired("moonlight", timeout)
        return self.out, self.err

    def poll(self):
        return self.returncode

    def wait(self, timeout=None):
        return self.returncode

    def send_signal(self, sig):
        self.signals.append(sig)
        if sig == signal.SIGKILL or not self.ignore_term:
            self.ended, self.returncode = True, -sig

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return False


class FakeRun:
    """``run`` stand-in: ``run`` answers ``codes`` by verb, ``Popen`` hands
    out ``procs`` in order. Every argv is recorded."""

    def __init__(self, procs=(), codes=None):
        self.procs = list(procs)
        self.codes = codes or {}
        self.argvs: list[list[str]] = []
        self.kws: list[dict] = []

    def run(self, argv, **kw):
        self.argvs.append(argv)
        code = self.codes.get(argv[1], 0)
        if isinstance(code, BaseException):
            raise code
        return subprocess.CompletedProcess(argv, code)

    def Popen(self, argv, **kw):
        self.argvs.append(argv)
        self.kws.append(kw)
        proc = self.procs.pop(0)
        if isinstance(proc, BaseException):
            raise proc
        return proc


@pytest.fixture(autouse=True)
def _fake_proc_root(tmp_path, monkeypatch):
    """An empty process table: no test reads the real /proc or signals a
    real pid."""
    root = tmp_path / "proc"
    root.mkdir()
    monkeypatch.setattr(moonlight, "PROC", root)
    monkeypatch.setattr(moonlight.os, "kill", _no_kill)
    return root


def _no_kill(pid, sig):
    raise AssertionError(f"real kill({pid}, {sig})")


def _stat(pid, ppid, comm="moonlight", state="S", start=1000):
    # Fields 1-22 of proc(5) stat: starttime is field 22; the rest as in a real file.
    return (f"{pid} ({comm}) {state} {ppid} {pid} {pid} 0 -1 4194560 100 0 0 0 "
            f"1 1 0 0 20 0 1 0 {start} 1000000 100 0\n")


def _proc_entry(root, pid, ppid, comm="moonlight", state="S", start=1000):
    (root / str(pid)).mkdir(exist_ok=True)
    (root / str(pid) / "stat").write_text(_stat(pid, ppid, comm, state, start))


# -- find / install ------------------------------------------------------------

def test_find_prefers_the_flatpak():
    run = FakeRun(codes={"info": 0})
    assert moonlight.find(run=run, which=lambda _: "/usr/bin/moonlight") == \
        ["flatpak", "run", "com.moonlight_stream.Moonlight"]
    assert run.argvs == [["flatpak", "info", "com.moonlight_stream.Moonlight"]]


def test_find_falls_back_to_path_then_none():
    assert moonlight.find(run=FakeRun(codes={"info": 1}), which=lambda _: "/usr/bin/moonlight") \
        == ["/usr/bin/moonlight"]
    no_flatpak = FakeRun(codes={"info": FileNotFoundError("flatpak")})
    assert moonlight.find(run=no_flatpak, which=lambda _: None) is None


def test_install_adds_flathub_then_installs_and_forwards_lines():
    run = FakeRun(procs=[FakeProc(out="added\n"), FakeProc(out="Installing 1/1\nDone\n")])
    lines = []
    assert moonlight.install(lines.append, run=run) == moonlight.InstallResult(True, "", "Done")
    assert run.argvs == [
        ["flatpak", "remote-add", "--user", "--if-not-exists", "flathub",
         "https://dl.flathub.org/repo/flathub.flatpakrepo"],
        ["flatpak", "install", "--user", "-y", "flathub", "com.moonlight_stream.Moonlight"]]
    assert lines == ["added", "Installing 1/1", "Done"]


def test_install_stops_at_a_failed_step():
    run = FakeRun(procs=[FakeProc(returncode=1, out="no network\n")])
    assert moonlight.install(run=run).ok is False
    assert len(run.argvs) == 1


def test_install_without_flatpak_reports_no_flatpak():
    result = moonlight.install(run=FakeRun(procs=[FileNotFoundError("flatpak")]))
    assert result == moonlight.InstallResult(False, "no_flatpak", "")


def test_install_failure_keeps_the_last_line():
    out = "Looking for matches…\nerror: Unable to load summary from remote flathub\n\n"
    run = FakeRun(procs=[FakeProc(), FakeProc(returncode=1, out=out)])
    result = moonlight.install(run=run)
    assert result == moonlight.InstallResult(
        False, "failed", "error: Unable to load summary from remote flathub")


class BlockingProc(FakeProc):
    """An install that prints one line, then stays quiet until a signal
    ends it, like ``flatpak install`` on a stalled download."""

    def __init__(self):
        super().__init__(hang=True)
        self.gone = threading.Event()
        self.stdout = self._lines()

    def _lines(self):
        yield "Downloading 1/2\n"
        self.gone.wait(10)

    def send_signal(self, sig):
        super().send_signal(sig)
        self.gone.set()

    def wait(self, timeout=None):
        self.gone.wait(10)
        return self.returncode


def test_install_cancel_ends_the_running_step():
    cancel = threading.Event()
    proc = BlockingProc()
    run = FakeRun(procs=[proc])
    lines = []

    def on_line(line):
        lines.append(line)
        cancel.set()
    assert moonlight.install(on_line, run=run, cancel=cancel) == \
        moonlight.InstallResult(False, "cancelled", "Downloading 1/2")
    assert proc.signals[:1] == [signal.SIGTERM] and lines == ["Downloading 1/2"]
    assert len(run.argvs) == 1


def test_install_time_limit_ends_the_running_step():
    proc = BlockingProc()
    assert moonlight.install(run=FakeRun(procs=[proc]), timeout=0) == \
        moonlight.InstallResult(False, "failed", "Downloading 1/2")
    assert proc.signals[:1] == [signal.SIGTERM]


def test_install_cancelled_before_a_step_starts_nothing():
    cancel = threading.Event()
    cancel.set()
    run = FakeRun(procs=[FakeProc()])
    assert moonlight.install(run=run, cancel=cancel) == moonlight.InstallResult(False, "cancelled", "")
    assert run.argvs == []


# -- argv ----------------------------------------------------------------------

def test_stream_argv():
    assert moonlight.stream_argv(["m"], "192.0.2.10", 47989, 1280, 800, 60) == [
        "m", "stream", "192.0.2.10:47989", "Steam Big Picture",
        "--resolution", "1280x800", "--fps", "60", "--no-absolute-mouse"]


def test_stream_argv_desktop_pointer_is_absolute():
    # The negative form overrides an absolute mode saved in Moonlight's settings.
    assert moonlight.stream_argv(["m"], "192.0.2.10", 47989, 1280, 800, 60,
                                 pointer="desktop")[-1] == "--absolute-mouse"
    assert moonlight.stream_argv(["m"], "192.0.2.10", 47989, 1280, 800, 60,
                                 pointer="game")[-1] == "--no-absolute-mouse"


def test_pair_process_runs_pair_with_the_pin_as_a_child():
    proc = FakeProc(hang=True)
    run = FakeRun(procs=[proc])
    assert moonlight.pair_process(["m"], "192.0.2.10", 47989, "0420", run=run) is proc
    assert run.argvs == [["m", "pair", "192.0.2.10:47989", "--pin", "0420"]]
    # Its log is read: a stale host entry shows only there.
    assert run.kws[0]["stdout"] == subprocess.PIPE and run.kws[0]["stderr"] == subprocess.STDOUT


# -- unique_id -----------------------------------------------------------------

_FLATPAK_CMD = ["flatpak", "run", moonlight.FLATPAK_ID]


def _conf(home: Path, flatpak: bool, text: str) -> None:
    base = home / ".var/app" / moonlight.FLATPAK_ID / "config" if flatpak else home / ".config"
    path = base / "Moonlight Game Streaming Project" / "Moonlight.conf"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


def test_unique_id_reads_the_flatpak_config(tmp_path):
    _conf(tmp_path, True, "[General]\nlanguage=0\nuniqueid=9f8e7d6c5b4a392c\n\n[hosts]\n")
    assert moonlight.unique_id(_FLATPAK_CMD, tmp_path) == "9f8e7d6c5b4a392c"


def test_unique_id_reads_the_native_config(tmp_path):
    _conf(tmp_path, False, "[General]\nuniqueid=1A2B3C4D5E6F7A84\n")
    assert moonlight.unique_id(["/usr/bin/moonlight"], tmp_path) == "1A2B3C4D5E6F7A84"


def test_unique_id_prefers_the_config_of_the_command(tmp_path):
    _conf(tmp_path, True, "[General]\nuniqueid=1111111111111111\n")
    _conf(tmp_path, False, "[General]\nuniqueid=2222222222222222\n")
    assert moonlight.unique_id(_FLATPAK_CMD, tmp_path) == "1111111111111111"
    assert moonlight.unique_id(["moonlight"], tmp_path) == "2222222222222222"


def test_unique_id_falls_back_to_the_other_install(tmp_path):
    _conf(tmp_path, False, "[General]\nuniqueid=2222222222222222\n")
    assert moonlight.unique_id(_FLATPAK_CMD, tmp_path) == "2222222222222222"


def test_unique_id_is_empty_without_a_config(tmp_path):
    assert moonlight.unique_id(_FLATPAK_CMD, tmp_path) == ""
    _conf(tmp_path, True, "[General]\nlanguage=0\n")          # first run: no id yet
    assert moonlight.unique_id(_FLATPAK_CMD, tmp_path) == ""


@pytest.mark.parametrize("text", [
    "[General]\nuniqueid=9f8e7d6c5b4a392\n",                   # 15 digits
    "[General]\nuniqueid=9f8e7d6c5b4a392cd\n",                 # 17 digits
    "[General]\nuniqueid=9f8e7d6c5b4a392g\n",                  # not hex
    "[General]\nuniqueid=\"9f8e7d6c5b4a392c\"\n",
    "[General]\nuniqueid=\n",
    "[hosts]\nuniqueid=9f8e7d6c5b4a392c\n",                    # wrong section
])
def test_unique_id_rejects_a_malformed_value(tmp_path, text):
    _conf(tmp_path, True, text)
    assert moonlight.unique_id(_FLATPAK_CMD, tmp_path) == ""


def test_new_pin_is_four_digits(monkeypatch):
    assert all(len(p) == 4 and p.isdigit() for p in (moonlight.new_pin() for _ in range(50)))
    monkeypatch.setattr(moonlight.secrets, "randbelow", lambda n: 7)
    assert moonlight.new_pin() == "0007"


# -- is_paired -----------------------------------------------------------------

def _probe(proc):
    run = FakeRun(procs=[proc])
    result = moonlight.is_paired(["m"], "192.0.2.10", 47989, run=run)
    assert run.argvs == [["m", "list", "192.0.2.10:47989"]]
    assert run.kws[0]["errors"] == "replace"        # a stray byte stays a probe answer
    return result


def test_is_paired_runs_list_in_english(monkeypatch):
    # A translated "not paired" sentence would read as unreachable.
    monkeypatch.setenv("LANG", "de_DE.UTF-8")
    monkeypatch.setenv("LC_ALL", "de_DE.UTF-8")
    run = FakeRun(procs=[FakeProc(out="Steam Big Picture\n")])
    moonlight.is_paired(["m"], "192.0.2.10", 47989, run=run)
    env = run.kws[0]["env"]
    assert env["LC_ALL"] == "C.UTF-8" and env["LANGUAGE"] == "en"
    assert env["LANG"] == "de_DE.UTF-8"                # the rest of the environment stays


def test_is_paired_maps_exit_and_output():
    assert _probe(FakeProc(out="Steam Big Picture\n")) is True
    assert _probe(FakeProc(returncode=255, err="Computer 192.0.2.10 has not been paired\n")) is False
    assert _probe(FakeProc(returncode=1, err="Failed to connect to 192.0.2.10\n")) is None


def test_is_paired_reads_the_sentence_on_stdout_too():
    assert _probe(FakeProc(returncode=255, out="Computer 192.0.2.10 has not been paired. "
                           "Run 'moonlight pair' first\n")) is False


def test_is_paired_is_false_for_an_empty_app_list():
    # A pair whose success dialog was not confirmed: exit 0, no app.
    assert _probe(FakeProc(out="Loading app list...\n")) is False
    assert _probe(FakeProc(out="")) is False


def test_is_paired_is_none_without_moonlight():
    assert moonlight.is_paired(["m"], "192.0.2.10", 47989,
                               run=FakeRun(procs=[FileNotFoundError("m")])) is None


def test_is_paired_stops_a_hanging_list(monkeypatch):
    proc = FakeProc(hang=True)
    stopped = []
    monkeypatch.setattr(moonlight, "stop", stopped.append)
    run = FakeRun(procs=[proc])
    assert moonlight.is_paired(["m"], "192.0.2.10", 47989, timeout=1, run=run) is None
    assert stopped == [proc]
    # A survivor holding the pipe must not block the drain after stop.
    assert proc.timeouts[0] == 1 and proc.timeouts[1] is not None


# -- stop ----------------------------------------------------------------------

def _flatpak_tree(root):
    """flatpak run (100) -> bwrap (101) -> bwrap (102) -> moonlight (103);
    200 is an unrelated process."""
    _proc_entry(root, 1, 0, "systemd")
    _proc_entry(root, 100, 1, "flatpak")
    _proc_entry(root, 101, 100, "bwrap")
    _proc_entry(root, 102, 101, "bwrap")
    _proc_entry(root, 103, 102, "moonlight (qt)")
    _proc_entry(root, 200, 1, "other")


def test_descendants_are_deepest_first(_fake_proc_root):
    _flatpak_tree(_fake_proc_root)
    assert moonlight.descendants(100) == [(103, 1000), (102, 1000), (101, 1000)]
    assert moonlight.descendants(200) == []


def test_stop_ends_the_tree_below_the_flatpak_wrapper(_fake_proc_root):
    _flatpak_tree(_fake_proc_root)
    sent = []

    def kill(pid, sig):
        sent.append((pid, sig))
        (_fake_proc_root / str(pid) / "stat").unlink()
        (_fake_proc_root / str(pid)).rmdir()

    proc = FakeProc(pid=100, hang=True)
    moonlight.stop(proc, kill=kill, sleep=lambda s: None)
    assert sent == [(103, signal.SIGTERM), (102, signal.SIGTERM), (101, signal.SIGTERM)]
    assert proc.signals == [signal.SIGTERM]
    assert (_fake_proc_root / "200").exists()


def test_stop_kills_what_ignores_sigterm(_fake_proc_root):
    _flatpak_tree(_fake_proc_root)
    sent = []

    def kill(pid, sig):
        sent.append((pid, sig))
        if sig == signal.SIGKILL:
            (_fake_proc_root / str(pid) / "stat").write_text(_stat(pid, 1, "x", "Z"))

    proc = FakeProc(pid=100, hang=True)
    slept = []
    moonlight.stop(proc, grace=1.0, kill=kill, sleep=slept.append)
    assert [s for _, s in sent] == [signal.SIGTERM] * 3 + [signal.SIGKILL] * 3
    assert proc.returncode is not None
    assert len(slept) == 10                     # the grace period, then a zombie counts as gone


def test_stop_leaves_an_ended_child_alone(_fake_proc_root):
    _flatpak_tree(_fake_proc_root)
    proc = FakeProc(pid=100)
    moonlight.stop(proc, kill=_no_kill)
    assert proc.signals == []


def test_stop_never_signals_a_reused_pid(_fake_proc_root):
    _flatpak_tree(_fake_proc_root)
    sent = []

    def kill(pid, sig):
        sent.append((pid, sig))
        if pid == 103:
            # Moonlight ends; an unrelated process gets its pid at once.
            _proc_entry(_fake_proc_root, 103, 1, "editor", start=99999)
        else:
            (_fake_proc_root / str(pid) / "stat").unlink()
            (_fake_proc_root / str(pid)).rmdir()

    proc = FakeProc(pid=100, hang=True)
    slept = []
    moonlight.stop(proc, kill=kill, sleep=slept.append)
    assert sent == [(103, signal.SIGTERM), (102, signal.SIGTERM), (101, signal.SIGTERM)]
    assert slept == []                          # the new process does not hold the grace


def test_stop_skips_a_pid_reused_before_the_first_signal(_fake_proc_root, monkeypatch):
    _flatpak_tree(_fake_proc_root)
    read = moonlight.descendants

    def read_then_reuse(pid, proc_root=None):
        tree = read(pid, proc_root)
        _proc_entry(_fake_proc_root, 103, 1, "editor", start=99999)
        return tree

    monkeypatch.setattr(moonlight, "descendants", read_then_reuse)
    sent = []

    def kill(pid, sig):
        sent.append((pid, sig))
        (_fake_proc_root / str(pid) / "stat").unlink()
        (_fake_proc_root / str(pid)).rmdir()

    moonlight.stop(FakeProc(pid=100, hang=True), kill=kill, sleep=lambda s: None)
    assert (103, signal.SIGTERM) not in sent and len(sent) == 2


def test_stop_ends_a_real_tree_through_pidfds(monkeypatch):
    """A real shell with a real child: no Moonlight, no fake /proc."""
    monkeypatch.setattr(os, "kill", _REAL_KILL)
    proc = subprocess.Popen(["sh", "-c", "sleep 30 & wait"])
    try:
        deadline = time.monotonic() + 5
        while not (tree := moonlight.descendants(proc.pid, Path("/proc"))):
            assert time.monotonic() < deadline
            time.sleep(0.02)
        child, start = tree[0]
        moonlight.stop(proc, proc_root=Path("/proc"))
        assert proc.poll() is not None
        assert not moonlight._alive(child, start, Path("/proc"))
    finally:
        if proc.poll() is None:
            proc.kill()
        proc.wait()
