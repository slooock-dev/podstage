"""containers/runtime/touch-pin.sh against stub gamescopectl and xprop.

The script runs in the image as gamescope's child; here the two tools are
shell stubs on PATH that log their arguments, so the pin logic, the log
lines and the exec of the target run without a container.
"""
import os
import shutil
import subprocess
from pathlib import Path

import pytest

from podstage import resources

SCRIPT = resources.ROOT / "containers" / "runtime" / "touch-pin.sh"

pytestmark = pytest.mark.skipif(shutil.which("bash") is None, reason="needs bash")

XPROP_LINES = (
    "STEAM_TOUCH_CLICK_MODE:  not found.",
    "STEAM_TOUCH_CLICK_MODE(CARDINAL) = 4",
    "STEAM_TOUCH_CLICK_MODE(CARDINAL) = 1",
    "STEAM_TOUCH_CLICK_MODE(CARDINAL) = 1",
    "STEAM_TOUCH_CLICK_MODE(CARDINAL) = 4",
)


def _stub(path: Path, body: str) -> None:
    path.write_text("#!/usr/bin/env bash\n" + body)
    path.chmod(0o755)


def _run(tmp_path: Path, gamescopectl_rc: int = 0,
         **env: str) -> tuple[subprocess.CompletedProcess, int, Path]:
    bindir = tmp_path / "bin"
    bindir.mkdir()
    log = tmp_path / "calls.log"
    _stub(bindir / "gamescopectl",
          f'echo "gamescopectl $*" >> "{log}"\nexit {gamescopectl_rc}\n')
    lines = "".join(f"echo '{line}'\n" for line in XPROP_LINES)
    _stub(bindir / "xprop", f'echo "xprop $*" >> "{log}"\n{lines}')
    _stub(bindir / "target", 'echo "$$"; printf "<%s>\\n" "$@"\n')
    full_env = {k: v for k, v in os.environ.items()
                if k not in ("PS_TOUCH_CLICK_MODE", "PS_MODE")}
    full_env["PATH"] = f"{bindir}:{full_env.get('PATH', '/usr/bin:/bin')}"
    full_env.update(env)
    proc = subprocess.Popen(
        ["bash", str(SCRIPT), "target", "-gamepadui", "a b", ""],
        env=full_env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    # stderr reaches EOF only after the background watcher exited too.
    out, err = proc.communicate(timeout=20)
    result = subprocess.CompletedProcess(proc.args, proc.returncode, out, err)
    return result, proc.pid, log


def _calls(log: Path) -> list[str]:
    return log.read_text().splitlines() if log.exists() else []


def _assert_exec(result: subprocess.CompletedProcess, pid: int) -> None:
    """The target replaced the script (same PID) and got its arguments as
    given, empty and space-containing ones included."""
    assert result.returncode == 0
    lines = result.stdout.splitlines()
    assert lines[0] == str(pid)
    assert lines[1:] == ["<-gamepadui>", "<a b>", "<>"]


def test_pins_once_and_resets_only_on_a_differing_steam_write(tmp_path):
    result, pid, log = _run(tmp_path)
    _assert_exec(result, pid)
    calls = _calls(log)
    assert "xprop -spy -root STEAM_TOUCH_CLICK_MODE" in calls
    sets = [c for c in calls if c.startswith("gamescopectl")]
    # Start, then the two writes of 4; the writes of 1 and the
    # "not found" line leave gamescope alone.
    assert sets == ["gamescopectl touch_click_mode 1"] * 3
    assert result.stderr.splitlines() == [
        "[podstage] touch click mode pinned to 1",
        ("[podstage] touch click mode pin stopped, "
         "pointer input in Big Picture may be dead"),
    ]


def test_pin_value_comes_from_the_env(tmp_path):
    result, pid, log = _run(tmp_path, PS_TOUCH_CLICK_MODE="4")
    _assert_exec(result, pid)
    sets = [c for c in _calls(log) if c.startswith("gamescopectl")]
    assert sets == ["gamescopectl touch_click_mode 4"] * 3
    assert "[podstage] touch click mode pinned to 4" in result.stderr


@pytest.mark.parametrize("env", [{"PS_TOUCH_CLICK_MODE": "steam"},
                                 {"PS_MODE": "desktop"}])
def test_steam_choice_and_desktop_mode_only_exec(tmp_path, env):
    result, pid, log = _run(tmp_path, **env)
    _assert_exec(result, pid)
    assert _calls(log) == []
    assert result.stderr == ""


def test_failing_gamescopectl_still_starts_the_command(tmp_path):
    result, pid, log = _run(tmp_path, gamescopectl_rc=1)
    _assert_exec(result, pid)
    assert result.stderr.splitlines()[0] == (
        "[podstage] (warning) touch click mode pin: gamescopectl failed")
    assert "pinned" not in result.stderr
    assert _calls(log)[0] == "gamescopectl touch_click_mode 1"
