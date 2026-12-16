"""The Deck client's connect flow (client.flow) against a scripted host,
scripted Moonlight children and a virtual clock."""

import signal
import subprocess
import threading
import time

import pytest

from podstage.client import flow, moonlight
from podstage.client.api import ApiError, HostUnreachable, Unauthorized

PAIRED = (0, "Steam Big Picture\n", "")
UNPAIRED = (255, "Computer 192.0.2.10 has not been paired. Run 'moonlight pair' first\n", "")
DOWN = (1, "", "Failed to connect to 192.0.2.10\n")

_LOCAL_ADDRESS = flow.local_address         # before the autouse fixture replaces it


class Clock:
    def __init__(self) -> None:
        self.now = 0.0
        self.slept: list[float] = []

    def __call__(self) -> float:
        return self.now

    def sleep(self, s: float) -> None:
        self.slept.append(s)
        self.now += s


class Output:
    """A child's output on the virtual clock: ``(at, line)`` pairs, each
    line readable once the clock reached ``at`` seconds after the start.
    :meth:`settle` returns once the reader took every line due."""

    def __init__(self, clock, lines=()) -> None:
        self.clock, self.start = clock, clock.now
        self.lines = list(lines)
        self.asked = 0
        self.lock = threading.Lock()

    def __iter__(self):
        return self

    def __next__(self) -> str:
        with self.lock:
            self.asked += 1
            index = self.asked - 1
        if index >= len(self.lines):
            raise StopIteration
        at, line = self.lines[index]
        while self.clock.now - self.start < at:
            time.sleep(0.001)
        return line

    def settle(self) -> None:
        due = sum(1 for at, _ in self.lines if self.clock.now - self.start >= at)
        end = time.monotonic() + 2.0
        while self.asked <= due and time.monotonic() < end:
            time.sleep(0.001)


class Proc:
    """A Moonlight child on the virtual clock. ``list`` ends at once;
    ``pair`` ends ``ends_after`` seconds after its start (None: only a
    signal ends it); ``stream`` runs ``ends_after`` seconds in ``wait``
    (None: until a signal); an exception there is raised by ``wait``.
    ``output`` is the stream's :class:`Output`. A signal is recorded in
    ``calls`` as ``signal``."""

    pid = 5_000_000                 # above PID_MAX_LIMIT: never a real process

    def __init__(self, clock, calls, ends_after=0.0, result=(0, "", ""), output=()) -> None:
        self.clock, self.calls = clock, calls
        self.raises = ends_after if isinstance(ends_after, BaseException) else None
        self.end = None if ends_after is None or self.raises else clock.now + ends_after
        self.returncode, self.out, self.err = result[0], result[1], result[2]
        self.signals: list[int] = []
        self.stdout = Output(clock, output)

    def poll(self):
        if self.end is not None and self.clock.now >= self.end:
            return self.returncode
        return None

    def wait(self, timeout=None):
        if self.raises is not None:
            raise self.raises
        if timeout is not None and (self.end is None or self.end > self.clock.now + timeout):
            self.clock.now += timeout
            self.stdout.settle()
            raise subprocess.TimeoutExpired("moonlight", timeout)
        if self.end is not None:
            self.clock.now = max(self.clock.now, self.end)
        self.stdout.settle()
        return self.returncode

    def communicate(self, timeout=None):
        return self.out, self.err

    def send_signal(self, sig):
        self.signals.append(sig)
        self.calls.append("signal")
        self.end, self.returncode = self.clock.now, -sig


class FakeRun:
    """``run`` stand-in for Moonlight ``["m", <verb>, ...]``: ``lists`` are
    the answers of each ``list``, ``pairs`` the run time of each ``pair``
    (an exception: Popen raises it; a pair: run time and :class:`Output`
    lines), ``streams`` the run time of each ``stream`` (a pair as for
    ``pairs``)."""

    def __init__(self, calls, clock, lists=(), pairs=(), streams=()) -> None:
        self.calls, self.clock = calls, clock
        self.lists, self.pairs, self.streams = list(lists), list(pairs), list(streams)
        self.argvs: list[list[str]] = []
        self.procs: list[Proc] = []

    def Popen(self, argv, **kw):
        verb = argv[1]
        self.calls.append(verb)
        self.argvs.append(argv)
        if verb == "list":
            proc = Proc(self.clock, self.calls, result=self.lists.pop(0))
        elif verb == "pair":
            ends = self.pairs.pop(0)
            if isinstance(ends, BaseException):
                raise ends
            ends, output = ends if isinstance(ends, tuple) else (ends, ())
            proc = Proc(self.clock, self.calls, ends_after=ends, output=output)
        else:
            ends = self.streams.pop(0)
            ends, output = ends if isinstance(ends, tuple) else (ends, ())
            proc = Proc(self.clock, self.calls, ends_after=ends, output=output)
        self.procs.append(proc)
        return proc

    def run(self, argv, **kw):
        raise AssertionError(f"unexpected run {argv}")


