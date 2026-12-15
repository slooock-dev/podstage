"""The Deck client's Steam shortcut (client.shortcut) on synthetic Steam
trees under tmp_path. The autouse fixture in conftest stubs
``steam_running`` and ``steam_roots``: no test reads or writes the real
Steam install, and none shuts Steam down."""

import struct
import subprocess
from pathlib import Path

import pytest

from podstage import resources
from podstage.client import shortcut
from podstage.core import binvdf

# Captured at import, before the autouse fixture replaces them.
_REAL_STEAM_ROOTS = shortcut.steam_roots
_REAL_STEAM_RUNNING = shortcut.steam_running

ART_SRC = resources.ROOT / "assets" / "client"

FOREIGN = {
    "0": {"appid": 0x9A3C1F2B, "appname": "Free Game",
          "Exe": '"/opt/games/free/free.x86_64"', "StartDir": '"/opt/games/free/"',
          "icon": "", "LaunchOptions": "", "IsHidden": 0, "LastPlayTime": 1700000000,
          "tags": {"0": "favorite"}},
    # 0xE9 is not UTF-8: it survives the round trip as a surrogate escape.
    "1": {"appid": 0x8B21C0DE, "appname": "Other Game",
          "Exe": '"/opt/games/caf\udce9/run.sh"', "StartDir": '"/opt/games/caf\udce9/"',
          "Ratio": binvdf.Float32(1.5), "Stamp": binvdf.UInt64(2**40), "tags": {}},
}
FOREIGN_FILE = binvdf.dumps({"shortcuts": FOREIGN})


@pytest.fixture
def account(tmp_path):
    acc = tmp_path / "userdata" / "12345"
    (acc / "config").mkdir(parents=True)
    return acc


@pytest.fixture
def launch(tmp_path):
    return tmp_path / "apps" / "podstage-client" / "launch.sh"


@pytest.fixture
def art(tmp_path):
    d = tmp_path / "art"
    d.mkdir()
    for name in shortcut.ART:
        (d / name).write_bytes(name.encode())
    return d


def _vdf(acc: Path) -> Path:
    return acc / "config" / "shortcuts.vdf"


def _backup(acc: Path) -> Path:
    return acc / "config" / "shortcuts.vdf.podstage-backup"


def _ours(launch_sh: Path) -> int:
    return binvdf.shortcut_id(f'"{launch_sh}"', "podstage")


# -- entry --------------------------------------------------------------------


def test_entry_fields(launch, tmp_path):
    e = shortcut.entry(launch, tmp_path / "icon.png")
    assert e["appid"] == _ours(launch)
    assert e["appname"] == "podstage"
    assert e["Exe"] == f'"{launch}"'
    assert e["StartDir"] == f'"{launch.parent}"'
    assert e["icon"] == str(tmp_path / "icon.png")
    assert e["LaunchOptions"] == ""
    assert e["tags"] == {"0": "podstage-client"}
    assert all(e[k] == v for k, v in binvdf.SHORTCUT_DEFAULTS.items())


# -- write --------------------------------------------------------------------


def test_fresh_account_gets_one_entry(account, launch, art):
    assert shortcut.write(account, launch, art) == "added"
    entries = binvdf.loads(_vdf(account).read_bytes())["shortcuts"]
    assert list(entries) == ["0"]
    assert entries["0"]["appid"] == _ours(launch)
    assert not _backup(account).exists()          # nothing existed to back up


def test_empty_file_counts_as_missing(account, launch, art):
    _vdf(account).write_bytes(b"")
    assert shortcut.write(account, launch, art) == "added"
    assert list(binvdf.loads(_vdf(account).read_bytes())["shortcuts"]) == ["0"]


