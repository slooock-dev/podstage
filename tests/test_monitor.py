"""Tests for the telemetry parsers (no hardware, no subprocesses)."""

import json
import os
import re
import time

from podstage.core import monitor

# intel_gpu_top -J streams an array of period samples; the first one right
# after startup is typically all zeros.
_IGT_STREAM = """[
{
  "period": {"duration": 300.1, "unit": "ms"},
  "engines": {
    "Render/3D/0": {"busy": 0.0, "sema": 0.0, "wait": 0.0, "unit": "%"},
    "Video/0": {"busy": 0.0, "sema": 0.0, "wait": 0.0, "unit": "%"}
  }
},
{
  "period": {"duration": 300.0, "unit": "ms"},
  "engines": {
    "Render/3D/0": {"busy": 42.6, "sema": 0.0, "wait": 0.0, "unit": "%"},
    "Video/0": {"busy": 12.0, "sema": 0.0, "wait": 0.0, "unit": "%"}
  }
}
"""


def test_parse_intel_gpu_top_uses_last_sample():
    stats = monitor._parse_intel_gpu_top(_IGT_STREAM)
    assert stats is not None
    assert stats.util_pct == 43  # 42.6 rounded, from the LAST sample
    assert stats.name == "Intel GPU"
    assert stats.mem_used_mb is None  # i915/xe expose no VRAM counters
    assert stats.encoder_sessions is None


def test_parse_intel_gpu_top_tolerates_truncated_tail():
    # The sampling timeout usually kills the tool mid-object; the trailing
    # fragment must be ignored, not crash the parser.
    truncated = _IGT_STREAM + ',\n{\n  "period": {"duration": 3'
    stats = monitor._parse_intel_gpu_top(truncated)
    assert stats is not None and stats.util_pct == 43


def test_parse_intel_gpu_top_empty_or_garbage():
    assert monitor._parse_intel_gpu_top("") is None
    assert monitor._parse_intel_gpu_top("intel_gpu_top: PMU failed") is None
    assert monitor._parse_intel_gpu_top('{"engines": {}}') is None


# -- game perf (the in-container probe's JSON in the shared tmpfs) ----------

def _write_perf(tmp_path, payload: str, age_s: float = 0.0):
    path = tmp_path / "perf.json"
    path.write_text(payload)
    if age_s:
        stamp = time.time() - age_s
        os.utime(path, (stamp, stamp))
    return path


def test_game_perf_reads_probe_sample(tmp_path):
    _write_perf(tmp_path, json.dumps({
        "schema": 1, "source": "gamescope_control", "ts": 1, "app_id": 620,
        "samples": 59, "fps": 59.4}))
    perf = monitor.game_perf(tmp_path / "perf.json")
    assert perf is not None
    assert perf.samples == 59 and perf.fps == 59.4


def test_game_perf_idle_window_is_not_an_error(tmp_path):
    # Probe alive, nothing presented: a real answer, distinct from "no probe".
    _write_perf(tmp_path, json.dumps({"schema": 1, "app_id": 769, "samples": 0}))
    perf = monitor.game_perf(tmp_path / "perf.json")
    assert perf is not None
    assert perf.samples == 0 and perf.fps is None


def test_game_perf_stale_file_is_dropped(tmp_path):
    _write_perf(tmp_path, json.dumps({"samples": 60, "fps": 60.0}),
                age_s=monitor.PERF_MAX_AGE_S + 5)
    assert monitor.game_perf(tmp_path / "perf.json") is None


def test_game_perf_missing_or_garbage(tmp_path):
    assert monitor.game_perf(tmp_path / "perf.json") is None  # probe never ran
    _write_perf(tmp_path, '{"samples": 12, "fps":')  # caught mid-write
    assert monitor.game_perf(tmp_path / "perf.json") is None
    _write_perf(tmp_path, "[1, 2, 3]")  # valid JSON, wrong shape
    assert monitor.game_perf(tmp_path / "perf.json") is None


def test_game_perf_ignores_nonsense_values(tmp_path):
    _write_perf(tmp_path, json.dumps({"app_id": 0, "samples": 3, "fps": 0}))
    perf = monitor.game_perf(tmp_path / "perf.json")
    assert perf is not None
    assert perf.fps is None


# -- host CPU / RAM ---------------------------------------------------------
#
# Whole machine on purpose: the session's own cgroup used to be located
# through the labwc command line, which the moonshine backend never runs, so
# both meters simply stayed empty there.