class FakeApi:
    base = "http://192.0.2.10:47800"

    def __init__(self, calls, *, running=None, blockers=(), start_errors=(), job="done",
                 job_blockers=(), backend="sunshine", addresses=("192.0.2.99", "192.0.2.10"),
                 pairings=(), pair=(True,), connect_error=None, wait_error=None,
                 clock=None, ends_at=None, state_error=None, script=None,
                 login_session=False, logged_in_at=None, first_frame_at=None) -> None:
        self.calls = calls
        # The session's first frame lands at ``first_frame_at`` on ``clock``;
        # None: a host that does not say.
        self.first_frame_at = first_frame_at
        self.running = running
        # The running session is a streamed login (a login job sets it, a
        # finish_login job clears it); its Steam login lands at
        # ``logged_in_at`` on ``clock``.
        self.login_session, self.logged_in_at = login_session, logged_in_at
        self.kind = ""
        # (code, regular): a finish_login job fails with ``code``; ``regular``:
        # this sandbox's regular session runs afterwards.
        self.job_failure: tuple[str, bool] | None = None
        # The session stops at ``ends_at`` on ``clock``; past the start
        # ``state`` raises ``state_error`` when set. ``script(now)``, when
        # set, answers the polls after the first instead: the sandbox the
        # host names as running (None: none), a stale or flaky snapshot.
        self.clock, self.ends_at, self.state_error = clock, ends_at, state_error
        self.script = script
        self.blockers = list(blockers)
        self.start_errors = list(start_errors)
        self.job_state, self.job_blockers = job, list(job_blockers)
        self.job_log: list[str] = []
        self.job_error = "boom"
        self.backend, self.addresses = backend, list(addresses)
        self.pairings_script = list(pairings)
        self.pair_script = list(pair)
        self.connect_error, self.wait_error = connect_error, wait_error
        self.starts: list[dict] = []
        self.posted: list[tuple[str, str]] = []
        self.client_ids: list[str] = []

    def state(self):
        self.calls.append("state")
        if self.ends_at is not None and self.clock.now >= self.ends_at:
            self.running = None
        if self.state_error is not None and self.calls.count("state") > 1:
            raise self.state_error
        if self.script is not None and self.calls.count("state") > 1:
            named = self.script(self.clock.now)
            return {"session": {"running": named is not None, "sandbox": named}}
        login = self.running is not None and self.login_session
        logged_in = (login and self.logged_in_at is not None
                     and self.clock.now >= self.logged_in_at)
        session = {"running": self.running is not None, "sandbox": self.running,
                   "login": login, "logged_in": logged_in}
        if self.first_frame_at is not None and self.running is not None:
            session["first_frame"] = self.clock.now >= self.first_frame_at
        return {"session": session}

    def check(self, sandbox, **answers):
        self.calls.append("check")
        return self.blockers

    def start(self, sandbox, **answers):
        self.kind = "start"
        return self._start("start", sandbox, answers, "job-1")

    def login(self, sandbox, **answers):
        self.kind = "login"
        return self._start("login", sandbox, answers, "job-2")

    def finish_login(self, sandbox, **answers):
        self.kind = "finish_login"
        return self._start("finish_login", sandbox, answers, "job-3")

    def _start(self, verb, sandbox, answers, job):
        self.calls.append(verb)
        self.starts.append(answers)
        self.starting = sandbox
        if self.start_errors:
            raise self.start_errors.pop(0)
        return job

    def wait_job(self, job, on_update=None, poll=1.0, timeout=600):
        self.calls.append("wait_job")
        if self.wait_error:
            raise self.wait_error
        on_update({"state": "running", "progress": {"step": "provision"}})
        if self.job_failure is not None and self.kind == "finish_login":
            # Another front end won the race inside this job.
            code, regular = self.job_failure
            self.login_session = False
            self.running = self.starting if regular else None
            final = {"state": "failed", "blockers": [], "error": "replaced", "code": code}
            on_update(final)
            return final
        final = {"state": self.job_state, "blockers": self.job_blockers, "error": self.job_error}
        if self.job_log:
            final["log"] = list(self.job_log)
        on_update(final)
        if self.job_state == "done":
            self.running = self.starting
            self.login_session = self.kind == "login"
        return final

    def connect(self, sandbox):
        self.calls.append("connect")
        if self.connect_error:
            raise self.connect_error
        return {"name": "living-room-pc-deck", "addresses": self.addresses, "port": 47989,
                "app": "Steam Big Picture", "backend": self.backend, "web_port": 47990}

    def pairings(self, sandbox):
        self.calls.append("pairings")
        return self.pairings_script.pop(0) if len(self.pairings_script) > 1 else self.pairings_script[0]

    def pair(self, sandbox, pin, pairing_id="", client_id=""):
        self.calls.append("api_pair")
        self.posted.append((pin, pairing_id))
        self.client_ids.append(client_id)
        step = self.pair_script.pop(0)
        if isinstance(step, BaseException):
            raise step
        return step


class FakeUi:
    def __init__(self, calls, answers=None, resolution: str | None = "1280x800@60") -> None:
        self.calls = calls
        self.answers = answers or {}
        self.resolution = resolution
        self.statuses: list[tuple[str, dict]] = []
        self.asked: list[str] = []
        self.offered: list[list[str]] = []
        self.pins: list[str] = []
        self.jobs: list[dict] = []
        self.cancelled = lambda: False

    def ui(self) -> flow.Ui:
        return flow.Ui(status=self.status, ask=self.ask, pick_resolution=self.pick,
                       show_pin=self.pins.append, hide_window=lambda: self.calls.append("hide"),
                       show_window=lambda: self.calls.append("show"), job=self.jobs.append,
                       cancelled=lambda: self.cancelled())

    def status(self, key, **vars):
        assert key in flow.STATUS_KEYS
        self.statuses.append((key, vars))

    def ask(self, key, **vars):
        self.asked.append(key)
        return self.answers[key]

    def pick(self, presets):
        self.offered.append(presets)
        return self.resolution

    def status_keys(self) -> list[str]:
        return [k for k, _ in self.statuses]


@pytest.fixture(autouse=True)
def _no_real_processes(tmp_path, monkeypatch):
    """No /proc walk or signal reaches a real process; no socket opens;
    no real Moonlight.conf is read."""
    root = tmp_path / "proc"
    root.mkdir()
    monkeypatch.setattr(moonlight, "PROC", root)
    monkeypatch.setenv("HOME", str(tmp_path / "home"))

    def no_kill(pid, sig):
        raise AssertionError(f"real kill({pid}, {sig})")

    monkeypatch.setattr(moonlight.os, "kill", no_kill)
    monkeypatch.setattr(flow, "local_address", lambda address: "192.0.2.50")


class World:
    def __init__(self, *, lists=(PAIRED,), pairs=(), streams=(600,), answers=None,
                 resolution: str | None = "1280x800@60", **api) -> None:
        self.calls: list[str] = []
        self.clock = Clock()
        self.api = FakeApi(self.calls, clock=self.clock, **api)
        self.run = FakeRun(self.calls, self.clock, lists, pairs, streams)
        self.ui = FakeUi(self.calls, answers, resolution)

    def connect(self, **kw) -> str:
        return flow.connect(self.api, "deck", self.ui.ui(), cmd=["m"], run=self.run,
                            sleep=self.clock.sleep, clock=self.clock, **kw)

    def verbs(self, name) -> int:
        return self.calls.count(name)

    def squeezed(self) -> list[str]:
        """``calls`` with each run of ``state`` polls as one."""
        return [c for i, c in enumerate(self.calls)
                if not (c == "state" and i and self.calls[i - 1] == "state")]


# -- start ---------------------------------------------------------------------

def test_ready_and_paired_streams_and_returns():
    w = World()
    assert w.connect() == "returned"
    # The host is asked while Moonlight streams; a long quit asks nothing after.
    assert w.squeezed() == ["state", "check", "start", "wait_job", "connect", "list",
                            "hide", "stream", "state", "show"]
    assert w.run.argvs[-1] == ["m", "stream", "192.0.2.10:47989", "Steam Big Picture",
                               "--resolution", "1280x800", "--fps", "60", "--no-absolute-mouse"]
    assert [j["state"] for j in w.ui.jobs] == ["running", "done"]


