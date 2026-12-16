"""Tray texts and states (stdlib-only)."""

import pytest

from podstage.core import monitor
from podstage.ui import i18n, traytext
from podstage.ui.traytext import TrayInput, TraySession


@pytest.fixture(autouse=True)
def _english():
    i18n.set_language("en")
    yield
    i18n.set_language("en")


def _one(**kw) -> TrayInput:
    base = {"sessions": (TraySession("stream-a", "sunshine", "Game", 60.0),),
            "gpu_pct": 45, "cpu_pct": 20.0}
    base.update(kw)
    return TrayInput(**base)


def test_status_line_running_with_load():
    assert traytext.status_line(_one()) == (
        "● stream-a · sunshine · Game · 60 fps · GPU 45 % · CPU 20 %")


def test_status_line_without_load_drops_figures():
    assert traytext.status_line(_one(load=False)) == "● stream-a · sunshine · Game"


def test_status_line_stopped():
    assert traytext.status_line(TrayInput()) == "○ stopped"
    assert traytext.status_lines(TrayInput()) == ["○ stopped"]


def test_missing_figures_are_left_out():
    i = _one(sessions=(TraySession("stream-a", "sunshine", "", None),),
             gpu_pct=None)
    assert traytext.status_line(i) == "● stream-a · sunshine · CPU 20 %"


def test_status_lines_one_per_session():
    i = TrayInput(sessions=(TraySession("stream-a", "sunshine", "Game", 60.0),
                            TraySession("stream-b", "moonshine", "", 30.0)),
                  gpu_pct=45, cpu_pct=20.0)
    assert traytext.status_lines(i) == [
        "● stream-a · sunshine · Game · 60 fps · GPU 45 % · CPU 20 %",
        "● stream-b · moonshine · 30 fps"]


def test_icon_state_priority():
    run = TraySession("stream-a")
    assert traytext.icon_state(TrayInput()) == "idle"
    assert traytext.icon_state(TrayInput(sessions=(run,))) == "running"
    causes = [{"fails": 1}, {"web": "stopped"}, {"pairings": ("steamdeck",)},
              {"requests": ("steamdeck",)}]
    for cause in causes:
        assert traytext.icon_state(TrayInput(**cause)) == "attention"
        assert traytext.icon_state(TrayInput(sessions=(run,), **cause)) == "attention"
    # Warnings alone and a switched-off web service are not attention.
    assert traytext.icon_state(TrayInput(warns=3, web="off")) == "idle"
    assert traytext.icon_state(TrayInput(web="running")) == "idle"


def test_icon_state_running_with_any_session():
    i = TrayInput(sessions=(TraySession("a"), TraySession("b")))
    assert i.running and traytext.icon_state(i) == "running"


def test_tooltip_names_the_reason():
    assert traytext.tooltip(TrayInput()) == "podstage\n○ stopped"
    assert traytext.tooltip(TrayInput(pairings=("steamdeck",))) == (
        "podstage\n○ stopped\nMoonlight client 'steamdeck' waits for pairing.")
    assert traytext.tooltip(TrayInput(web="stopped")).endswith(
        "Web service: stopped")
    assert traytext.tooltip(TrayInput(fails=2, warns=1)).endswith(
        "Setup: 3 problem(s)")


def test_setup_entry_counts():
    assert traytext.setup_entry(TrayInput()) == ""
    assert traytext.setup_entry(TrayInput(fails=1, warns=1)) == "Setup: 2 problem(s)"


def test_from_snapshot_builds_one_session():
    snap = monitor.Snapshot(
        True, client_profile="stream-a", backend="sunshine",
        game=monitor.ActiveGame(1, "Game"), gpu=monitor.GpuStats(util_pct=45),
        host=monitor.HostStats(cpu_pct=20.0), perf=monitor.GamePerf(5, 60.0))
    i = traytext.from_snapshot(snap, load=True, fails=1)
    assert i.sessions == (TraySession("stream-a", "sunshine", "Game", 60.0),)
    assert (i.gpu_pct, i.cpu_pct, i.fails) == (45, 20.0, 1)
    assert traytext.from_snapshot(monitor.Snapshot(False), load=True).running is False


def test_german_texts_reach_the_tray():
    i18n.set_language("de")
    assert traytext.status_line(TrayInput()) == "○ gestoppt"
    assert traytext.setup_entry(TrayInput(fails=2)) == "Setup: 2 Problem(e)"
    assert traytext.attention_reason(TrayInput(requests=("x",))) == (
        "Gerät 'x' bittet um Zugriff.")
    assert traytext.attention_reason(TrayInput(pairings=("x",))) == (
        "Moonlight-Client 'x' wartet aufs Pairing.")
    assert traytext.attention_reason(TrayInput(web="stopped")) == "Web-Service: gestoppt"


def test_ended_notice_holds_one_poll():
    n = traytext.EndedNotice()
    assert n.update(True, "stream-a") is None
    assert n.update(False, "") is None          # held
    assert n.update(False, "") == "stream-a"    # notified one poll later
    assert n.update(False, "") is None


def test_ended_notice_dropped_by_same_sandbox_restart():
    n = traytext.EndedNotice()
    n.update(True, "stream-a")
    n.update(False, "")
    assert n.update(True, "stream-a") is None
    assert n.update(False, "") is None          # a later real end is held again
    assert n.update(False, "") == "stream-a"


def test_ended_notice_other_sandbox_notifies():
    n = traytext.EndedNotice()
    n.update(True, "stream-a")
    n.update(False, "")
    assert n.update(True, "stream-b") == "stream-a"


def test_ended_notice_own_stop_is_silent():
    n = traytext.EndedNotice()
    n.update(True, "stream-a")
    assert n.update(False, "", own_stop=True) is None
    assert n.update(False, "") is None