def test_foreign_entries_stay_byte_identical(account, launch, art):
    _vdf(account).write_bytes(FOREIGN_FILE)
    assert shortcut.write(account, launch, art) == "added"
    after = binvdf.loads(_vdf(account).read_bytes())["shortcuts"]
    assert list(after) == ["0", "1", "2"]
    assert after["2"]["Exe"] == f'"{launch}"'
    foreign = {k: v for k, v in after.items() if k != "2"}
    assert binvdf.dumps({"shortcuts": foreign}) == FOREIGN_FILE
    assert _backup(account).read_bytes() == FOREIGN_FILE


def test_second_write_is_unchanged(account, launch, art):
    _vdf(account).write_bytes(FOREIGN_FILE)
    shortcut.write(account, launch, art)
    data = _vdf(account).read_bytes()
    _backup(account).write_bytes(b"older backup")
    assert shortcut.write(account, launch, art) == "unchanged"
    assert _vdf(account).read_bytes() == data
    assert _backup(account).read_bytes() == b"older backup"


def test_own_entry_updated_in_place_keeps_steam_fields(account, launch, art):
    old = shortcut.entry(launch, Path("/old/icon.png"))
    old["LastPlayTime"] = 1700000000
    _vdf(account).write_bytes(binvdf.dumps({"shortcuts": {**FOREIGN, "5": old}}))
    _backup(account).write_bytes(b"older backup")
    assert shortcut.write(account, launch, art) == "updated"
    after = binvdf.loads(_vdf(account).read_bytes())["shortcuts"]
    assert list(after) == ["0", "1", "5"]
    assert after["5"]["icon"].endswith(f"/grid/{_ours(launch)}_icon.png")
    assert after["5"]["LastPlayTime"] == 1700000000
    assert _backup(account).read_bytes() == b"older backup"   # never overwritten


def test_moved_launcher_adds_a_second_entry(account, launch, art, tmp_path):
    """Ours is recognised by path: after the client moved, the old entry is
    foreign and stays."""
    shortcut.write(account, launch, art)
    first = binvdf.loads(_vdf(account).read_bytes())["shortcuts"]["0"]
    moved = tmp_path / "elsewhere" / "launch.sh"
    assert shortcut.write(account, moved, art) == "added"
    after = binvdf.loads(_vdf(account).read_bytes())["shortcuts"]
    assert after["0"] == first
    assert after["1"]["Exe"] == f'"{moved}"'


def test_malformed_file_is_left_alone(account, launch, art):
    bad = b"\x00shortcuts\x00\x01"
    _vdf(account).write_bytes(bad)
    with pytest.raises(shortcut.ShortcutError):
        shortcut.write(account, launch, art)
    assert _vdf(account).read_bytes() == bad
    assert not _backup(account).exists()


def test_unknown_shape_is_left_alone(account, launch, art):
    data = binvdf.dumps({"other": {}})
    _vdf(account).write_bytes(data)
    with pytest.raises(shortcut.ShortcutError):
        shortcut.write(account, launch, art)
    assert _vdf(account).read_bytes() == data
    assert not _backup(account).exists()


def test_duplicate_key_in_a_foreign_entry_is_refused(account, launch, art):
    """A dict keeps one of two equal keys: the rewrite would drop the other
    and the read-back check, parsing with the same codec, would not see it."""
    entry = binvdf.dumps({"appname": "Free Game"})[:-1] + binvdf.dumps({"appname": "Again"})
    data = b"\x00shortcuts\x00\x000\x00" + entry + b"\x08\x08"
    assert binvdf.loads(data)["shortcuts"]["0"] == {"appname": "Again"}
    _vdf(account).write_bytes(data)
    with pytest.raises(shortcut.ShortcutError):
        shortcut.write(account, launch, art)
    assert _vdf(account).read_bytes() == data
    assert sorted(p.name for p in (account / "config").iterdir()) == ["shortcuts.vdf"]