def test_stream_uses_the_device_screen_mode():
    w = World()
    w.connect(screen=(1920, 1080, 90))
    assert w.run.argvs[-1][-5:-1] == ["--resolution", "1920x1080", "--fps", "90"]


def test_stream_uses_the_pointer_mode():
    w = World()
    w.connect(pointer="desktop")
    assert w.run.argvs[-1][-1] == "--absolute-mouse"


def test_desktop_steam_declined_starts_nothing():
    w = World(blockers=[{"code": "desktop_steam", "overridable": True}],
              answers={"desktop_steam": False})
    assert w.connect() == "cancelled"
    assert w.ui.asked == ["desktop_steam"]
    assert "start" not in w.calls


def test_desktop_steam_accepted_confirms_on_start():
    w = World(blockers=[{"code": "desktop_steam", "overridable": True}],
              answers={"desktop_steam": True})
    assert w.connect() == "returned"
    assert w.api.starts == [{"confirm_desktop_steam": True}]


def test_always_close_answer_is_sent():
    w = World(blockers=[{"code": "desktop_steam", "overridable": True}],
              answers={"desktop_steam": flow.ALWAYS})
    assert w.connect() == "returned"
    assert w.api.starts == [{"confirm_desktop_steam": True,
                             "always_close_desktop_steam": True}]


def test_always_close_is_not_taken_for_the_account_question():
    w = World(blockers=[{"code": "desktop_steam_account", "overridable": True}],
              answers={"desktop_steam_account": flow.ALWAYS})
    assert w.connect() == "returned"
    assert w.api.starts == [{"confirm_desktop_steam": True}]


def test_desktop_steam_account_accepted_closes_desktop_steam():
    w = World(blockers=[{"code": "desktop_steam_account", "overridable": True}],
              answers={"desktop_steam_account": True})
    assert w.connect() == "returned"
    assert w.ui.asked == ["desktop_steam_account"]
    assert w.api.starts == [{"confirm_desktop_steam": True}]


def test_login_desktop_steam_account_is_not_asked():
    """The streamed login has no answer to it: the flow stops, asks nothing."""
    late = ApiError(409, "blocked", blockers=[{"code": "desktop_steam_account",
                                               "overridable": False}])
    w = World(start_errors=[late], answers={"desktop_steam_account": True})
    assert w.connect(login=True) == "blocked"
    assert w.ui.asked == [] and w.api.starts == [{}]


def test_overridable_blockers_set_their_fields():
    w = World(blockers=[{"code": "sandbox_steam_open"}, {"code": "resolution_needed"},
                        {"code": "host_lock", "detail": "Example Game is running"}],
              answers={"sandbox_steam_open": True, "host_lock": True}, resolution="1920x1080@60")
    assert w.connect() == "returned"
    assert w.api.starts == [{"close_sandbox_steam": True, "resolution": "1920x1080@60",
                             "force": True}]
    assert w.ui.offered[0][0] == "1280x800@60"


def test_no_resolution_picked_cancels():
    w = World(blockers=[{"code": "resolution_needed"}], resolution=None)
    assert w.connect() == "cancelled"
    assert "start" not in w.calls


def test_no_login_is_blocked_without_a_start():
    w = World(blockers=[{"code": "no_login"}, {"code": "desktop_steam"}],
              answers={"desktop_steam": True})
    assert w.connect() == "blocked"
    assert "start" not in w.calls and w.ui.asked == []
    assert w.ui.statuses == [("blocked", {"code": "no_login"})]


def test_a_gate_that_comes_up_at_start_is_asked_then_started_again():
    late = ApiError(409, "blocked", blockers=[{"code": "desktop_steam"}])
    w = World(start_errors=[late], answers={"desktop_steam": True})
    assert w.connect() == "returned"
    assert w.api.starts == [{}, {"confirm_desktop_steam": True}]


def test_a_gate_that_stays_after_its_answer_is_blocked():
    again = ApiError(409, "blocked", blockers=[{"code": "desktop_steam"}])
    w = World(blockers=[{"code": "desktop_steam"}], start_errors=[again],
              answers={"desktop_steam": True})
    assert w.connect() == "blocked"
    assert w.verbs("start") == 1


def test_busy_job_lane_is_blocked():
    w = World(start_errors=[ApiError(409, "busy", job="job-0")])
    assert w.connect() == "blocked"
    assert w.ui.statuses[-1] == ("blocked", {"code": "busy"})


def test_a_job_that_is_not_done_is_blocked():
    w = World(job="failed")
    assert w.connect() == "blocked"
    assert w.ui.statuses[-1] == ("start_failed", {"error": "boom"})
    assert "connect" not in w.calls
    w = World(job="blocked", job_blockers=[{"code": "image_missing"}])
    assert w.connect() == "blocked"
    assert w.ui.statuses[-1] == ("blocked", {"code": "image_missing"})


def test_a_failed_job_names_its_last_log_line():
    w = World(job="failed")
    w.api.job_log = ["[podstage] provisioned: 3 games, 0 steam tools", "x" * 300]
    assert w.connect() == "blocked"
    assert w.ui.statuses[-1] == ("start_failed", {"error": "boom", "log": "x" * flow._LOG_LINE_MAX})


def test_a_failed_job_skips_a_log_line_its_error_holds():
    w = World(job="failed")
    w.api.job_log = ["ERROR moonshine::webserver: Failed to bind"]
    w.api.job_error = "the session container exited: ERROR moonshine::webserver: Failed to bind"
    assert w.connect() == "blocked"
    assert w.ui.statuses[-1] == ("start_failed", {"error": w.api.job_error})


@pytest.mark.parametrize("log, step", [
    (["[podstage] provisioned: 71 games, 10 steam tools, 18 custom compat tools",
      "[podstage] 8 compat mapping(s) kept, host value not applied"], ("library", {"games": 71})),
    (["[podstage] provisioned: 1 games, 0 steam tools"], ("library", {"games": 1})),
    (["Launching isolated Steam under HOME=/tmp/x …", "anything else"], ("", {})),
    ([], ("", {})),
])
def test_job_step_names_known_phases_only(log, step):
    assert flow.job_step({"state": "running", "log": log}) == step


def test_job_step_is_empty_once_the_job_ended():
    log = ["[podstage] provisioned: 71 games, 10 steam tools"]
    assert flow.job_step({"state": "done", "log": log}) == ("", {})
    assert flow.job_step(None) == ("", {})


