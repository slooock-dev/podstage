"""Start gates as blocker codes (core.actions.play) and their UI texts."""

import argparse
import json
import os
import time

import pytest

from podstage import cli, config
from podstage.config import AppConfig, GameEntry, SessionConfig
from podstage.core import (
    actions,
    games,
    locks,
    monitor,
    moonshine_api,
    runtime,
    sandbox,
    sunshine_api,
    udev,
)
from podstage.core.actions import play
from podstage.core.actions.types import (
    BLOCKER_CODES,
    ActionError,
    Blocked,
    Blocker,
    FieldErrors,
    NotFound,
    StartRequest,
)
from podstage.core.session import Session
from podstage.ui import codes
from podstage.ui.translations import de


@pytest.fixture(autouse=True)
def _tmp_homes(tmp_path, monkeypatch):
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", tmp_path / "homes")


# A game that runs in the desktop's prefix (games.takes_over).
TAKEN = GameEntry(id="example", name="Example Game", target="/games/example/game.exe",
                  shared_prefix="/prefixes/example")


def _cfg(ask: str | None = None, close_desktop_steam: bool = True,
         taken: bool = False) -> AppConfig:
    sessions = [SessionConfig(name="deck", resolution="1280x800@60",
                              games=[TAKEN] if taken else []),
                SessionConfig(name="tv", resolution="1080p60",
                              sunshine_port_base=48089)]
    if ask:
        sessions.append(SessionConfig(name=ask, resolution="ask",
                                      sunshine_port_base=48189,
                                      games=[TAKEN] if taken else []))
    return AppConfig(sessions=sessions, close_desktop_steam=close_desktop_steam)


def _world(monkeypatch, *, bootstrapped=True, logged_in=True, sandbox_steam=False,
           lock_hits=False, host_steam=False, other=None, image=True, busy=False,
           seat=None, same_account=False):
    """Stub every probe a start gate reads; defaults describe a ready sandbox.
    ``seat``: the seat rule refusal; ``same_account``: desktop Steam runs
    with the sandbox's account (a gate only with taken-over games)."""
    game = GameEntry(id="tomb", name="Tomb", host_lock="tomb.exe")
    monkeypatch.setattr(udev, "seat_rule_refusal", lambda: seat)
    monkeypatch.setattr(Session, "_desktop_same_account", lambda self: same_account)
    monkeypatch.setattr(sandbox, "is_bootstrapped", lambda home: bootstrapped)
    monkeypatch.setattr(sandbox, "steam_logged_in", lambda home: logged_in)
    monkeypatch.setattr(Session, "sandbox_steam_running", lambda self: sandbox_steam)
    monkeypatch.setattr(Session, "_host_steam_running", lambda self: host_steam)
    monkeypatch.setattr(games, "host_lock_hits", lambda gs, *a, **k: (
        [games.LockHit(game, 4242, "tomb.exe")] if lock_hits else []))
    monkeypatch.setattr(runtime, "status", lambda: (
        runtime.RuntimeStatus(True, client=other) if other
        else runtime.RuntimeStatus(False)))
    monkeypatch.setattr(runtime, "image_exists", lambda image_name: image)
    monkeypatch.setattr(locks, "session_busy", lambda: busy)


# -- start_check -------------------------------------------------------------

def test_ready_sandbox_has_no_blockers(monkeypatch):
    _world(monkeypatch)
    assert play.start_check(StartRequest("deck"), _cfg()) == []


@pytest.mark.parametrize("bootstrapped,logged_in,want", [
    (True, True, False), (False, False, True), (True, False, True)])
def test_needs_login_is_the_two_setup_gates(monkeypatch, bootstrapped, logged_in, want):
    _world(monkeypatch, bootstrapped=bootstrapped, logged_in=logged_in)
    sc = _cfg().sessions[0]
    assert play.needs_login(sc) is want
    found = {b.code for b in play.start_check(StartRequest(sc.name), _cfg())}
    assert bool(found & {"not_set_up", "no_login"}) is want


@pytest.mark.parametrize("close,absent", [(True, "desktop_steam_account"),
                                           (False, "desktop_steam")])
def test_all_blockers_come_back_in_table_order(monkeypatch, close, absent):
    """The two desktop Steam gates exclude each other: the setting decides."""
    _world(monkeypatch, bootstrapped=False, logged_in=False, sandbox_steam=True,
           lock_hits=True, host_steam=True, other="tv", image=False, busy=True,
           seat="seat probe", same_account=True)
    codes_ = [b.code for b in play.start_check(
        StartRequest("ask-box", remote=True),
        _cfg(ask="ask-box", close_desktop_steam=close, taken=True))]
    assert codes_ == [c for c in BLOCKER_CODES if c != absent]


@pytest.mark.parametrize("flag,code,answer", [
    ("sandbox_steam", "sandbox_steam_open", {"close_sandbox_steam": True}),
    ("lock_hits", "host_lock", {"force": True}),
    ("host_steam", "desktop_steam", {"confirm_desktop_steam": True}),
])
def test_overridable_blockers_vanish_when_answered(monkeypatch, flag, code, answer):
    _world(monkeypatch, **{flag: True})
    assert [b.code for b in play.start_check(StartRequest("deck", remote=True), _cfg())] == [code]
    assert play.start_check(StartRequest("deck", remote=True, **answer), _cfg()) == []


def test_resolution_needed_vanishes_with_a_resolution(monkeypatch):
    _world(monkeypatch)
    assert [b.code for b in play.start_check(StartRequest("ask-box"),
                                             _cfg(ask="ask-box"))] == ["resolution_needed"]
    assert play.start_check(StartRequest("ask-box", resolution="1280x800@60"),
                            _cfg(ask="ask-box")) == []


def test_overridable_flags_match_the_table(monkeypatch):
    _world(monkeypatch, bootstrapped=False, logged_in=False, sandbox_steam=True,
           lock_hits=True, host_steam=True, other="tv", image=False, busy=True,
           seat="seat probe", same_account=True)
    got = {}
    for close in (True, False):
        got.update({b.code: b.overridable for b in play.start_check(
            StartRequest("ask-box", remote=True),
            _cfg(ask="ask-box", close_desktop_steam=close, taken=True))})
    assert set(got) == set(BLOCKER_CODES)
    assert {c for c, o in got.items() if o} == {
        "sandbox_steam_open", "resolution_needed", "host_lock", "desktop_steam",
        "desktop_steam_account"}


def test_desktop_steam_is_asked_only_of_remote_callers_and_only_when_it_would_be_closed(monkeypatch):
    _world(monkeypatch, host_steam=True)
    assert play.start_check(StartRequest("deck"), _cfg()) == []
    assert play.start_check(StartRequest("deck", remote=True), _cfg(close_desktop_steam=False)) == []


def test_remote_close_setting_answers_desktop_steam(monkeypatch):
    _world(monkeypatch, host_steam=True)
    cfg = _cfg()
    assert [b.code for b in play.start_check(StartRequest("deck", remote=True), cfg)] == [
        "desktop_steam"]
    cfg.close_desktop_steam_remote = True
    assert play.start_check(StartRequest("deck", remote=True), cfg) == []
    # the answer in the request settles the check too, without a write
    assert play.start_check(
        StartRequest("deck", remote=True, always_close_desktop_steam=True), _cfg()) == []