def test_symlinked_file_is_refused(account, launch, art, tmp_path):
    target = tmp_path / "synced" / "shortcuts.vdf"
    target.parent.mkdir()
    target.write_bytes(FOREIGN_FILE)
    _vdf(account).symlink_to(target)
    with pytest.raises(shortcut.ShortcutError):
        shortcut.write(account, launch, art)
    assert _vdf(account).is_symlink() and target.read_bytes() == FOREIGN_FILE
    assert sorted(p.name for p in (account / "config").iterdir()) == ["shortcuts.vdf"]


def test_failed_art_copy_leaves_the_file_alone(account, launch, art):
    _vdf(account).write_bytes(FOREIGN_FILE)
    (art / "hero.png").unlink()
    with pytest.raises(OSError):
        shortcut.write(account, launch, art)
    assert _vdf(account).read_bytes() == FOREIGN_FILE
    assert not _backup(account).exists()


def test_running_steam_blocks_the_write(account, launch, art, monkeypatch):
    monkeypatch.setattr(shortcut, "steam_running", lambda: True)
    with pytest.raises(shortcut.ShortcutError):
        shortcut.write(account, launch, art)
    assert sorted(p.name for p in (account / "config").iterdir()) == []


def test_read_back_mismatch_restores_the_original(account, launch, art, monkeypatch):
    _vdf(account).write_bytes(FOREIGN_FILE)
    real = binvdf.loads
    calls = []

    def lossy(data):
        calls.append(data)
        out = real(data)
        if len(calls) == 2:
            del out["shortcuts"]["1"]
        return out

    monkeypatch.setattr(binvdf, "loads", lossy)
    with pytest.raises(shortcut.ShortcutError):
        shortcut.write(account, launch, art)
    assert len(calls) == 2
    assert _vdf(account).read_bytes() == FOREIGN_FILE
    assert sorted(p.name for p in (account / "config").iterdir()) == [
        "grid", "shortcuts.vdf", "shortcuts.vdf.podstage-backup"]   # no temp file left


def test_read_back_mismatch_on_a_new_file_removes_it(account, launch, art, monkeypatch):
    monkeypatch.setattr(binvdf, "loads", lambda data: {"shortcuts": {}})
    with pytest.raises(shortcut.ShortcutError):
        shortcut.write(account, launch, art)
    assert not _vdf(account).exists()


def test_artwork_lands_in_grid(account, launch, art):
    shortcut.write(account, launch, art)
    i = _ours(launch)
    grid = account / "config" / "grid"
    assert sorted(p.name for p in grid.iterdir()) == sorted(
        [f"{i}p.png", f"{i}.png", f"{i}_hero.png", f"{i}_logo.png", f"{i}_icon.png"])
    assert (grid / f"{i}_hero.png").read_bytes() == b"hero.png"
    entry = binvdf.loads(_vdf(account).read_bytes())["shortcuts"]["0"]
    assert entry["icon"] == str(grid / f"{i}_icon.png")


def test_unchanged_write_restores_missing_artwork(account, launch, art):
    shortcut.write(account, launch, art)
    hero = account / "config" / "grid" / f"{_ours(launch)}_hero.png"
    hero.unlink()
    assert shortcut.write(account, launch, art) == "unchanged"
    assert hero.read_bytes() == b"hero.png"


# -- accounts, roots, install_all --------------------------------------------


def test_account_dirs_skips_non_accounts(tmp_path):
    ud = tmp_path / "userdata"
    for name in ("0", "anonymous", "12345", "67890"):
        (ud / name / "config").mkdir(parents=True)
    (ud / "777").mkdir()                                  # no config/
    assert shortcut.account_dirs(tmp_path) == [ud / "12345", ud / "67890"]


def test_account_dirs_without_userdata(tmp_path):
    assert shortcut.account_dirs(tmp_path) == []


def test_steam_roots_resolves_and_dedupes(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path))
    assert _REAL_STEAM_ROOTS() == []
    real = tmp_path / ".local" / "share" / "Steam"
    real.mkdir(parents=True)
    (tmp_path / ".steam").mkdir()
    (tmp_path / ".steam" / "steam").symlink_to(real)
    assert _REAL_STEAM_ROOTS() == [real]