def test_running_session_of_this_sandbox_skips_the_start():
    w = World(running="deck")
    assert w.connect() == "returned"
    assert "check" not in w.calls and "start" not in w.calls
    assert w.calls[:3] == ["state", "connect", "list"]


def test_running_session_of_another_sandbox_is_blocked():
    w = World(running="tv")
    assert w.connect() == "blocked"
    assert w.calls == ["state"]
    assert w.ui.statuses == [("blocked", {"code": "other_session"})]


def test_login_submits_the_login_without_a_check_then_connects():
    w = World(lists=[UNPAIRED, PAIRED], pairs=[5.0], pairings=[[{"id": "r1", "address": "192.0.2.50"}]])
    assert w.connect(login=True) == "returned"
    assert w.calls[:3] == ["state", "login", "wait_job"]
    assert "check" not in w.calls and "start" not in w.calls
    assert ("login", {}) in w.ui.statuses
    assert w.verbs("pair") == 1 and w.verbs("stream") == 1


def test_login_gates_arrive_as_the_refusal_and_are_asked():
    late = ApiError(409, "blocked", blockers=[{"code": "desktop_steam"}])
    w = World(start_errors=[late], answers={"desktop_steam": True})
    assert w.connect(login=True) == "returned"
    assert w.api.starts == [{}, {"confirm_desktop_steam": True}]


def test_login_retry_joins_the_running_session_of_this_sandbox():
    w = World(running="deck")
    assert w.connect(login=True) == "returned"
    assert "login" not in w.calls and "check" not in w.calls
    assert w.calls[:3] == ["state", "connect", "list"]


def test_login_with_another_sandboxs_session_is_blocked():
    w = World(running="tv")
    assert w.connect(login=True) == "blocked"
    assert w.calls == ["state"]
    assert w.ui.statuses == [("blocked", {"code": "other_session"})]


def test_login_stream_continues_into_the_library():
    """The login lands 4 s into the stream; once it held for the settle
    delay the flow ends Moonlight, finishes the login and streams the
    library session without pairing again."""
    w = World(lists=[PAIRED, PAIRED], streams=[None, 600], logged_in_at=4.0)
    assert w.connect(login=True) == "returned"
    first, second = [p for p, argv in zip(w.run.procs, w.run.argvs) if argv[1] == "stream"]
    assert first.signals == [signal.SIGTERM] and second.signals == []
    assert 4 + flow.LOGIN_SETTLE_S <= first.end <= 4 + flow.LOGIN_SETTLE_S + flow.STREAM_POLL_S
    assert w.verbs("finish_login") == 1 and w.verbs("login") == 1
    # The library session is probed before its stream: no pairing.
    assert w.verbs("stream") == 2 and w.verbs("pair") == 0 and w.verbs("list") == 2
    assert w.calls.index("signal") < w.calls.index("finish_login") < (
        len(w.calls) - w.calls[::-1].index("list") - 1)
    keys = w.ui.status_keys()
    assert keys.index("login") < keys.index("login_done")
    assert "session_ended" not in keys


def test_login_quit_after_sign_in_finishes_without_reconnect():
    w = World(streams=[9.0], logged_in_at=4.0)
    assert w.connect(login=True) == "returned"
    assert w.verbs("finish_login") == 1 and w.verbs("stream") == 1
    assert w.run.procs[-1].signals == []
    assert "login_done" in w.ui.status_keys() and w.api.login_session is False


def test_login_stream_without_login_does_not_finish():
    w = World(streams=[600])
    assert w.connect(login=True) == "returned"
    assert w.verbs("finish_login") == 0 and w.verbs("stream") == 1
    assert w.run.procs[-1].signals == [] and "login_done" not in w.ui.status_keys()


def test_finish_login_gates_are_asked_like_a_start():
    late = ApiError(409, "blocked", blockers=[{"code": "desktop_steam", "overridable": True}])
    w = World(lists=[PAIRED, PAIRED], streams=[None, 600], logged_in_at=4.0,
              answers={"desktop_steam": flow.ALWAYS})
    real, refused = w.api.finish_login, [late]

    def finish(sandbox, **answers):
        w.api.starts.append(answers)
        if refused:
            raise refused.pop()
        return real(sandbox, **answers)

    w.api.finish_login = finish
    assert w.connect(login=True) == "returned"
    assert w.api.starts[1:3] == [{}, {"confirm_desktop_steam": True,
                                      "always_close_desktop_steam": True}]
    assert w.ui.asked == ["desktop_steam"] and w.verbs("stream") == 2


def test_library_stream_waits_for_the_server_after_the_switch():
    """runtime.start returns once podman ran: the first probe of the new
    session can find no server yet."""
    w = World(lists=[PAIRED, DOWN, PAIRED], streams=[None, 600], logged_in_at=4.0)
    assert w.connect(login=True) == "returned"
    assert w.verbs("list") == 3 and w.verbs("stream") == 2 and w.verbs("pair") == 0
    assert flow.PROBE_INTERVAL_S in w.clock.slept


def test_login_that_landed_already_finishes_before_any_stream():
    w = World(running="deck", login_session=True, logged_in_at=0.0, streams=[600])
    assert w.connect() == "returned"
    assert w.calls.index("finish_login") < w.calls.index("stream")
    assert w.verbs("stream") == 1 and w.run.procs[-1].signals == []
    assert "login_done" in w.ui.status_keys()


def _continued_elsewhere(w, regular):
    """finish_login refused: another front end replaced the login session,
    with this sandbox's regular one (``regular``) or none."""
    def finish(sandbox, **answers):
        w.calls.append("finish_login")
        w.api.login_session = False
        if not regular:
            w.api.running = None
        raise ApiError(409, "not_login_session", "x")
    w.api.finish_login = finish


def test_a_login_continued_elsewhere_streams_the_regular_session():
    w = World(lists=[PAIRED, PAIRED], streams=[None, 600], logged_in_at=4.0)
    _continued_elsewhere(w, regular=True)
    assert w.connect(login=True) == "returned"
    assert w.verbs("finish_login") == 1 and w.verbs("stream") == 2


def test_a_login_continued_elsewhere_without_a_session_ends_with_a_status():
    w = World(streams=[None], logged_in_at=4.0)
    _continued_elsewhere(w, regular=False)
    assert w.connect(login=True) == "ended"
    assert w.ui.statuses[-1] == ("session_ended", {}) and w.verbs("stream") == 1


def test_a_continue_that_lost_the_race_inside_its_job_streams_the_regular_session():
    w = World(lists=[PAIRED, PAIRED], streams=[None, 600], logged_in_at=4.0)
    w.api.job_failure = ("not_login_session", True)
    assert w.connect(login=True) == "returned"
    assert w.verbs("stream") == 2 and "start_failed" not in w.ui.status_keys()