def test_always_close_answer_persists_the_setting(monkeypatch, tmp_path):
    _world(monkeypatch, host_steam=True)
    path = tmp_path / "config.toml"
    monkeypatch.setattr(config, "CONFIG_FILE", path)
    cfg = _cfg()
    cfg.save(path)
    calls = []
    _record_start(monkeypatch, calls)
    play.start(StartRequest("deck", remote=True, always_close_desktop_steam=True), cfg)
    assert calls == [("start", True, False)]
    assert AppConfig.load(path).close_desktop_steam_remote is True
    assert cfg.close_desktop_steam_remote is False
    # no write while a gate refuses the start
    path2 = tmp_path / "other.toml"
    monkeypatch.setattr(config, "CONFIG_FILE", path2)
    _cfg().save(path2)
    _world(monkeypatch, host_steam=True, other="tv")
    with pytest.raises(Blocked):
        play.start(StartRequest("deck", remote=True, always_close_desktop_steam=True), _cfg())
    assert AppConfig.load(path2).close_desktop_steam_remote is False


def test_account_conflict_still_asked_with_remote_close(monkeypatch):
    _world(monkeypatch, same_account=True)
    cfg = _cfg(close_desktop_steam=False, taken=True)
    cfg.close_desktop_steam_remote = True
    req = StartRequest("deck", remote=True, always_close_desktop_steam=True)
    assert [b.code for b in play.start_check(req, cfg)] == ["desktop_steam_account"]


def test_unknown_sandbox_is_not_found():
    with pytest.raises(NotFound):
        play.start_check(StartRequest("nope"), _cfg())


def test_details_are_the_cli_sentences(monkeypatch):
    _world(monkeypatch, bootstrapped=False, logged_in=False, sandbox_steam=True,
           lock_hits=True, other="tv", image=False, busy=True)
    got = {b.code: b.detail for b in play.start_check(StartRequest("ask-box"),
                                                      _cfg(ask="ask-box"))}
    assert got["not_set_up"] == ("Session 'ask-box' not set up: run "
                                 "'podstage sandbox setup ask-box' first")
    assert got["no_login"].startswith("Session 'ask-box' has no Steam login yet")
    assert got["sandbox_steam_open"] == ("the sandbox Steam is still open on the "
                                         "desktop; close it before starting the stream")
    assert got["resolution_needed"] == ("Profile 'ask-box' has no fixed resolution; "
                                        "pass one when starting")
    assert "Tomb: pid 4242" in got["host_lock"] and "--force" in got["host_lock"]
    assert got["other_session"] == ("a podstage session is already running "
                                    "(client 'tv'); stop it first")
    assert got["image_missing"] == ("the sunshine image (podstage-runtime:latest) is "
                                    "not built. Run: podstage runtime build --backend sunshine")
    # M0 #4 expects this exact sentence from a CLI start that lost the race.
    assert got["busy"] == locks.SESSION_BUSY == (
        "another podstage process is starting or stopping the session")


def test_blocker_serialises_for_the_job_runner():
    assert Blocker("host_lock", "x", True).to_dict() == {
        "code": "host_lock", "detail": "x", "overridable": True}


def test_no_cfg_reads_the_config_file_at_call_time(monkeypatch, tmp_path):
    _world(monkeypatch, logged_in=False)
    path = tmp_path / "late.toml"
    monkeypatch.setattr(config, "CONFIG_FILE", path)
    root = tmp_path / "moved"

    def add(c: AppConfig) -> None:
        c.sessions.append(SessionConfig(name="guest"))
        c.sessions_home_root = str(root)

    config.update(add, path)
    assert [b.code for b in play.start_check(StartRequest("guest"))] == ["no_login"]
    assert config.SESSIONS_HOME_ROOT == root   # follows the file it read


# -- start -------------------------------------------------------------------

def test_start_raises_blocked_and_never_reaches_the_session(monkeypatch):
    _world(monkeypatch, logged_in=False)
    called = []
    monkeypatch.setattr(Session, "start", lambda *a, **k: called.append(1))
    with pytest.raises(Blocked) as e:
        play.start(StartRequest("deck"), _cfg())
    assert [b.code for b in e.value.blockers] == ["no_login"] and not called
    assert e.value.status == 409


def test_lock_lost_between_check_and_start_is_busy(monkeypatch):
    _world(monkeypatch)
    monkeypatch.setattr(Session, "start", lambda *a, **k: (_ for _ in ()).throw(locks.LockBusy("x")))
    with pytest.raises(Blocked) as e:
        play.start(StartRequest("deck"), _cfg())
    assert e.value.blockers[0].code == "busy"


def test_start_passes_the_answers_on_and_forces_the_checked_lock(monkeypatch):
    _world(monkeypatch, lock_hits=True)
    seen = {}

    def fake_start(self, resolution=None, **kw):
        seen.update(kw, resolution=resolution, name=self.cfg.name)
        return runtime.RuntimeStatus(True, client="deck", backend="sunshine")

    monkeypatch.setattr(Session, "start", fake_start)
    out = play.start(StartRequest("deck", resolution="1920x1080@60", force=True,
                                  app="570", mode="probe"), _cfg())
    assert out == {"running": True, "sandbox": "deck", "backend": "sunshine"}
    assert seen == {"name": "deck", "resolution": "1920x1080@60", "app": "570",
                    "attach": False, "mode": "probe", "force": True,
                    "leave_out_taken_over": False}


def test_start_closes_the_sandbox_steam_when_asked(monkeypatch):
    _world(monkeypatch, sandbox_steam=True)
    closed = []
    monkeypatch.setattr(Session, "close_sandbox_steam",
                        lambda self, timeout=30: closed.append(1) or True)
    monkeypatch.setattr(Session, "start", lambda self, *a, **k: runtime.RuntimeStatus(True))
    play.start(StartRequest("deck", close_sandbox_steam=True), _cfg())
    assert closed == [1]


def test_sandbox_steam_that_will_not_close_is_an_action_error(monkeypatch):
    _world(monkeypatch, sandbox_steam=True)
    monkeypatch.setattr(Session, "close_sandbox_steam", lambda self, timeout=30: False)
    monkeypatch.setattr(Session, "start", lambda *a, **k: pytest.fail("started"))
    with pytest.raises(ActionError) as e:
        play.start(StartRequest("deck", close_sandbox_steam=True), _cfg())
    assert e.value.code == "sandbox_steam_close_failed"


# -- start rules: seat rule, desktop Steam with the sandbox's account ------

def test_seat_rule_blocks_first_without_an_answer(monkeypatch):
    _world(monkeypatch, seat="seat probe")
    req = StartRequest("deck", force=True, confirm_desktop_steam=True,
                       leave_out_taken_over=True, close_sandbox_steam=True)
    [b] = play.start_check(req, _cfg())
    assert (b.code, b.detail, b.overridable) == ("seat_rule", "seat probe", False)
    assert [b.code for b in play.login_check(req, _cfg())] == ["seat_rule"]


def test_seat_rule_refuses_before_any_side_effect(monkeypatch):
    _world(monkeypatch, seat="seat probe", sandbox_steam=True, same_account=True)
    for name in ("close_sandbox_steam", "close_desktop_steam", "start", "login"):
        monkeypatch.setattr(Session, name, lambda *a, **k: pytest.fail("side effect"))
    req = StartRequest("deck", close_sandbox_steam=True, confirm_desktop_steam=True)
    for run in (play.start, play.login):
        with pytest.raises(Blocked) as e:
            run(req, _cfg(close_desktop_steam=False, taken=True))
        assert e.value.blockers[0].code == "seat_rule"