def test_install_all_reports_per_account(tmp_path, launch, art):
    ud = tmp_path / "userdata"
    for name in ("111", "222"):
        (ud / name / "config").mkdir(parents=True)
    (ud / "222" / "config" / "shortcuts.vdf").write_bytes(b"\x00shortcuts\x00\x01")
    out = shortcut.install_all(launch, art)
    assert out[str(ud / "111")] == "added"
    assert out[str(ud / "222")] not in ("added", "updated", "unchanged")
    assert set(out) == {str(ud / "111"), str(ud / "222")}


# -- Steam process ------------------------------------------------------------


class FakeRun:
    """``pgrep`` answers from ``pgrep`` (return codes, in turn), anything
    else with ``returncode``."""

    def __init__(self, returncode=0, error=None, pgrep=()):
        self.returncode, self.error = returncode, error
        self.pgrep = iter(pgrep)
        self.calls: list[list[str]] = []

    def run(self, argv, **kw):
        self.calls.append(argv)
        if self.error:
            raise self.error
        rc = next(self.pgrep, self.returncode) if argv[0] == "pgrep" else self.returncode
        return subprocess.CompletedProcess(argv, rc)


def test_steam_running_asks_pgrep():
    run = FakeRun(returncode=0)
    assert _REAL_STEAM_RUNNING(run=run) is True
    assert run.calls == [["pgrep", "-x", "steam"]]
    assert _REAL_STEAM_RUNNING(run=FakeRun(returncode=1)) is False


def test_steam_running_counts_unknown_as_running():
    assert _REAL_STEAM_RUNNING(run=FakeRun(error=FileNotFoundError("pgrep"))) is True


def test_shutdown_steam_waits_until_gone(monkeypatch):
    monkeypatch.setattr(shortcut, "steam_running", _REAL_STEAM_RUNNING)
    run, sleeps = FakeRun(pgrep=[0, 0, 0, 1]), []
    assert shortcut.shutdown_steam(timeout=60, run=run, sleep=sleeps.append) is True
    pgrep = ["pgrep", "-x", "steam"]
    assert run.calls == [pgrep, ["steam", "-shutdown"], pgrep, pgrep, pgrep]
    assert sleeps == [1, 1]


def test_shutdown_steam_gives_up_at_the_deadline(monkeypatch):
    monkeypatch.setattr(shortcut, "steam_running", _REAL_STEAM_RUNNING)
    run = FakeRun(returncode=0)                       # pgrep keeps finding Steam
    assert shortcut.shutdown_steam(timeout=0, run=run, sleep=lambda s: None) is False


def test_shutdown_steam_when_not_running_does_nothing():
    run = FakeRun()
    assert shortcut.shutdown_steam(run=run, sleep=lambda s: None) is True
    assert run.calls == []


# -- artwork ------------------------------------------------------------------


def _png(path: Path) -> tuple[int, int, int]:
    data = path.read_bytes()[:26]
    assert data[:8] == b"\x89PNG\r\n\x1a\n" and data[12:16] == b"IHDR"
    w, h = struct.unpack(">II", data[16:24])
    return w, h, data[25]


@pytest.mark.parametrize("name,size", [("capsule.png", (600, 900)), ("wide.png", (920, 430)),
                                       ("hero.png", (3840, 1240)), ("icon.png", (256, 256))])
def test_artwork_sizes(name, size):
    assert _png(ART_SRC / name)[:2] == size


def test_logo_is_1280_wide_with_alpha():
    w, _, colour_type = _png(ART_SRC / "logo.png")
    assert (w, colour_type) == (1280, 6)


def test_artwork_has_a_source_without_text_elements():
    for png in shortcut.ART:
        svg = (ART_SRC / png).with_suffix(".svg")
        assert "<text" not in svg.read_text(), svg.name