def test_a_continue_that_lost_the_race_without_a_session_ends_with_a_status():
    w = World(streams=[None], logged_in_at=4.0)
    w.api.job_failure = ("not_login_session", False)
    assert w.connect(login=True) == "ended"
    assert w.ui.statuses[-1] == ("session_ended", {})


def test_a_continue_that_failed_otherwise_says_so():
    w = World(streams=[None], logged_in_at=4.0)
    w.api.job_failure = ("", False)
    assert w.connect(login=True) == "blocked"
    assert w.ui.statuses[-1] == ("start_failed", {"error": "replaced"})


def test_login_settle_outlasts_stale_answers():
    """A stale login answer after the switch never ends the library stream."""
    assert flow.LOGIN_SETTLE_S > flow.HOST_MAX_AGE_S


def test_host_errors_propagate():
    w = World(connect_error=Unauthorized("sign in again"))
    with pytest.raises(Unauthorized):
        w.connect()
    w = World(wait_error=HostUnreachable("http://192.0.2.10:47800: timed out"))
    with pytest.raises(HostUnreachable):
        w.connect()


# -- address and probe ---------------------------------------------------------

def test_address_prefers_the_host_the_client_reached():
    assert flow.pick_address("http://192.0.2.10:47800", ["192.0.2.99", "192.0.2.10"]) == "192.0.2.10"
    assert flow.pick_address("http://living-room-pc.local:47800", ["192.0.2.99", "192.0.2.10"]) \
        == "192.0.2.99"
    assert flow.pick_address("http://192.0.2.10:47800", []) == ""


def test_no_address_fails_the_stream_with_a_status():
    w = World(addresses=())
    assert w.connect() == "stream_failed"
    assert w.ui.statuses[-1] == ("no_address", {})
    assert "list" not in w.calls


def test_unanswered_probe_retries_five_times_then_fails():
    w = World(lists=[DOWN] * 6)
    assert w.connect() == "stream_failed"
    assert w.verbs("list") == 6 and "stream" not in w.calls
    assert w.clock.slept == [2.0] * 5
    assert w.ui.statuses[-1] == ("stream_unreachable", {})


def test_probe_that_answers_on_a_retry_goes_on():
    w = World(lists=[DOWN, DOWN, PAIRED])
    assert w.connect() == "returned"


def test_local_address_of_loopback():
    assert _LOCAL_ADDRESS("127.0.0.1") == "127.0.0.1"


# -- pairing -------------------------------------------------------------------

def test_unpaired_on_sunshine_posts_the_shown_pin_for_this_devices_request():
    requests = [{"id": "other", "name": "laptop", "address": "192.0.2.77"},
                {"id": "req-7", "name": "", "address": "::ffff:192.0.2.50"}]
    w = World(lists=[UNPAIRED, PAIRED], pairs=[30], pairings=[[], requests])
    assert w.connect() == "returned"
    assert len(w.ui.pins) == 1
    assert w.api.posted == [(w.ui.pins[0], "req-7")]
    assert w.run.argvs[1] == ["m", "pair", "192.0.2.10:47989", "--pin", w.ui.pins[0]]
    assert "confirm_pair" in w.ui.status_keys()
    assert w.run.procs[1].signals == []                 # pair ended by itself
    # Moonlight alone in front while it pairs, as while it streams.
    calls = w.squeezed()
    assert calls[calls.index("connect"):] == [
        "connect", "list", "hide", "pair", "pairings", "pairings", "api_pair", "show",
        "list", "hide", "stream", "state", "show"]


def test_sunshine_takes_the_only_pending_request():
    w = World(lists=[UNPAIRED, PAIRED], pairs=[30],
              pairings=[[{"id": "req-1", "name": "", "address": "192.0.2.33"}]])
    assert w.connect() == "returned"
    assert w.api.posted == [(w.ui.pins[0], "req-1")]


def test_sunshine_with_several_foreign_requests_asks_for_the_pin_at_the_host():
    several = [{"id": "a", "address": "192.0.2.77"}, {"id": "b", "address": "192.0.2.78"}]
    w = World(lists=[UNPAIRED, PAIRED], pairs=[60], pairings=[several])
    assert w.connect() == "returned"
    assert "api_pair" not in w.calls
    assert ("pin_at_host", {"pin": w.ui.pins[0]}) in w.ui.statuses


def test_unpaired_on_moonshine_retries_pair_until_true():
    pending = ApiError(409, "pair_failed", "no pairing attempt pending")
    w = World(backend="moonshine", lists=[UNPAIRED, PAIRED], pairs=[30],
              pair=[pending, pending, True])
    assert w.connect() == "returned"
    assert w.verbs("api_pair") == 3 and "pairings" not in w.calls
    assert all(posted == (w.ui.pins[0], "") for posted in w.api.posted)
    assert w.api.client_ids == ["", "", ""]          # no Moonlight.conf: host default


def test_moonshine_pair_sends_the_moonlight_id_once_written(tmp_path):
    """Moonlight writes its id on the first run, after pair started: each
    try reads it anew."""
    conf = (tmp_path / "home/.config/Moonlight Game Streaming Project/Moonlight.conf")
    pending = ApiError(409, "pair_failed", "no pairing attempt pending")

    class WritesConf(FakeApi):
        def pair(self, sandbox, pin, pairing_id="", client_id=""):
            conf.parent.mkdir(parents=True, exist_ok=True)
            conf.write_text("[General]\nuniqueid=1a2b3c4d5e6f7a84\n")
            return super().pair(sandbox, pin, pairing_id, client_id)

    w = World(backend="moonshine", lists=[UNPAIRED, PAIRED], pairs=[30])
    w.api = WritesConf(w.calls, clock=w.clock, backend="moonshine", pair=[pending, True])
    assert w.connect() == "returned"
    assert w.api.client_ids == ["", "1a2b3c4d5e6f7a84"]


def test_sunshine_pair_sends_no_moonlight_id(tmp_path):
    conf = (tmp_path / "home/.config/Moonlight Game Streaming Project/Moonlight.conf")
    conf.parent.mkdir(parents=True)
    conf.write_text("[General]\nuniqueid=1a2b3c4d5e6f7a84\n")
    w = World(lists=[UNPAIRED, PAIRED], pairs=[30],
              pairings=[[{"id": "req-7", "address": "192.0.2.50"}]])
    assert w.connect() == "returned"
    assert w.api.client_ids == [""]