def test_seat_rule_spares_a_moonshine_sandbox(monkeypatch):
    _world(monkeypatch, seat="seat probe")
    cfg = AppConfig(sessions=[SessionConfig(name="deck", backend="moonshine")])
    assert play.start_check(StartRequest("deck"), cfg) == []


def test_desktop_steam_account_asks_every_caller_with_the_setting_off(monkeypatch):
    _world(monkeypatch, same_account=True)
    off = _cfg(close_desktop_steam=False, taken=True)
    [b] = play.start_check(StartRequest("deck"), off)
    assert (b.code, b.overridable) == ("desktop_steam_account", True)
    assert "--force to leave them out" in b.detail
    assert play.start_check(StartRequest("deck", confirm_desktop_steam=True), off) == []
    assert play.start_check(StartRequest("deck", leave_out_taken_over=True), off) == []
    # force answers the host lock only
    assert play.start_check(StartRequest("deck", force=True), off) == [b]
    # setting on: the start closes desktop Steam itself; nothing taken over: no gate
    assert play.start_check(StartRequest("deck"), _cfg(taken=True)) == []
    assert play.start_check(StartRequest("deck"), _cfg(close_desktop_steam=False)) == []


def test_desktop_steam_account_has_no_answer_for_the_login(monkeypatch):
    _world(monkeypatch, same_account=True)
    req = StartRequest("deck", confirm_desktop_steam=True, leave_out_taken_over=True)
    [b] = play.login_check(req, _cfg(close_desktop_steam=False, taken=True))
    assert (b.code, b.overridable) == ("desktop_steam_account", False)
    assert b.detail.endswith("(close it first)")


def _record_start(monkeypatch, calls, raises=None):
    def fake_start(self, resolution=None, **kw):
        calls.append(("start", kw["force"], kw["leave_out_taken_over"]))
        if raises is not None:
            raise raises
        return runtime.RuntimeStatus(True, client="deck", backend="sunshine")
    monkeypatch.setattr(Session, "start", fake_start)


def test_confirmed_close_runs_before_the_start(monkeypatch):
    _world(monkeypatch, same_account=True)
    calls = []
    monkeypatch.setattr(Session, "close_desktop_steam",
                        lambda self, timeout=20: calls.append("close") or True)
    _record_start(monkeypatch, calls)
    play.start(StartRequest("deck", confirm_desktop_steam=True),
               _cfg(close_desktop_steam=False, taken=True))
    assert calls == ["close", ("start", True, False)]


def test_failed_close_refuses_and_starts_nothing(monkeypatch):
    _world(monkeypatch, same_account=True)
    monkeypatch.setattr(Session, "close_desktop_steam", lambda self, timeout=20: False)
    monkeypatch.setattr(Session, "start", lambda *a, **k: pytest.fail("started"))
    with pytest.raises(ActionError) as e:
        play.start(StartRequest("deck", confirm_desktop_steam=True, leave_out_taken_over=True),
                   _cfg(close_desktop_steam=False, taken=True))
    assert (e.value.code, e.value.status) == ("desktop_steam_close_failed", 409)


def test_leave_out_reaches_the_session_start(monkeypatch):
    _world(monkeypatch, same_account=True)
    calls = []
    monkeypatch.setattr(Session, "close_desktop_steam",
                        lambda *a, **k: pytest.fail("closed"))
    _record_start(monkeypatch, calls)
    play.start(StartRequest("deck", leave_out_taken_over=True),
               _cfg(close_desktop_steam=False, taken=True))
    assert calls == [("start", True, True)]


@pytest.mark.parametrize("close,code", [(True, "desktop_steam_close_failed"),
                                        (False, "blocked")])
def test_session_refusal_maps_to_a_code(monkeypatch, close, code):
    """Setting on: the close inside Session.start failed, refused even with
    every answer. Setting off: desktop Steam came up after the check."""
    from podstage.core.session import DesktopSteamError
    _world(monkeypatch)
    _record_start(monkeypatch, [], raises=DesktopSteamError("probe"))
    with pytest.raises(ActionError) as e:
        play.start(StartRequest("deck", force=True, leave_out_taken_over=True),
                   _cfg(close_desktop_steam=close, taken=True))
    assert e.value.code == code
    if not close:
        assert e.value.blockers[0].code == "desktop_steam_account"


def test_cli_force_leaves_the_taken_over_games_out(monkeypatch):
    seen = []
    monkeypatch.setattr(cli, "_resolve_session",
                        lambda name: Session(SessionConfig(name=name), app_config=AppConfig()))
    monkeypatch.setattr(play, "start", lambda req, cfg=None: seen.append(req) or {})
    monkeypatch.setattr(cli, "_pair_hints", lambda name, cfg: [])
    args = argparse.Namespace(name="deck", resolution=None, force=True, app=None,
                              attach=True, mode="pipeline")
    assert cli.cmd_session_start(args) == 0
    assert seen[0].force and seen[0].leave_out_taken_over
    args.force = False
    cli.cmd_session_start(args)
    assert not seen[1].force and not seen[1].leave_out_taken_over


# -- a start that does not hold ------------------------------------------------

def _started_by(monkeypatch, settles: bool, method: str = "start", lines: str = ""):
    """``Session.<method>`` writes the state of its start, as runtime.start
    does; ``settles``: runtime.settle's answer; ``lines``: the journal."""
    seen = []

    def fake(self, *a, **k):
        runtime.save_state(runtime.RuntimeOptions(home_dir=self.home, client=self.cfg.name),
                           None, owner="this-start")
        return runtime.RuntimeStatus(True, client=self.cfg.name)

    monkeypatch.setattr(Session, method, fake)
    monkeypatch.setattr(runtime, "settle", lambda owner: seen.append(owner) or settles)
    monkeypatch.setattr(play, "_run_journal", lambda args: seen.append(args) or lines)
    return seen


def test_start_watches_the_new_session_and_reports_it_running(monkeypatch):
    _world(monkeypatch)
    seen = _started_by(monkeypatch, settles=True)
    assert play.start(StartRequest("deck"), _cfg())["running"] is True
    assert seen == ["this-start"]


MOONSHINE_BIND = ("ERROR moonshine::webserver: Failed to bind to address "
                  "'0.0.0.0:48284': Address already in use")


@pytest.mark.parametrize("method,call", [("start", play.start), ("login", play.login)])
def test_a_session_that_died_after_its_start_fails_with_its_log_line(monkeypatch, method,
                                                                      call):
    _world(monkeypatch)
    seen = _started_by(monkeypatch, settles=False, method=method, lines="\n".join([
        "[podstage] starting moonshine on port 48289",
        "\x1b[31m" + MOONSHINE_BIND + "\x1b[0m",
        "INFO moonshine: ready"]))
    with pytest.raises(ActionError) as e:
        call(StartRequest("deck"), _cfg())
    assert e.value.code == "session_died"
    assert e.value.detail.endswith(MOONSHINE_BIND)
    journal = seen[1]
    assert play.JOURNAL_MATCH in journal
    assert any(a.startswith("--since=@") for a in journal)


def test_a_died_session_without_a_journal_still_says_so(monkeypatch):
    _world(monkeypatch)
    _started_by(monkeypatch, settles=False, lines=None)
    with pytest.raises(ActionError) as e:
        play.start(StartRequest("deck"), _cfg())
    assert e.value.code == "session_died" and "exited right after its start" in e.value.detail


