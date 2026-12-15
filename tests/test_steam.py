import shutil
import subprocess
from pathlib import Path

import pytest

from podstage.core import steam


def _make_library(root: Path) -> None:
    (root / "steamapps/common").mkdir(parents=True)


def test_library_folders_parses_vdf(tmp_path: Path):
    main = tmp_path / "Steam"
    extra = tmp_path / "Data/SteamLibrary"
    _make_library(main)
    _make_library(extra)

    vdf = main / "steamapps/libraryfolders.vdf"
    vdf.write_text(
        '"libraryfolders"\n{\n'
        f'\t"0"\n\t{{\n\t\t"path"\t\t"{main}"\n\t}}\n'
        f'\t"1"\n\t{{\n\t\t"path"\t\t"{extra}"\n\t}}\n'
        "}\n"
    )

    folders = steam.library_folders(main)
    paths = [f.path for f in folders]
    assert main in paths and extra in paths
    assert folders[0].common == main / "steamapps/common"


def test_library_folders_includes_root_without_vdf(tmp_path: Path):
    main = tmp_path / "Steam"
    _make_library(main)
    folders = steam.library_folders(main)
    assert [f.path for f in folders] == [main]


def test_find_steam_root_none(tmp_path: Path, monkeypatch):
    monkeypatch.setattr(steam, "_STEAM_ROOT_CANDIDATES", [tmp_path / "absent"])
    assert steam.find_steam_root() is None


# The real lookup: the autouse fixture in conftest replaces it per test.
_REAL_PGREP_STEAM = steam.pgrep_steam


def _pids(out: str) -> set[int]:
    return {int(ln.split()[0]) for ln in out.splitlines() if ln.strip()}


@pytest.fixture
def real_pgrep(monkeypatch):
    if shutil.which("pgrep") is None:
        pytest.skip("no pgrep")
    monkeypatch.setattr(steam, "pgrep_steam", _REAL_PGREP_STEAM)


def _waiting(argv: list[str]) -> subprocess.Popen:
    """``argv`` blocked on its stdin until the test closes it."""
    return subprocess.Popen(argv, stdin=subprocess.PIPE)


def _end(proc: subprocess.Popen) -> None:
    proc.kill()
    proc.wait()


def test_a_shell_naming_steamwebhelper_is_no_steam(real_pgrep):
    """A shell or editor whose command line holds the word is not a running
    Steam; counting it asks the desktop Steam question for nothing."""
    shell = _waiting(["sh", "-c", "read -r _; : steamwebhelper"])
    try:
        assert shell.pid not in _pids(steam.pgrep_steam())
    finally:
        _end(shell)


def test_a_steamwebhelper_executable_counts(real_pgrep, tmp_path):
    exe = tmp_path / "Steam" / "steamwebhelper"
    exe.parent.mkdir()
    exe.symlink_to(shutil.which("sh"))
    helper = _waiting([str(exe), "-c", "read -r _"])
    try:
        lines = [ln for ln in steam.pgrep_steam().splitlines()
                 if ln.split() and int(ln.split()[0]) == helper.pid]
        assert len(lines) == 1 and str(tmp_path) in lines[0]
        assert steam.desktop_steam_running(tmp_path / "sandbox") is True
    finally:
        _end(helper)