def test_pair_errors_other_than_pair_failed_propagate():
    w = World(backend="moonshine", lists=[UNPAIRED], pairs=[30],
              pair=[ApiError(404, "not_found")])
    with pytest.raises(ApiError):
        w.connect()
    assert w.run.procs[1].signals == [signal.SIGTERM]   # pair stopped on the way out
    assert w.calls[-2:] == ["signal", "show"] and w.calls.count("hide") == 1


def test_pair_exits_but_list_still_unpaired_fails():
    w = World(lists=[UNPAIRED, UNPAIRED], pairs=[5],
              pairings=[[{"id": "req-7", "address": "192.0.2.50"}]])
    assert w.connect() == "pair_failed"
    assert "stream" not in w.calls
    assert w.ui.statuses[-1] == ("pair_failed", {})


def test_no_request_within_the_window_stops_pair_and_fails():
    pending = ApiError(409, "pair_failed", "no pairing attempt pending")
    w = World(backend="moonshine", lists=[UNPAIRED, UNPAIRED], pairs=[None], pair=[pending] * 30)
    assert w.connect() == "pair_failed"
    assert w.verbs("api_pair") == 20                     # every second for 20 s
    assert w.run.procs[1].signals == [signal.SIGTERM]
    assert w.calls[-3:] == ["signal", "show", "list"] and w.calls.count("hide") == 1


# Moonlight polls its saved entry for this address and port; the server
# that answers there now is another one (FakeApi.connect's name).
STALE = (0.5, 'Qt Info: Found unexpected PC "living-room-pc-deck" looking for "old-pc-deck"\n')


def test_pair_failure_with_a_stale_host_entry_names_the_old_host():
    pending = ApiError(409, "pair_failed", "no pairing attempt pending")
    w = World(backend="moonshine", lists=[UNPAIRED, UNPAIRED], pairs=[(None, [STALE])],
              pair=[pending] * 30)
    assert w.connect() == "pair_failed"
    assert w.ui.statuses[-1] == ("stale_host", {"name": "old-pc-deck"})


def test_a_stale_entry_of_another_server_keeps_pair_failed():
    other = (0.5, 'Qt Info: Found unexpected PC "other-pc-deck" looking for "old-pc-deck"\n')
    w = World(lists=[UNPAIRED, UNPAIRED], pairs=[(5, [other])],
              pairings=[[{"id": "req-7", "address": "192.0.2.50"}]])
    assert w.connect() == "pair_failed"
    assert w.ui.statuses[-1] == ("pair_failed", {})


def test_a_pairing_that_completes_ignores_a_stale_entry():
    w = World(lists=[UNPAIRED, PAIRED], pairs=[(30, [STALE])],
              pairings=[[{"id": "req-7", "address": "192.0.2.50"}]])
    assert w.connect() == "returned"
    assert "stale_host" not in w.ui.status_keys()


def test_unconfirmed_dialog_is_stopped_after_two_minutes():
    w = World(lists=[UNPAIRED, UNPAIRED], pairs=[None],
              pairings=[[{"id": "req-7", "address": "192.0.2.50"}]])
    assert w.connect() == "pair_failed"
    assert w.clock.now == pytest.approx(120.0)
    assert w.run.procs[1].signals == [signal.SIGTERM]
    assert w.calls[-3:] == ["signal", "show", "list"] and w.calls.count("hide") == 1


def test_moonlight_that_cannot_pair_shows_the_window_again():
    w = World(lists=[UNPAIRED], pairs=[FileNotFoundError("m")])
    assert w.connect() == "pair_failed"
    assert w.calls[-3:] == ["hide", "pair", "show"]
    assert w.ui.statuses[-1] == ("pair_failed", {})


# -- stream --------------------------------------------------------------------

def test_short_stream_while_unpaired_pairs_once_then_gives_up():
    w = World(lists=[PAIRED, UNPAIRED, PAIRED], pairs=[30], streams=[2, 2],
              pairings=[[{"id": "req-7", "address": "192.0.2.50"}]])
    assert w.connect() == "stream_failed"
    assert w.verbs("stream") == 2 and w.verbs("pair") == 1 == w.verbs("api_pair")
    assert w.ui.statuses[-1] == ("stream_failed", {})
    assert w.calls.count("hide") == w.calls.count("show") == 3     # two streams, one pair


def test_short_stream_while_paired_returns():
    w = World(lists=[PAIRED, PAIRED], streams=[2])
    assert w.connect() == "returned"
    assert w.verbs("stream") == 1


def test_short_stream_with_the_host_gone_fails():
    w = World(lists=[PAIRED, DOWN], streams=[2])
    assert w.connect() == "stream_failed"
    assert w.ui.statuses[-1] == ("stream_unreachable", {})


def test_an_interrupted_stream_wait_stops_moonlight_and_shows_the_window():
    w = World(streams=[KeyboardInterrupt()])
    with pytest.raises(KeyboardInterrupt):
        w.connect()
    assert w.calls[-3:] == ["stream", "signal", "show"]


TORN_DOWN = [(30, "00:00:30 - Qt Critical: Connection terminated\n"),
             (30, "Error code: -1\n"),
             (30, "00:00:30 - SDL Info (0): Cleaning up platform...\n")]


def test_a_session_ended_on_the_host_stops_moonlight_and_says_so():
    w = World(running="deck", streams=[None], ends_at=40)
    assert w.connect() == "ended"
    assert w.run.procs[-1].signals == [signal.SIGTERM]
    # One "not running" proves nothing: answers over more than the
    # snapshot age must agree.
    assert 40 + flow.HOST_MAX_AGE_S < w.clock.now <= 40 + 8
    assert w.squeezed()[-5:] == ["hide", "stream", "state", "signal", "show"]
    assert w.ui.statuses[-1] == ("session_ended", {})


def test_a_stale_first_answer_keeps_a_fresh_stream():
    """The first poll can read a snapshot from before the start."""
    w = World(streams=[600], script=lambda now: None if now <= 2 else "deck")
    assert w.connect() == "returned"
    assert w.run.procs[-1].signals == [] and w.clock.now == 600


def test_one_flaky_not_running_keeps_the_stream():
    """A failed podman inspect reads as not running, once."""
    w = World(running="deck", streams=[600], script=lambda now: None if 19 < now <= 21 else "deck")
    assert w.connect() == "returned"
    assert w.run.procs[-1].signals == [] and w.clock.now == 600


def test_not_running_until_the_snapshot_age_passes_keeps_the_stream():
    w = World(running="deck", streams=[600],
              script=lambda now: None if 19 < now < 20 + flow.HOST_MAX_AGE_S else "deck")
    assert w.connect() == "returned"
    assert w.run.procs[-1].signals == []