def test_finish_login_reports_a_regular_session_that_died(monkeypatch):
    _world(monkeypatch)
    calls = _login_session(monkeypatch)
    login_state = runtime.load_state
    monkeypatch.setattr(runtime, "load_state", lambda: (
        {"client": "deck", "owner": "regular", "started": 1800}
        if calls and calls[-1] != "stop" else login_state()))
    monkeypatch.setattr(runtime, "settle", lambda owner: owner != "regular")
    monkeypatch.setattr(play, "_run_journal", lambda args: MOONSHINE_BIND)
    with pytest.raises(ActionError) as e:
        play.finish_login(StartRequest("deck", remote=True), _cfg())
    assert e.value.code == "session_died"
    assert [c if c == "stop" else c[0] for c in calls] == ["stop", "start"]


def test_an_attached_start_is_not_watched(monkeypatch):
    _world(monkeypatch)
    monkeypatch.setattr(Session, "start", lambda self, *a, **k: runtime.RuntimeStatus(
        False, detail="attached run finished"))
    monkeypatch.setattr(runtime, "settle", lambda owner: pytest.fail("watched"))
    assert play.start(StartRequest("deck", attach=True), _cfg())["running"] is False


@pytest.mark.parametrize("method,call", [("start", play.start), ("login", play.login)])
def test_a_held_stream_port_refuses_with_its_code(monkeypatch, method, call):
    _world(monkeypatch)
    monkeypatch.setattr(Session, method, lambda self, *a, **k: (_ for _ in ()).throw(
        runtime.PortBusy("tcp", 48284)))
    with pytest.raises(ActionError) as e:
        call(StartRequest("deck"), _cfg())
    assert (e.value.code, e.value.status) == ("port_busy", 409)
    assert "tcp port 48284" in e.value.detail
    assert e.value.extra == {"port": 48284, "proto": "tcp"}


# -- login / stop ------------------------------------------------------------

def test_login_ignores_the_setup_gates(monkeypatch):
    _world(monkeypatch, bootstrapped=False, logged_in=False, lock_hits=True)
    seen = []
    monkeypatch.setattr(Session, "login", lambda self, resolution=None: (
        seen.append(resolution) or runtime.RuntimeStatus(True, client="deck")))
    assert play.login(StartRequest("deck"), _cfg())["running"] is True
    assert seen == [None]


def test_login_always_close_answer_persists_the_setting(monkeypatch, tmp_path):
    """A login from the Deck is a remote start: the same answer, the same write."""
    _world(monkeypatch, host_steam=True)
    path = tmp_path / "config.toml"
    monkeypatch.setattr(config, "CONFIG_FILE", path)
    _cfg().save(path)
    monkeypatch.setattr(Session, "login", lambda self, resolution=None: (
        runtime.RuntimeStatus(True, client="deck")))
    play.login(StartRequest("deck", remote=True, always_close_desktop_steam=True), _cfg())
    assert AppConfig.load(path).close_desktop_steam_remote is True


def test_login_keeps_the_session_gates(monkeypatch):
    _world(monkeypatch, sandbox_steam=True, other="tv", image=False, busy=True)
    monkeypatch.setattr(Session, "login", lambda *a, **k: pytest.fail("started"))
    with pytest.raises(Blocked) as e:
        play.login(StartRequest("deck"), _cfg())
    assert [b.code for b in e.value.blockers] == [
        "sandbox_steam_open", "other_session", "image_missing", "busy"]
    assert "streamed login" in e.value.blockers[0].detail


def test_stop_of_another_sandbox_is_refused(monkeypatch):
    _world(monkeypatch, other="tv")
    monkeypatch.setattr(runtime, "stop", lambda *a, **k: pytest.fail("stopped"))
    with pytest.raises(ActionError) as e:
        play.stop("deck", _cfg())
    assert (e.value.code, e.value.status) == ("other_session", 409)
    # The page names the owner from extra; the blocker text would tell the
    # user who just pressed Stop to stop the session first.
    assert e.value.extra == {"owner": "tv"} and "'tv'" in e.value.detail


def test_stop_while_the_lock_is_held_is_busy(monkeypatch):
    _world(monkeypatch, other="deck")
    monkeypatch.setattr(runtime, "stop", lambda *a, **k: (_ for _ in ()).throw(
        locks.LockBusy(locks.SESSION_BUSY)))
    with pytest.raises(Blocked) as e:
        play.stop("deck", _cfg())
    assert [b.code for b in e.value.blockers] == ["busy"]


def test_stop_returns_whether_a_container_was_stopped(monkeypatch):
    _world(monkeypatch, other="deck")
    monkeypatch.setattr(runtime, "stop", lambda *a, **k: True)
    assert play.stop("deck", _cfg()) is True


# -- finish_login ------------------------------------------------------------

def _login_session(monkeypatch, client="deck", login=True, resolution="1280x800@60"):
    """A running session of ``client``; ``login``: the state file marks it a
    streamed login. Returns the call log: ``stop`` ends the session and its
    state file, ``runtime.start`` records its options."""
    calls: list = []
    running = [client]
    monkeypatch.setattr(runtime, "status", lambda: (
        runtime.RuntimeStatus(True, client=running[0]) if running[0]
        else runtime.RuntimeStatus(False)))
    # The stop clears the state file, as runtime.stop does.
    monkeypatch.setattr(runtime, "load_state", lambda: {
        "client": client, "login": login, "resolution": resolution,
        "started": 1700} if running[0] else None)

    def stop(timeout=20, started=None):
        calls.append("stop")
        running[0] = None
        return True

    monkeypatch.setattr(runtime, "stop", stop)
    monkeypatch.setattr(runtime, "start", lambda opts: calls.append(("start", opts)) or (
        runtime.RuntimeStatus(True, client=opts.client, backend=opts.backend)))
    monkeypatch.setattr(sandbox, "prune_duplicate_client_certs", lambda home: [])
    monkeypatch.setattr(Session, "is_bootstrapped", lambda self: True)
    return calls


@pytest.mark.parametrize("client,login", [("deck", False), ("tv", True), (None, True)])
def test_finish_login_refuses_a_regular_session(monkeypatch, client, login):
    _world(monkeypatch)
    calls = _login_session(monkeypatch, client=client, login=login)
    for call in (play.finish_login_check, play.finish_login):
        with pytest.raises(ActionError) as e:
            call(StartRequest("deck", remote=True), _cfg())
        assert (e.value.code, e.value.status) == ("not_login_session", 409)
    assert calls == []


def test_finish_login_refuses_before_the_login_landed(monkeypatch):
    _world(monkeypatch, logged_in=False)
    calls = _login_session(monkeypatch)
    for call in (play.finish_login_check, play.finish_login):
        with pytest.raises(ActionError) as e:
            call(StartRequest("deck", remote=True), _cfg())
        assert (e.value.code, e.value.status) == ("no_login", 409)
    assert calls == []


def test_finish_login_checks_gates_before_stopping(monkeypatch):
    """The start gates, without the running session itself and the lock."""
    _world(monkeypatch, lock_hits=True, host_steam=True, busy=True)
    calls = _login_session(monkeypatch)
    req = StartRequest("deck", remote=True)
    assert [b.code for b in play.finish_login_check(req, _cfg())] == [
        "host_lock", "desktop_steam"]
    with pytest.raises(Blocked) as e:
        play.finish_login(req, _cfg())
    assert [b.code for b in e.value.blockers] == ["host_lock", "desktop_steam"]
    assert calls == []


def test_finish_login_stops_and_starts_regular(monkeypatch):
    _world(monkeypatch)
    calls = _login_session(monkeypatch)
    out = play.finish_login(StartRequest("deck", remote=True), _cfg())
    assert out == {"running": True, "sandbox": "deck", "backend": "sunshine"}
    assert [c if c == "stop" else c[0] for c in calls] == ["stop", "start"]
    opts = calls[1][1]
    assert opts.provision is True and opts.login is False and opts.client == "deck"