_STAT = ("cpu  100 20 30 400 50 0 0 0 0 0\n"
         "cpu0 50 10 15 200 25 0 0 0 0 0\n"
         "intr 1234\n")

_MEMINFO = ("MemTotal:       32432124 kB\n"
            "MemFree:         1000000 kB\n"
            "MemAvailable:   17000000 kB\n"
            "Buffers:          123456 kB\n")


def _patch_proc(monkeypatch, stat: str, meminfo: str):
    real = monitor.Path

    class _P(type(real("/"))):
        def read_text(self, *a, **kw):
            if str(self) == "/proc/stat":
                return stat
            if str(self) == "/proc/meminfo":
                return meminfo
            return real(str(self)).read_text(*a, **kw)

    monkeypatch.setattr(monitor, "Path", _P)


def test_proc_stat_cpu_counts_iowait_as_idle(monkeypatch):
    """iowait is not the CPU doing work; counting it busy would show a machine
    waiting on disk as saturated. Only the aggregate ``cpu`` line counts, the
    per-core lines below it would double everything."""
    _patch_proc(monkeypatch, _STAT, _MEMINFO)
    total = 100 + 20 + 30 + 400 + 50
    assert monitor._proc_stat_cpu() == (100 + 20 + 30, total)


def test_proc_stat_cpu_rejects_a_garbage_first_line(monkeypatch):
    _patch_proc(monkeypatch, "not a cpu line\n", _MEMINFO)
    assert monitor._proc_stat_cpu() is None


def test_meminfo_used_excludes_reclaimable_cache(monkeypatch):
    """"In use" means MemTotal - MemAvailable: page cache is reclaimable and
    counting it as used would show every idle machine as nearly full."""
    _patch_proc(monkeypatch, _STAT, _MEMINFO)
    used, total = monitor._meminfo_mb()
    assert total == 32432124 >> 10
    assert used == (32432124 - 17000000) >> 10


def test_host_stats_survives_unreadable_proc(monkeypatch):
    """A missing reading must blank one meter, not raise into the poll thread."""
    monkeypatch.setattr(monitor, "_proc_stat_cpu", lambda: None)
    monkeypatch.setattr(monitor, "_meminfo_mb", lambda: (None, None))
    stats = monitor.host_stats(sample_interval=0)
    assert (stats.cpu_pct, stats.mem_used_mb, stats.mem_total_mb) == (None, None, None)


def test_host_stats_cpu_percentage_over_the_interval(monkeypatch):
    """Two samples, busy grew by 50 of 100 total jiffies."""
    samples = iter([(100, 1000), (150, 1100)])
    monkeypatch.setattr(monitor, "_proc_stat_cpu", lambda: next(samples))
    monkeypatch.setattr(monitor, "_meminfo_mb", lambda: (8, 16))
    stats = monitor.host_stats(sample_interval=0)
    assert stats.cpu_pct == 50.0
    assert (stats.mem_used_mb, stats.mem_total_mb) == (8, 16)


def test_snapshot_desktop_fields(monkeypatch):
    """Filled from the owning profile, read from the config file at call time."""
    from podstage import config
    from podstage.config import AppConfig, SessionConfig
    from podstage.core import games, runtime
    AppConfig(sessions=[SessionConfig(name="deck")]).save(config.CONFIG_FILE)
    for name in ("active_game", "gpu_stats", "host_stats", "game_perf"):
        monkeypatch.setattr(monitor, name, lambda: None)
    seen: list = []

    def conflicts(sc, *a, **kw):
        seen.append(sc.name)
        return games.DesktopConflicts(True, ["Example Modlist"])

    monkeypatch.setattr(games, "desktop_conflicts", conflicts)
    monkeypatch.setattr(runtime, "status",
                        lambda: runtime.RuntimeStatus(True, client="deck"))
    snap = monitor.snapshot()
    assert (snap.desktop_steam, snap.desktop_games) == (True, ["Example Modlist"])
    assert seen == ["deck"]
    # Stopped, or owned by a profile podstage does not know: nothing read.
    for st in (runtime.RuntimeStatus(False), runtime.RuntimeStatus(True, client="gone")):
        monkeypatch.setattr(runtime, "status", lambda st=st: st)
        snap = monitor.snapshot()
        assert (snap.desktop_steam, snap.desktop_games) == (False, [])
    assert seen == ["deck"]