def test_a_stale_answer_after_a_short_stream_is_no_ended_session():
    """Moonlight quits early on a fresh start; the re-pair check asks the
    host again instead of taking the stale answer."""
    w = World(lists=[PAIRED, PAIRED], streams=[1.5], script=lambda now: None if now <= 2 else "deck")
    assert w.connect() == "returned"
    assert "session_ended" not in w.ui.status_keys()
    assert w.verbs("list") == 2


def test_a_short_stream_whose_session_died_says_so():
    w = World(lists=[PAIRED], streams=[2], script=lambda now: None)
    assert w.connect() == "ended"
    assert w.ui.statuses[-1] == ("session_ended", {})


def test_moonlight_left_behind_its_torn_down_stream_is_stopped(capsys):
    w = World(running="deck", streams=[(None, TORN_DOWN)])
    assert w.connect() == "ended"
    assert w.run.procs[-1].signals == [signal.SIGTERM]
    stopped = w.run.procs[-1].end
    assert 30 + flow.END_GRACE_S <= stopped <= 30 + flow.END_GRACE_S + 2 * flow.STREAM_POLL_S
    assert w.squeezed()[-4:] == ["state", "signal", "show", "state"]
    assert w.ui.statuses[-1] == ("stream_ended", {"error": "Connection terminated"})
    assert "Cleaning up platform" in capsys.readouterr().err     # the journal keeps it


def test_a_slow_quit_without_an_error_line_returns_without_an_error():
    """Moonlight still runs past the grace after a quit: stopped, no error."""
    w = World(running="deck",
              streams=[(None, [(30, "00:00:30 - Qt Critical: Unable to open audio device\n"),
                               (30, "00:00:30 - SDL Info (0): Cleaning up platform...\n")])])
    assert w.connect() == "returned"
    assert w.run.procs[-1].signals == [signal.SIGTERM]
    assert "stream_ended" not in w.ui.status_keys()


def test_the_error_line_comes_from_the_termination_only():
    lines = [ln for _, ln in TORN_DOWN]
    lines.insert(2, "00:00:30 - Qt Critical: Unable to open audio device\n")
    out = flow._Output(iter(lines))
    out.join()
    assert out.error == "Connection terminated" and out.torn_down


def test_the_output_reader_survives_a_missing_stderr(monkeypatch):
    """A reader that dies leaves the pipe full and Moonlight blocked."""
    monkeypatch.setattr(flow.sys, "stderr", None)
    out = flow._Output(iter(ln for _, ln in TORN_DOWN))
    out.join()
    assert out.torn_down and out.error == "Connection terminated"


# A stream that never started: Moonlight's dialog has the cause, no
# termination line, and lingers behind Steam's UI.
NOT_STARTED = [(3, "00:00:03 - SDL Error (0): RTSP handshake failed: Error 110\n"),
               (3, "00:00:03 - Qt Critical: Unable to open audio device\n"),
               (3, "00:00:03 - SDL Info (0): Cleaning up platform...\n")]


def test_a_stream_that_never_started_fails_with_its_failure_line():
    """The grace after the teardown does not make it a long stream."""
    w = World(running="deck", lists=[PAIRED, PAIRED], streams=[(None, NOT_STARTED)])
    assert w.connect() == "stream_failed"
    stream = w.run.procs[[a[1] for a in w.run.argvs].index("stream")]
    assert stream.signals == [signal.SIGTERM]
    assert w.ui.statuses[-1] == ("stream_failed", {"error": "RTSP handshake failed: Error 110"})


def test_a_stream_that_never_started_without_a_failure_line_fails():
    w = World(running="deck", lists=[PAIRED, PAIRED],
              streams=[(None, [NOT_STARTED[1], NOT_STARTED[2]])])
    assert w.connect() == "stream_failed"
    assert w.ui.statuses[-1] == ("stream_failed", {})


def test_a_stream_that_never_started_while_unpaired_pairs_and_streams_again():
    w = World(running="deck", lists=[PAIRED, UNPAIRED, PAIRED], pairs=[30],
              streams=[(None, NOT_STARTED), 600],
              pairings=[[{"id": "req-7", "address": "192.0.2.50"}]])
    assert w.connect() == "returned"
    assert w.verbs("stream") == 2 and w.verbs("pair") == 1


def test_a_slow_quit_with_a_failure_line_after_a_long_stream_returns():
    """Failure lines without a termination line count only for a stream
    that did not start: working streams print decoder failures too."""
    w = World(running="deck",
              streams=[(None, [(300, "00:05:00 - SDL Error (0): Decoder failed\n"),
                               (300, "00:05:00 - SDL Info (0): Cleaning up platform...\n")])])
    assert w.connect() == "returned"
    assert "stream_failed" not in w.ui.status_keys()


def test_the_failure_line_drops_prefix_and_audio_noise():
    out = flow._Output(iter(ln for _, ln in NOT_STARTED))
    out.join()
    assert (out.error, out.failure, out.reason) == ("", "RTSP handshake failed: Error 110",
                                                    "RTSP handshake failed: Error 110")
    out = flow._Output(iter(ln for _, ln in TORN_DOWN))
    out.join()
    assert out.reason == "Connection terminated"


def test_a_long_quit_returns_at_once_without_asking_the_host():
    """Its message would not change: the session screen's polling shows an
    ended session."""
    w = World(running="deck", streams=[30], ends_at=29.5)
    assert w.connect() == "returned"
    assert "checking" not in w.ui.status_keys() and w.clock.now == 30
    assert w.squeezed()[-3:] == ["stream", "state", "show"]


def test_a_quit_after_a_termination_line_asks_past_the_snapshot_age():
    w = World(running="deck", streams=[(32, TORN_DOWN)])
    assert w.connect() == "returned"
    assert w.ui.status_keys()[-1] == "checking"
    assert w.clock.now > 32 + flow.HOST_MAX_AGE_S


def test_a_stale_running_answer_after_moonlight_ended_is_no_running_session():
    """The snapshot can predate Moonlight's end by up to the sampler age."""
    w = World(running="deck", streams=[(32, TORN_DOWN)],
              script=lambda now: "deck" if now < 32 + flow.HOST_MAX_AGE_S else None)
    assert w.connect() == "ended"
    assert w.ui.statuses[-2:] == [("checking", {}), ("session_ended", {})]


def test_moonlight_that_exits_after_its_torn_down_stream_returns():
    w = World(running="deck", streams=[(32, TORN_DOWN)])
    assert w.connect() == "returned"
    assert w.run.procs[-1].signals == []