def test_finish_login_stops_only_the_checked_login_session(monkeypatch):
    """A continue from another front end replaced the login session between
    this one's check and its stop: the new regular session keeps running."""
    _world(monkeypatch)
    calls = _login_session(monkeypatch)
    seen = []

    def replaced(timeout=20, started=None):
        seen.append(started)
        raise runtime.SessionChanged("replaced")

    monkeypatch.setattr(runtime, "load_state", lambda: {
        "client": "deck", "login": True, "started": 1700})
    monkeypatch.setattr(runtime, "stop", replaced)
    with pytest.raises(ActionError) as e:
        play.finish_login(StartRequest("deck", remote=True), _cfg())
    assert (e.value.code, e.value.status) == ("not_login_session", 409)
    assert seen == [1700] and calls == []


def test_finish_login_keeps_the_login_resolution(monkeypatch):
    """A sandbox that asks for its resolution continues at the login's."""
    _world(monkeypatch)
    calls = _login_session(monkeypatch, client="ask-box", resolution="1920x1080@60")
    assert play.finish_login_check(StartRequest("ask-box", remote=True),
                                   _cfg(ask="ask-box")) == []
    play.finish_login(StartRequest("ask-box", remote=True), _cfg(ask="ask-box"))
    assert calls[1][1].resolution == "1920x1080@60"


def test_state_marks_a_login_session_once_logged_in(monkeypatch):
    _world(monkeypatch)
    monkeypatch.setattr(runtime, "load_state", lambda: {"client": "deck", "started": 1700})
    snap = monitor.Snapshot(True, client_profile="deck", backend="sunshine",
                            login=True, logged_in=True)
    s = play.state(snap, _cfg())["session"]
    assert (s["login"], s["logged_in"]) == (True, True)
    s = play.state(monitor.Snapshot(False, login=True, logged_in=True), _cfg())["session"]
    assert (s["login"], s["logged_in"]) == (False, False)


@pytest.mark.parametrize("first_frame", [True, False, None])
def test_state_carries_the_first_frame(monkeypatch, first_frame):
    _world(monkeypatch)
    snap = monitor.Snapshot(True, client_profile="deck", backend="sunshine",
                            first_frame=first_frame)
    assert play.state(snap, _cfg())["session"]["first_frame"] is first_frame
    s = play.state(monitor.Snapshot(False, first_frame=False), _cfg())["session"]
    assert s["first_frame"] is None


# -- registry, CLI, UI texts -------------------------------------------------

def test_public_names_the_play_actions():
    assert {k: v for k, v in actions.PUBLIC.items() if k.startswith("play.")} == {
        "play.start_check": play.start_check, "play.start": play.start,
        "play.login": play.login, "play.stop": play.stop,
        "play.connect_info": play.connect_info, "play.pairings": play.pairings,
        "play.pair": play.pair, "play.preview": play.preview,
        "play.apply_quality": play.apply_quality,
        "play.update_sandbox": play.update_sandbox, "play.logs": play.logs,
        "play.state": play.state, "play.gamepad_reconnect": play.gamepad_reconnect,
        "play.web_credentials": play.web_credentials,
        "play.finish_login": play.finish_login}


def test_cli_start_prints_the_busy_sentence(monkeypatch, tmp_path, capsys):
    _world(monkeypatch, busy=True)
    config.update(lambda c: c.sessions.append(SessionConfig(name="deck")))
    args = cli.build_parser().parse_args(["session", "start", "deck"])
    assert cli.cmd_session_start(args) == 1
    assert capsys.readouterr().err.strip() == (
        "start failed: another podstage process is starting or stopping the session")


def test_cli_stop_names_the_owner(monkeypatch, capsys):
    _world(monkeypatch, other="tv")
    config.update(lambda c: c.sessions.append(SessionConfig(name="deck")))
    assert cli.cmd_session_stop(argparse.Namespace(name="deck")) == 1
    assert "belongs to 'tv'" in capsys.readouterr().err


def test_every_blocker_code_has_a_text_and_a_german_entry():
    assert set(codes.BLOCKER_TEXT) == set(BLOCKER_CODES)
    assert all(t in de.TEXTS for t in codes.BLOCKER_TEXT.values())


def test_blocker_text_falls_back_to_the_detail():
    assert codes.blocker_text("busy") == codes.BLOCKER_TEXT["busy"]
    assert codes.blocker_text("from_the_future", "raw detail") == "raw detail"


# -- connect info and pairing ------------------------------------------------

def _two_backends() -> AppConfig:
    return AppConfig(sessions=[
        SessionConfig(name="deck", backend="sunshine"),
        SessionConfig(name="tv", backend="moonshine", sunshine_port_base=48089)])


def test_connect_info_per_backend(monkeypatch):
    monkeypatch.setattr(runtime, "lan_ips", lambda: ["192.0.2.10"])
    cfg = AppConfig(sessions=[SessionConfig(name="deck")])
    assert play.connect_info("deck", cfg) == {
        "name": "deck-sunshine", "addresses": ["192.0.2.10"], "port": 47989,
        "app": "Steam Big Picture", "backend": "sunshine", "web_port": 47990}
    cfg = AppConfig(sessions=[SessionConfig(name="deck", backend="moonshine")])
    info = play.connect_info("deck", cfg)
    assert (info["name"], info["backend"], info["web_port"]) == (
        "deck-moonshine", "moonshine", None)


def test_connect_info_names_the_announced_stream_name(monkeypatch):
    monkeypatch.setattr(runtime, "lan_ips", list)
    cfg = AppConfig(sessions=[SessionConfig(name="deck", stream_name="Sofa TV")])
    assert play.connect_info("deck", cfg)["name"] == "Sofa-TV"


@pytest.mark.parametrize("pin", ["12a4", "123", "12345", "１２３４", "1234\n", 1234])
def test_pair_needs_four_digits(pin):
    with pytest.raises(FieldErrors) as e:
        play.pair("deck", pin, cfg=_two_backends())
    assert set(e.value.fields) == {"pin"}


def test_pair_dispatches_by_backend(monkeypatch):
    seen = []
    monkeypatch.setattr(moonshine_api, "pair_verified", lambda pin, home, port, unique_id, timeout: (
        seen.append(("moonshine", pin, port)) or True))
    monkeypatch.setattr(sunshine_api, "pair_verified",
                        lambda pin, name, home, web_port, pairing_id="", timeout=0: (
                            seen.append(("sunshine", name, web_port, pairing_id))
                            or False))
    assert play.pair("tv", "1234", cfg=_two_backends()) is True
    assert play.pair("deck", "1234", pairing_id="b" * 32, cfg=_two_backends()) is False
    assert play.pair("deck", "1234", name="phone", cfg=_two_backends()) is False
    assert seen == [("moonshine", "1234", 48089),
                    ("sunshine", "deck", 47990, "b" * 32),
                    ("sunshine", "phone", 47990, "")]


def test_pair_passes_a_given_timeout_to_either_backend(monkeypatch):
    seen = []
    monkeypatch.setattr(moonshine_api, "pair_verified",
                        lambda pin, home, port, unique_id, timeout: seen.append(timeout) or True)
    monkeypatch.setattr(sunshine_api, "pair_verified",
                        lambda pin, name, home, web_port, pairing_id="", timeout=0:
                        seen.append(timeout) or True)
    play.pair("tv", "1234", cfg=_two_backends(), timeout=60)
    play.pair("deck", "1234", cfg=_two_backends(), timeout=60)
    play.pair("deck", "1234", cfg=_two_backends())
    assert seen == [60, 60, 10.0]