def test_snapshot_desktop_failure_keeps_running_state(monkeypatch):
    """A failing desktop scan (a hand-edited host_lock regex) never hides
    the running session."""
    from podstage import config
    from podstage.config import AppConfig, SessionConfig
    from podstage.core import games, runtime
    AppConfig(sessions=[SessionConfig(name="deck")]).save(config.CONFIG_FILE)
    for name in ("active_game", "gpu_stats", "host_stats", "game_perf"):
        monkeypatch.setattr(monitor, name, lambda: None)

    def broken(sc, *a, **kw):
        raise re.error("unterminated character set")

    monkeypatch.setattr(games, "desktop_conflicts", broken)
    monkeypatch.setattr(runtime, "status",
                        lambda: runtime.RuntimeStatus(True, client="deck"))
    snap = monitor.snapshot()
    assert snap.running and snap.client_profile == "deck"
    assert (snap.desktop_steam, snap.desktop_games) == (False, [])


def _boom(*a, **kw):
    raise AssertionError("stat call")


def _patch_stats(monkeypatch, running: bool):
    from podstage.core import runtime
    for name in ("gpu_stats", "host_stats", "_desktop_conflicts"):
        monkeypatch.setattr(monitor, name, _boom)
    monkeypatch.setattr(monitor, "active_game", lambda: None)
    monkeypatch.setattr(monitor, "game_perf", lambda: monitor.GamePerf(3, 59.0))
    monkeypatch.setattr(runtime, "status",
                        lambda: runtime.RuntimeStatus(running, client="deck"))


def test_light_snapshot_skips_stats(monkeypatch):
    _patch_stats(monkeypatch, True)
    snap = monitor.snapshot(light=True, conflicts=False)
    assert snap.running is True
    assert snap.gpu is None and snap.host is None
    assert snap.perf is not None and snap.perf.fps == 59.0
    assert (snap.desktop_steam, snap.desktop_games) == (False, [])


def test_snapshot_without_session_calls_no_stats(monkeypatch):
    _patch_stats(monkeypatch, False)
    assert monitor.snapshot().running is False
    assert monitor.snapshot(light=True, conflicts=False).running is False


def test_snapshot_reads_the_login_session_while_running(monkeypatch, tmp_path):
    """``login`` from the state file, ``logged_in`` only for a login session;
    light or not, nothing while stopped."""
    from podstage.core import runtime, sandbox
    _patch_stats(monkeypatch, True)
    home = tmp_path / "deck"
    seen: list = []
    monkeypatch.setattr(sandbox, "steam_logged_in", lambda h: seen.append(h) or True)
    monkeypatch.setattr(runtime, "load_state",
                        lambda: {"client": "deck", "home_dir": str(home), "login": True})
    monkeypatch.setattr(monitor, "_desktop_conflicts", lambda client: None)
    for snap in (monitor.snapshot(light=True, conflicts=False),
                 monitor.snapshot(light=True)):
        assert (snap.login, snap.logged_in) == (True, True)
    assert seen == [home, home]
    monkeypatch.setattr(runtime, "load_state",
                        lambda: {"client": "deck", "home_dir": str(home)})
    snap = monitor.snapshot(light=True, conflicts=False)
    assert (snap.login, snap.logged_in) == (False, False) and len(seen) == 2
    _patch_stats(monkeypatch, False)
    snap = monitor.snapshot()
    assert (snap.login, snap.logged_in) == (False, False) and len(seen) == 2


def test_snapshot_reads_the_first_frame_while_running(monkeypatch, tmp_path):
    from podstage.core import runtime
    _patch_stats(monkeypatch, True)
    state = {"client": "deck", "home_dir": str(tmp_path), "started": 1, "preview": True}
    monkeypatch.setattr(runtime, "load_state", lambda: state)
    monkeypatch.setattr(monitor, "_desktop_conflicts", lambda client: None)
    assert monitor.snapshot(light=True, conflicts=False).first_frame is False
    thumb = tmp_path / ".cache/podstage/thumb.png"
    thumb.parent.mkdir(parents=True)
    thumb.write_text("x")
    assert monitor.snapshot(light=True, conflicts=False).first_frame is True
    _patch_stats(monkeypatch, False)
    assert monitor.snapshot().first_frame is None