def test_a_host_without_answer_keeps_the_stream():
    w = World(running="deck", streams=[60], state_error=HostUnreachable("timed out"))
    assert w.connect() == "returned"
    assert w.run.procs[-1].signals == [] and w.clock.now == 60


def test_moonlight_that_ended_after_the_host_session_says_so():
    w = World(running="deck", streams=[(30, [(29.5, "00:00:29 - Qt Critical: Connection terminated\n")])],
              ends_at=29.5)
    assert w.connect() == "ended"
    assert w.run.procs[-1].signals == []
    assert w.ui.statuses[-1] == ("session_ended", {})


# -- a session that draws nothing yet --------------------------------------------

# Moonlight's end of a stream that got no picture (ML_ERROR_NO_VIDEO_TRAFFIC):
# its dialog waits behind Steam's UI, the teardown line is printed.
NO_VIDEO = [(12, "00:00:12 - SDL Error (0): Connection terminated: -100\n"),
            (12, "00:00:12 - SDL Info (0): Cleaning up platform...\n")]


def test_a_stream_without_a_first_frame_waits_for_it_and_streams_again():
    """Steam updates on the first start and draws nothing for minutes."""
    w = World(running="deck", first_frame_at=200, streams=[(None, NO_VIDEO), 600])
    assert w.connect() == "returned"
    assert w.verbs("stream") == 2 and w.verbs("list") == 1
    assert "getting_ready" in w.ui.status_keys()
    second = [i for i, c in enumerate(w.calls) if c == "stream"][1]
    assert w.clock.now >= 200 and "stream_failed" not in w.ui.status_keys()
    assert w.calls.index("show") < second


@pytest.mark.parametrize("line", [
    "00:00:12 - SDL Error (0): Connection terminated: -100\n",
    ("00:00:12 - Qt Warning: No video received from host. Check your firewall and port "
     "forwarding rules for port(s): UDP 47998, UDP 48000\n")])
def test_both_no_video_lines_count(line):
    out = flow._Output(iter([line]))
    out.join()
    assert out.no_video


def test_a_clean_quit_while_the_first_frame_lags_returns():
    """The host reports a frame up to a capture interval plus the snapshot
    age late: a quit without Moonlight's no-picture line is a quit."""
    w = World(running="deck", first_frame_at=100, streams=[12])
    assert w.connect() == "returned"
    assert w.verbs("stream") == 1 and "getting_ready" not in w.ui.status_keys()


def test_a_stream_that_never_started_still_repairs_without_a_first_frame():
    """A failure other than no picture keeps its own handling."""
    w = World(running="deck", first_frame_at=10_000, lists=[PAIRED, UNPAIRED, PAIRED],
              pairs=[30], streams=[(None, NOT_STARTED), 600],
              pairings=[[{"id": "req-7", "address": "192.0.2.50"}]])
    assert w.connect() == "returned"
    assert w.verbs("pair") == 1 and "getting_ready" not in w.ui.status_keys()


def test_a_session_with_a_frame_or_without_a_preview_does_not_wait():
    for first_frame_at in (0, None):
        w = World(running="deck", first_frame_at=first_frame_at, streams=[30])
        assert w.connect() == "returned"
        assert w.verbs("stream") == 1 and "getting_ready" not in w.ui.status_keys()


def test_the_wait_ends_at_its_cap_with_a_hint():
    w = World(running="deck", first_frame_at=10_000, streams=[(None, NO_VIDEO)])
    assert w.connect() == "ended"
    assert w.verbs("stream") == 1
    assert w.ui.statuses[-1] == ("not_ready", {})
    assert w.clock.now >= flow.READY_WAIT_S


def test_cancel_ends_the_wait_and_keeps_the_session():
    w = World(running="deck", first_frame_at=10_000, streams=[(None, NO_VIDEO)])
    w.ui.cancelled = lambda: w.clock.now >= 60
    assert w.connect() == "returned"
    assert w.verbs("stream") == 1 and w.clock.now < 120


def test_a_session_that_ends_during_the_wait_says_so():
    w = World(running="deck", first_frame_at=10_000, ends_at=100,
              streams=[(None, NO_VIDEO)])
    assert w.connect() == "ended"
    assert w.ui.statuses[-1] == ("session_ended", {}) and w.verbs("stream") == 1


def test_the_relaunch_happens_once():
    """A second stream that ends without a picture ends with its error."""
    w = World(running="deck", first_frame_at=200, lists=[PAIRED, PAIRED],
              streams=[(None, NO_VIDEO), (None, NO_VIDEO)])
    w.api.first_frame_at = 200
    real = w.api.state

    def state():
        out = real()
        if w.verbs("stream") == 2 and out["session"].get("running"):
            out["session"]["first_frame"] = False       # drawn, then lost again
        return out
    w.api.state = state
    assert w.connect() == "ended"
    assert w.verbs("stream") == 2 and w.ui.status_keys().count("getting_ready") == 1
    assert w.ui.statuses[-1] == ("stream_ended", {"error": "Connection terminated: -100"})


def test_a_login_waits_for_the_sign_in_screen_then_switches_as_before():
    """The first login bootstraps Steam behind the stream; the settle switch
    to the library still follows the sign-in."""
    w = World(lists=[PAIRED, PAIRED], first_frame_at=200, logged_in_at=300,
              streams=[(None, NO_VIDEO), None, 600])
    assert w.connect(login=True) == "returned"
    keys = w.ui.status_keys()
    assert keys.index("getting_ready") < keys.index("login_done")
    assert w.verbs("stream") == 3 and w.verbs("finish_login") == 1
    streams = [p for p, a in zip(w.run.procs, w.run.argvs, strict=True) if a[1] == "stream"]
    # Torn down without a picture, ended by the login switch, quit by the user.
    assert [p.signals for p in streams] == [[signal.SIGTERM], [signal.SIGTERM], []]


def test_resolutions_are_the_host_presets():
    from podstage import config
    host = {"{}x{}@{}".format(*dims) for dims in config.RESOLUTION_PRESETS.values()}
    assert set(flow.presets((1280, 800, 60))) == host
    assert len(flow.presets((1280, 800, 60))) == len(host)


def test_moonlight_that_cannot_start_shows_the_window_again():
    w = World()

    def broken(argv, **kw):
        if argv[1] == "stream":
            raise FileNotFoundError("m")
        return FakeRun.Popen(w.run, argv, **kw)

    w.run.Popen = broken
    assert w.connect() == "stream_failed"
    assert w.calls[-2:] == ["hide", "show"]