def test_pair_passes_the_moonlight_id_to_moonshine(monkeypatch):
    seen = []
    monkeypatch.setattr(moonshine_api, "pair_verified",
                        lambda pin, home, port, unique_id, timeout: seen.append(unique_id) or True)
    play.pair("tv", "1234", client_id="1a2b3c4d5e6f7a84", cfg=_two_backends())
    play.pair("tv", "1234", cfg=_two_backends())              # a 0.9.0 client sends none
    assert seen == ["1a2b3c4d5e6f7a84", moonshine_api.MOONLIGHT_CLIENT_ID]


LOG_ID = "0123456789abcdef"
LOG_LINE = ("INFO moonshine::webserver::pairing: Waiting for pin to be sent at "
            f"http://192.0.2.10:48089/pin?uniqueid={LOG_ID}")


def _pair_ids(monkeypatch, journal, **kw):
    seen, calls = [], []
    monkeypatch.setattr(moonshine_api, "pair_verified",
                        lambda pin, home, port, unique_id, timeout: seen.append(unique_id) or True)
    monkeypatch.setattr(runtime, "load_state", lambda: {"client": "tv", "started": 1700000000})
    monkeypatch.setattr(play, "_run_journal", lambda args: calls.append(args) or journal)
    play.pair("tv", "1234", cfg=_two_backends(), **kw)
    return seen, calls


def test_pair_moonshine_takes_the_waiting_id_from_the_log(monkeypatch):
    seen, calls = _pair_ids(monkeypatch, "other\n" + LOG_LINE + "\n")
    assert seen == [LOG_ID]
    assert calls == [[play.JOURNAL_MATCH, "--since", "@1700000000", "-o", "cat"]]


def test_pair_moonshine_without_a_log_line_uses_the_fixed_id(monkeypatch):
    assert _pair_ids(monkeypatch, "nothing\n")[0] == [moonshine_api.MOONLIGHT_CLIENT_ID]
    assert _pair_ids(monkeypatch, None)[0] == [moonshine_api.MOONLIGHT_CLIENT_ID]


def test_pair_moonshine_explicit_client_id_skips_the_log(monkeypatch):
    seen, calls = _pair_ids(monkeypatch, LOG_LINE, client_id="1a2b3c4d5e6f7a84")
    assert seen == ["1a2b3c4d5e6f7a84"]
    assert calls == []


@pytest.mark.parametrize("client_id", ["1a2b3c4d5e6f7a8", "1a2b3c4d5e6f7a84a",
                                       "1a2b3c4d5e6f7a8g", "../../etc/passwd", 7])
def test_pair_rejects_a_malformed_moonlight_id(client_id):
    with pytest.raises(FieldErrors) as e:
        play.pair("tv", "1234", client_id=client_id, cfg=_two_backends())
    assert set(e.value.fields) == {"client_id"}


def test_pair_api_error_is_pair_failed(monkeypatch):
    def fail(*a, **k):
        raise moonshine_api.MoonshineApiError("no pairing attempt pending")

    monkeypatch.setattr(moonshine_api, "pair_verified", fail)
    with pytest.raises(ActionError) as e:
        play.pair("tv", "1234", cfg=_two_backends())
    assert (e.value.code, e.value.detail) == ("pair_failed", "no pairing attempt pending")


def test_pairings_lists_sunshine_requests_only(monkeypatch):
    monkeypatch.setattr(sunshine_api, "pending_pairings", lambda web_port: [
        {"id": "b" * 32, "name": "phone", "address": "192.0.2.2", "extra": 1}])
    assert play.pairings("deck", _two_backends()) == [
        {"id": "b" * 32, "name": "phone", "address": "192.0.2.2"}]
    assert play.pairings("tv", _two_backends()) == []

    def down(web_port):
        raise sunshine_api.SunshineApiError("unreachable")

    monkeypatch.setattr(sunshine_api, "pending_pairings", down)
    assert play.pairings("deck", _two_backends()) == []


# -- preview -----------------------------------------------------------------

def _running(monkeypatch, client, started):
    monkeypatch.setattr(runtime, "load_state", lambda: (
        {"client": client, "started": started} if client else None))


def _thumb(cfg: AppConfig, name: str, mtime: float):
    path = cfg.get(name).home_dir() / ".cache/podstage/thumb.png"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b"png")
    os.utime(path, (mtime, mtime))
    return path


def test_preview_states(monkeypatch):
    cfg = _cfg()
    _running(monkeypatch, None, 0)
    assert play.preview("deck", cfg).reason == "stopped"
    _running(monkeypatch, "tv", 0)
    assert play.preview("deck", cfg).reason == "stopped"     # another sandbox runs

    now = time.time()
    _running(monkeypatch, "deck", now - 60)
    p = play.preview("deck", cfg)
    assert (p.path, p.reason) == (None, "waiting")           # no frame yet
    _thumb(cfg, "deck", now - 120)
    p = play.preview("deck", cfg)
    assert (p.stale, p.reason) == (True, "waiting")          # previous session
    path = _thumb(cfg, "deck", now - 5)
    p = play.preview("deck", cfg)
    assert (p.path, p.stale, p.reason) == (path, False, "")
    assert str(p.path).endswith(".cache/podstage/thumb.png")

    cfg.get("deck").preview_interval_s = 0
    assert play.preview("deck", cfg).reason == "off"


def test_preview_says_getting_ready_once_a_client_launched_the_app(monkeypatch):
    """The app runs (client-mode written this session) and drew nothing yet."""
    cfg = _cfg()
    now = time.time()
    _running(monkeypatch, "deck", now - 60)
    mode = cfg.get("deck").home_dir() / ".cache/podstage/client-mode"
    mode.parent.mkdir(parents=True, exist_ok=True)
    mode.write_text("1280 800 60\n")
    os.utime(mode, (now - 120, now - 120))
    assert play.preview("deck", cfg).reason == "waiting"     # the previous session's
    os.utime(mode, (now - 30, now - 30))
    assert play.preview("deck", cfg).reason == "getting_ready"
    _thumb(cfg, "deck", now - 120)
    assert play.preview("deck", cfg).reason == "getting_ready"
    _thumb(cfg, "deck", now - 5)
    assert play.preview("deck", cfg).reason == ""


def test_preview_strict_mode_hides_an_old_frame(monkeypatch):
    cfg = _cfg()
    cfg.preview_keep_last = False
    now = time.time()
    _running(monkeypatch, "deck", now - 600)
    _thumb(cfg, "deck", now - play.THUMB_MAX_AGE_S - 5)
    assert play.preview("deck", cfg).reason == "waiting"
    _thumb(cfg, "deck", now - 5)
    assert play.preview("deck", cfg).reason == ""


# -- quality and sandbox patches ---------------------------------------------

def _seed(*sessions: SessionConfig) -> None:
    config.update(lambda c: c.sessions.extend(sessions))


def test_update_sandbox_writes_the_file():
    _seed(SessionConfig(name="deck"))
    out = play.update_sandbox("deck", {"stream_name": "sofa", "preview_interval_s": 0})
    assert (out["name"], out["stream_name"]) == ("deck", "sofa")
    sc = AppConfig.load(config.CONFIG_FILE).get("deck")
    assert (sc.stream_name, sc.preview_interval_s) == ("sofa", 0)


@pytest.mark.parametrize("patch,field", [
    ({"home": "/x"}, "home"),
    ({"preview_interval_s": "10"}, "preview_interval_s"),
    ({"preview_interval_s": True}, "preview_interval_s"),
    ({"backend": "steamlink"}, "backend"),
    ({"moonshine_fec_percent": 101}, "moonshine_fec_percent"),
    ({"dynamic_resolution": 1}, "dynamic_resolution"),
    ({"stream_name": "x" * 64}, "stream_name"),
    ({"stream_name": "sofa\ntv"}, "stream_name"),
    ({"stream_name": "sofa\u202etv"}, "stream_name"),
    ({"moonshine_keyboard_layout": 'de"'}, "moonshine_keyboard_layout"),
    ({"sunshine_extra": {"nvenc_preset": "1;x = y"}}, "sunshine_extra"),
    ({"sunshine_extra": {"bad key": "1"}}, "sunshine_extra"),
    ({"sunshine_extra": ["nvenc_preset"]}, "sunshine_extra"),
])
def test_update_sandbox_rejects_bad_fields(patch, field):
    _seed(SessionConfig(name="deck"))
    before = config.CONFIG_FILE.read_text()
    with pytest.raises(FieldErrors) as e:
        play.update_sandbox("deck", patch)
    assert field in e.value.fields
    assert config.CONFIG_FILE.read_text() == before


def test_update_sandbox_accepts_the_longest_stream_name():
    _seed(SessionConfig(name="deck"))
    assert play.update_sandbox("deck", {"stream_name": "x" * 63})["stream_name"] == "x" * 63


def test_update_sandbox_refuses_dynamic_resolution_on_an_ask_profile():
    # SessionConfig drops it again on load, so the write would vanish silently.
    _seed(SessionConfig(name="deck", resolution="ask"))
    with pytest.raises(FieldErrors) as e:
        play.update_sandbox("deck", {"dynamic_resolution": True})
    assert set(e.value.fields) == {"dynamic_resolution"}


def test_update_sandbox_leaves_a_passed_config_alone():
    # A page config changed in memory stops adopting foreign writes.
    _seed(SessionConfig(name="deck"))
    cfg = AppConfig.load(config.CONFIG_FILE)
    play.update_sandbox("deck", {"stream_name": "sofa"}, cfg)
    assert cfg.get("deck").stream_name == ""


@pytest.mark.parametrize("client", ["deck", None])
def test_update_sandbox_refuses_a_backend_change_while_its_session_runs(monkeypatch, client):
    """The running server and its pairings stay the old backend's; a session
    without a known owner may be this sandbox's."""
    _seed(SessionConfig(name="deck"))
    monkeypatch.setattr(runtime, "status", lambda: runtime.RuntimeStatus(True, client=client))
    before = config.CONFIG_FILE.read_text()
    with pytest.raises(ActionError) as e:
        play.update_sandbox("deck", {"backend": "moonshine"})
    assert (e.value.code, e.value.status) == ("session_running", 409)
    assert config.CONFIG_FILE.read_text() == before


def test_update_sandbox_switches_the_backend_beside_another_session(monkeypatch):
    _seed(SessionConfig(name="deck"), SessionConfig(name="tv", sunshine_port_base=48089))
    monkeypatch.setattr(runtime, "status", lambda: runtime.RuntimeStatus(True, client="tv"))
    assert play.update_sandbox("deck", {"backend": "moonshine"})["backend"] == "moonshine"


def test_update_sandbox_keeps_the_same_backend_while_its_session_runs(monkeypatch):
    _seed(SessionConfig(name="deck"))
    monkeypatch.setattr(runtime, "status", lambda: runtime.RuntimeStatus(True, client="deck"))
    out = play.update_sandbox("deck", {"backend": "sunshine", "stream_name": "sofa"})
    assert (out["backend"], out["stream_name"]) == ("sunshine", "sofa")


def test_update_sandbox_backend_change_waits_for_no_start(monkeypatch):
    _seed(SessionConfig(name="deck"))
    monkeypatch.setattr(runtime, "status", lambda: runtime.RuntimeStatus(False))
    monkeypatch.setattr(locks, "SESSION_WAIT", 0.0)
    with locks.session_lock(), pytest.raises(ActionError) as e:
        play.update_sandbox("deck", {"backend": "moonshine"})
    assert (e.value.code, e.value.status) == ("busy", 409)


def test_update_sandbox_of_an_unknown_sandbox_is_not_found():
    _seed(SessionConfig(name="deck"))
    with pytest.raises(NotFound):
        play.update_sandbox("tv", {"stream_name": "sofa"})


def test_apply_quality_needs_a_live_config_backend():
    _seed(SessionConfig(name="tv", backend="moonshine"))
    with pytest.raises(ActionError) as e:
        play.apply_quality("tv", {"nvenc_preset": "4"})
    assert e.value.code == "no_live_config"


def test_apply_quality_saves_and_applies_while_running(monkeypatch):
    _seed(SessionConfig(name="deck", sunshine_extra={"gamepad": "ds4"}))
    pushed = []
    monkeypatch.setattr(sunshine_api, "set_options",
                        lambda changes, web_port: pushed.append((changes, web_port)))
    monkeypatch.setattr(sunshine_api, "restart", lambda web_port: pushed.append("restart"))
    monkeypatch.setattr(runtime, "status", lambda: runtime.RuntimeStatus(False))
    assert play.apply_quality("deck", {"nvenc_preset": "4"}) == {
        "saved": True, "applied": False, "error": ""}
    assert pushed == []

    monkeypatch.setattr(runtime, "status",
                        lambda: runtime.RuntimeStatus(True, client="deck"))
    out = play.apply_quality("deck", {"nvenc_preset": "5", "gamepad": "ds5"})
    assert out == {"saved": True, "applied": True, "error": ""}
    # The pad binds at container start: saved, never pushed live.
    assert pushed == [({"nvenc_preset": "5"}, 47990), "restart"]
    extra = AppConfig.load(config.CONFIG_FILE).get("deck").sunshine_extra
    assert extra == {"gamepad": "ds5", "nvenc_preset": "5"}


def test_apply_quality_reports_a_failed_live_apply(monkeypatch):
    _seed(SessionConfig(name="deck"))
    monkeypatch.setattr(runtime, "status", lambda: runtime.RuntimeStatus(True))

    def down(changes, web_port):
        raise sunshine_api.SunshineApiError("sunshine API unreachable")

    monkeypatch.setattr(sunshine_api, "set_options", down)
    out = play.apply_quality("deck", {"nvenc_preset": "5"})
    assert out == {"saved": True, "applied": False, "error": "sunshine API unreachable"}
    assert AppConfig.load(config.CONFIG_FILE).get("deck").sunshine_extra == {
        "nvenc_preset": "5"}


# -- logs --------------------------------------------------------------------

def _journal(monkeypatch, out: str | None):
    calls = []
    monkeypatch.setattr(play, "_run_journal", lambda args: calls.append(args) or out)
    return calls


def test_logs_parses_the_journal_and_returns_the_last_cursor(monkeypatch):
    entries = [{"__CURSOR": "s=1", "__REALTIME_TIMESTAMP": "1797281622250658",
                "MESSAGE": "sunshine ready"},
               {"__CURSOR": "s=2", "__REALTIME_TIMESTAMP": "1797281622250790",
                "MESSAGE": [104, 105]}]
    out = "\n".join([*(json.dumps(e) for e in entries), "not json"])
    calls = _journal(monkeypatch, out)
    got = play.logs(limit=5000)
    assert [ln["msg"] for ln in got["lines"]] == ["sunshine ready", "hi"]
    assert got["cursor"] == "s=2" and got["lines"][0]["t"].startswith("2026-")
    assert "-n" in calls[0] and calls[0][calls[0].index("-n") + 1] == "1000"
    assert calls[0][-1] == play.JOURNAL_MATCH

    play.logs("s=2", limit=0)
    assert "--after-cursor=s=2" in calls[1]
    assert calls[1][calls[1].index("-n") + 1] == "1"


def test_logs_without_journalctl_keeps_the_cursor(monkeypatch):
    _journal(monkeypatch, None)
    assert play.logs("s=7") == {"lines": [], "cursor": "s=7"}


def test_journal_tail_args_are_what_the_logs_page_runs():
    assert play.journal_tail_args() == [
        "-f", "-n", "200", "-o", "short-precise", "CONTAINER_NAME=podstage-runtime"]


# -- state -------------------------------------------------------------------

def test_state_lists_every_sandbox_with_its_blockers(monkeypatch):
    _world(monkeypatch, logged_in=False)
    monkeypatch.setattr(runtime, "status", lambda: pytest.fail("snapshot given"))
    body = play.state(monitor.Snapshot(False), _cfg(ask="ask-box"),
                      [{"id": "j1", "state": "running"}])
    assert body["session"]["running"] is False and body["session"]["since"] is None
    assert [(s["name"], s["state"], [b["code"] for b in s["blockers"]])
            for s in body["sandboxes"]] == [
        ("deck", "blocked", ["no_login"]),
        ("tv", "blocked", ["no_login"]),
        ("ask-box", "blocked", ["no_login", "resolution_needed"])]
    assert body["jobs"] == [{"id": "j1", "state": "running"}]
    assert body["config_rev"] == config.revision()


def test_state_of_a_running_session(monkeypatch):
    _world(monkeypatch, busy=True)
    monkeypatch.setattr(runtime, "load_state", lambda: {"client": "deck", "started": 1700})
    snap = monitor.Snapshot(True, client_profile="deck", backend="sunshine",
                            game=monitor.ActiveGame(570, "Dota 2"),
                            perf=monitor.GamePerf(30, 59.9))
    body = play.state(snap, _cfg())
    s = body["session"]
    assert (s["running"], s["sandbox"], s["since"]) == (True, "deck", 1700)
    assert s["game"] == {"app_id": 570, "name": "Dota 2"}
    assert s["perf"] == {"samples": 30, "fps": 59.9} and s["gpu"] is None
    states = {x["name"]: (x["state"], [b["code"] for b in x["blockers"]])
              for x in body["sandboxes"]}
    # The running sandbox does not block itself; every other one is blocked
    # by it, in table order.
    assert states == {"deck": ("running", []),
                      "tv": ("blocked", ["other_session", "busy"])}


def test_state_carries_the_nvenc_session_count(monkeypatch):
    _world(monkeypatch)
    snap = monitor.Snapshot(True, client_profile="deck", backend="sunshine",
                            gpu=monitor.GpuStats(name="GPU", encoder_sessions=2))
    body = play.state(snap, _cfg())
    assert body["session"]["gpu"]["encoder_sessions"] == 2


def test_state_carries_the_desktop_warning(monkeypatch):
    _world(monkeypatch)
    monkeypatch.setattr(runtime, "load_state", lambda: {"client": "deck", "started": 1700})
    snap = monitor.Snapshot(True, client_profile="deck", backend="sunshine",
                            desktop_steam=True, desktop_games=["Example Game"])
    s = play.state(snap, _cfg())["session"]
    assert (s["desktop_steam"], s["desktop_games"]) == (True, ["Example Game"])
    s = play.state(monitor.Snapshot(False, desktop_steam=True), _cfg())["session"]
    assert (s["desktop_steam"], s["desktop_games"]) == (False, [])


def test_state_names_sandboxes_whose_game_starts_the_mo2_window(monkeypatch):
    _world(monkeypatch)
    mo2 = "/opt/games/mods/ModOrganizer.exe"
    cfg = AppConfig(sessions=[
        SessionConfig(name="deck", games=[
            GameEntry(id="plain", name="Plain", target="/opt/games/plain/game.exe"),
            GameEntry(id="mods", name="Mods", target=mo2, args="-p Default")]),
        SessionConfig(name="tv", sunshine_port_base=48089, games=[
            GameEntry(id="direct", name="Direct", target=mo2,
                      args='"moshortcut://:Example Launcher"')]),
        SessionConfig(name="guest", sunshine_port_base=48189)])
    body = play.state(monitor.Snapshot(False), cfg)
    assert {s["name"]: s["mo2_window"] for s in body["sandboxes"]} == {
        "deck": True, "tv": False, "guest": False}


# -- CLI on the actions ------------------------------------------------------

def test_cli_pair_hints_come_from_connect_info(monkeypatch):
    monkeypatch.setattr(runtime, "lan_ips", list)
    assert cli._pair_hints("deck", _two_backends()) == [
        "  Moonlight lists it as: deck-sunshine",
        "  Pair once at https://localhost:47990  (sunshine web UI)",
        "  or: podstage session pair deck <PIN>  (PIN shown by Moonlight)"]
    assert cli._pair_hints("tv", _two_backends()) == [
        "  Moonlight lists it as: tv-moonshine",
        "  Pair once: podstage session pair tv <PIN>  (PIN shown by Moonlight)"]


def _pair_args(name, pin, device=None):
    return argparse.Namespace(name=name, pin=pin, device=device)


def test_cli_pair_goes_through_the_action(monkeypatch, capsys):
    _seed(SessionConfig(name="deck"), SessionConfig(name="tv", backend="moonshine"))
    seen = []
    monkeypatch.setattr(sunshine_api, "pair_verified",
                        lambda pin, name, home, web_port, pairing_id="", timeout=0: (
                            seen.append((pin, name, web_port)) or True))
    assert cli.cmd_session_pair(_pair_args("deck", "1234", "phone")) == 0
    assert seen == [("1234", "phone", 47990)]
    assert capsys.readouterr().out.strip() == "Paired 'phone' with session 'deck'."

    def missing(*a, **k):
        raise moonshine_api.MoonshineApiError("no pairing attempt pending; "
                                              "start it in Moonlight first")

    monkeypatch.setattr(moonshine_api, "pair_verified", missing)
    assert cli.cmd_session_pair(_pair_args("tv", "1234")) == 1
    assert capsys.readouterr().err.strip() == (
        "pair failed: no pairing attempt pending; start it in Moonlight first "
        "(is the session running?)")
    assert cli.cmd_session_pair(_pair_args("tv", "12")) == 1
    assert capsys.readouterr().err.strip() == "pair failed: pin: must be four digits"


def test_state_says_which_sandboxes_follow_the_client_resolution(monkeypatch):
    """The fixed resolution of a sandbox that follows its client is only the
    canvas before a connect: the tiles show Auto for it."""
    _world(monkeypatch)
    cfg = AppConfig(sessions=[
        SessionConfig(name="deck", resolution="1080p60"),
        SessionConfig(name="tv", resolution="1080p60", dynamic_resolution=False,
                      sunshine_port_base=48089),
        SessionConfig(name="guest", resolution="ask", sunshine_port_base=48189)])
    body = play.state(monitor.Snapshot(False), cfg)
    assert {s["name"]: s["dynamic_resolution"] for s in body["sandboxes"]} == {
        "deck": True, "tv": False, "guest": False}
