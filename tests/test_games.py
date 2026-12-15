"""Non-Steam games: binary VDF, shortcut ids, sync, mounts, locks, scan."""

import json
import re
import struct
import subprocess
from pathlib import Path

import pytest

from podstage import config
from podstage.config import AppConfig, GameEntry, SavePair, SessionConfig
from podstage.core import binvdf, games, gamescan, provisioner

# -- binary VDF ---------------------------------------------------------------


def _s(key: str, value: str) -> bytes:
    return b"\x01" + key.encode() + b"\x00" + value.encode() + b"\x00"


def _i(key: str, value: int) -> bytes:
    return b"\x02" + key.encode() + b"\x00" + struct.pack("<I", value)


# Laid out field by field the way Steam writes shortcuts.vdf.
STEAM_ENTRY = (
    b"\x000\x00" + _i("appid", 0x9A3C1F2B) + _s("appname", "Free Game")
    + _s("Exe", '"/games/FreeGame/free.exe"') + _s("StartDir", '"/games/FreeGame/"')
    + _s("icon", "") + _s("ShortcutPath", "") + _s("LaunchOptions", "")
    + _i("IsHidden", 0) + _i("AllowDesktopConfig", 1) + _i("AllowOverlay", 1)
    + _i("openvr", 0) + _i("Devkit", 0) + _s("DevkitGameID", "")
    + _i("DevkitOverrideAppID", 0) + _i("LastPlayTime", 1700000000)
    + _s("FlatpakAppID", "") + _s("sortas", "")
    + b"\x00tags\x00" + _s("0", "favorite") + b"\x08"
    + b"\x08")
STEAM_FILE = b"\x00shortcuts\x00" + STEAM_ENTRY + b"\x08\x08"


def test_binvdf_reads_steam_layout():
    d = binvdf.loads(STEAM_FILE)
    e = d["shortcuts"]["0"]
    assert e["appid"] == 0x9A3C1F2B
    assert e["Exe"] == '"/games/FreeGame/free.exe"'
    assert e["LastPlayTime"] == 1700000000
    assert e["tags"] == {"0": "favorite"}


def test_binvdf_round_trip_is_byte_identical():
    assert binvdf.dumps(binvdf.loads(STEAM_FILE)) == STEAM_FILE


def test_binvdf_refuses_nesting_past_its_depth():
    ok = binvdf.loads(b"\x00a\x00" * binvdf.MAX_DEPTH + b"\x08" * (binvdf.MAX_DEPTH + 1))
    assert "a" in ok
    deep = binvdf.MAX_DEPTH + 1
    with pytest.raises(ValueError):
        binvdf.loads(b"\x00a\x00" * deep + b"\x08" * (deep + 1))


def test_binvdf_keeps_rare_types():
    root = {"m": {"f": binvdf.Float32(1.5), "u": binvdf.UInt64(2**40),
                  "n": binvdf.Int64(-3), "s": "ü"}}
    assert binvdf.loads(binvdf.dumps(root)) == root


@pytest.mark.parametrize("bad", [b"\x00shortcuts\x00", b"\x09x\x00", STEAM_FILE + b"x"])
def test_binvdf_rejects_malformed(bad):
    with pytest.raises(ValueError):
        binvdf.loads(bad)


def test_binvdf_truncated_anywhere_is_value_error():
    """A cut inside a numeric field must not escape as struct.error."""
    data = binvdf.dumps({"m": {"i": 3000000001, "f": binvdf.Float32(1.5),
                               "u": binvdf.UInt64(2**40), "n": binvdf.Int64(-3)}})
    for cut in range(len(data)):
        with pytest.raises(ValueError):
            binvdf.loads(data[:cut])


# -- ids, values --------------------------------------------------------------


def test_shortcut_ids_match_steam():
    g = GameEntry(id="some-game", name="Some Game", target="/games/SomeGame/game.exe")
    assert games.shortcut_exe(g) == '"/games/SomeGame/game.exe"'
    assert games.shortcut_appid(g) == 0xED45443C
    assert games.game_id64(g) == (0xED45443C << 32) | 0x02000000
    # native/umu run the launcher: the id survives a target change
    n = GameEntry(id="some-game", name="Some Game", kind="native", target="/a/b.sh")
    assert games.shortcut_appid(n) == 0xE9EB07BA
    n.target = "/c/d.sh"
    assert games.shortcut_appid(n) == 0xE9EB07BA


def test_shortcut_id_is_the_games_formula():
    """binvdf.shortcut_id is shared with the Deck client and gives the id
    pinned in test_shortcut_ids_match_steam: existing grid art and play
    time stay attached."""
    assert binvdf.shortcut_id('"/games/SomeGame/game.exe"', "Some Game") == 0xED45443C


def test_game_shortcut_fills_the_shared_defaults():
    g = GameEntry(id="some-game", name="Some Game", target="/games/SomeGame/game.exe")
    e = games._shortcut(g, {"LastPlayTime": 1700000000}, "")
    assert e["LastPlayTime"] == 1700000000
    assert {k: e[k] for k in binvdf.SHORTCUT_DEFAULTS if k != "LastPlayTime"} == {
        k: v for k, v in binvdf.SHORTCUT_DEFAULTS.items() if k != "LastPlayTime"}


def test_expand_placeholders(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    assert games.expand("~/x") == f"{tmp_path}/x"
    assert games.expand("~") == str(tmp_path)
    assert games.expand("${HOST_HOME}/a:${SANDBOX_HOME}/b") == f"{tmp_path}/a:/home/player/b"
    assert games.expand("/a/~b") == "/a/~b"


def test_launcher_script_umu(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    g = GameEntry(id="g", name="G", kind="umu", target="~/Games/G/g.exe",
                  args="--fast 'two words'", prefix="~/pfx",
                  env={"GAMEID": "umu-0", "CACHE": "${SANDBOX_HOME}/c"})
    text = games.launcher_script(g)
    assert "export GAMEID=umu-0\n" in text
    assert "export CACHE=/home/player/c\n" in text
    assert f"export WINEPREFIX={tmp_path}/pfx\n" in text
    # pressure-vessel shows host folders only when listed, appended to
    # whatever Steam's environment already carries.
    assert ('export PRESSURE_VESSEL_FILESYSTEMS_RW="${PRESSURE_VESSEL_FILESYSTEMS_RW:+'
            f'$PRESSURE_VESSEL_FILESYSTEMS_RW:}}"{tmp_path}/pfx\n') in text
    assert ('export PRESSURE_VESSEL_FILESYSTEMS_RO="${PRESSURE_VESSEL_FILESYSTEMS_RO:+'
            f'$PRESSURE_VESSEL_FILESYSTEMS_RO:}}"{tmp_path}/Games/G\n') in text
    assert f"cd {tmp_path}/Games/G || exit 1\n" in text
    assert text.endswith(f"exec umu-run {tmp_path}/Games/G/g.exe --fast 'two words'\n")


def test_launch_options_only_for_proton():
    wrapper = f"/home/player/{games.LAUNCHER_DIR}/g-wrap.sh"
    g = GameEntry(id="g", name="G", target="/g/g.exe", env={"A": "1 2"}, args="-x",
                  mounts=["/data/a b:rw", "/x:y"])
    assert games.launch_options(g) == (
        "A='1 2' PRESSURE_VESSEL_FILESYSTEMS_RW='/data/a b' "
        f"PRESSURE_VESSEL_FILESYSTEMS_RO=/g {wrapper} %command% -x")
    g = GameEntry(id="g", name="G", target="/g/g.exe",
                  env={"PRESSURE_VESSEL_FILESYSTEMS_RO": "/own"})
    assert games.launch_options(g) == (
        f"PRESSURE_VESSEL_FILESYSTEMS_RO=/own:/g {wrapper} %command%")
    # No env, args or saves: the start folder wrapper still runs.
    g = GameEntry(id="g", name="G", target="g.exe")
    assert games.launch_options(g) == f"{wrapper} %command%"
    g.kind = "native"
    assert games.launch_options(g) == ""


def test_validation():
    with pytest.raises(ValueError, match="invalid game id"):
        GameEntry(id="Bad Id", name="x", target="/a").validate()
    with pytest.raises(ValueError, match="kind"):
        GameEntry(id="a", name="x", kind="wine", target="/a").validate()
    with pytest.raises(ValueError, match="host_lock"):
        GameEntry(id="a", name="x", target="/a", host_lock="[").validate()
    s = SessionConfig(name="s", games=[
        GameEntry(id="a", name="A", target="/a", autostart=True),
        GameEntry(id="b", name="B", target="/b", autostart=True)])
    with pytest.raises(ValueError, match="only one game"):
        s.validate_games()
    s.games[1].id = "a"
    s.games[1].autostart = False
    with pytest.raises(ValueError, match="used twice"):
        s.validate_games()
    # A launcher named like a proton game's wrapper would overwrite it.
    s.games[1] = GameEntry(id="a-wrap", name="W", kind="native", target="/w.sh")
    with pytest.raises(ValueError, match="clashes with the wrapper of 'a'"):
        s.validate_games()
    s.games[1].kind = "proton"
    s.validate_games()


def test_validation_relative_workdir():
    # The launcher's `cd` exits 1 on it: the game would not start, silently.
    for kind in ("proton", "umu", "native"):
        with pytest.raises(ValueError, match="workdir must be an absolute path"):
            GameEntry(id="a", name="x", kind=kind, target="/a/g.exe",
                      workdir="data").validate()
    for ok in ("/srv/game", "~/Games/G", "${HOST_HOME}/G", "${SANDBOX_HOME}/G", ""):
        GameEntry(id="a", name="x", target="/a/g.exe", workdir=ok).validate()


def test_game_slug():
    assert config.game_slug("Some Game: GOTY!") == "some-game-goty"
    assert config.game_slug("Some Game", {"some-game"}) == "some-game-2"
    assert config.game_slug("???") == "game"


# -- mounts -------------------------------------------------------------------


def test_game_mount_rows(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    g = GameEntry(id="g", name="G", kind="umu", target="~/G/bin/g.exe",
                  prefix="~/pfx", mounts=["~/G", "~/saves:rw"])
    rows = [(str(r.path), r.writable, r.origin) for r in games.game_mount_rows(g)]
    assert rows == [(f"{tmp_path}/G/bin", False, "target"),
                    (f"{tmp_path}/pfx", True, "prefix"),
                    (f"{tmp_path}/G", False, "added"),
                    (f"{tmp_path}/saves", True, "added")]
    # nothing derived from a target inside the sandbox or the system
    inner = GameEntry(id="i", name="I", kind="native", target="${SANDBOX_HOME}/x.sh")
    assert games.game_mount_rows(inner) == []
    with pytest.raises(ValueError, match="own system"):
        games.game_mount_rows(GameEntry(id="b", name="B", target="/x", mounts=["/usr/lib"]))


def test_merge_mounts():
    assert games.merge_mounts(["/a", "/a:rw", "/a/b", "/c/d:rw", "/c", "/e/f", "/e/f"]) == [
        "/a:rw", "/c", "/c/d:rw", "/e/f"]


def test_session_mounts_leave_missing_out(tmp_path):
    (tmp_path / "game").mkdir()
    s = SessionConfig(name="s", extra_mounts=["/opt/x"], games=[
        GameEntry(id="g", name="G", target=str(tmp_path / "game/g.exe")),
        GameEntry(id="h", name="H", target=str(tmp_path / "gone/h.exe"))])
    mounts, missing = games.session_mounts(s)
    assert mounts == ["/opt/x", str(tmp_path / "game")]
    assert missing == [tmp_path / "gone"]


# -- sync ---------------------------------------------------------------------

STEAMID = 76561197960265729  # account id 1


def _sandbox(tmp_path: Path, login: bool = True) -> Path:
    home = tmp_path / "home"
    steam = home / ".local/share/Steam"
    (steam / "config").mkdir(parents=True)
    (steam / "config/config.vdf").write_text(
        '"InstallConfigStore"\n{\n\t"Software"\n\t{\n\t\t"Valve"\n\t\t{\n'
        '\t\t\t"Steam"\n\t\t\t{\n\t\t\t}\n\t\t}\n\t}\n}\n')
    if login:
        (steam / "config/loginusers.vdf").write_text(
            f'"users"\n{{\n\t"{STEAMID}"\n\t{{\n\t\t"AccountName"\t\t"x"\n'
            '\t\t"MostRecent"\t\t"1"\n\t}\n}\n')
        (steam / "userdata/1/config").mkdir(parents=True)
    return home


def _shortcuts(home: Path) -> list[dict]:
    p = home / ".local/share/Steam/userdata/1/config/shortcuts.vdf"
    return list(binvdf.loads(p.read_bytes())["shortcuts"].values())


def test_sync_without_login_writes_only_launchers(tmp_path):
    home = _sandbox(tmp_path, login=False)
    res = games.sync(home, [GameEntry(id="n", name="N", kind="native", target="/x/n.sh")])
    assert res.skipped
    assert (home / games.LAUNCHER_DIR / "n.sh").stat().st_mode & 0o111


def test_sync_keeps_foreign_and_replaces_own(tmp_path):
    home = _sandbox(tmp_path)
    cfg_dir = home / ".local/share/Steam/userdata/1/config"
    (cfg_dir / "shortcuts.vdf").write_bytes(STEAM_FILE)
    cover = tmp_path / "cover.png"
    cover.write_bytes(b"png")
    g = GameEntry(id="free", name="Some Game", target="/games/SomeGame/game.exe",
                  art={"grid": str(cover), "icon": str(cover)}, compat_tool="GE-Proton9")
    n = GameEntry(id="n", name="Native", kind="native", target="/x/n.sh")
    res = games.sync(home, [g, n])
    assert res.added == ["Some Game", "Native"]
    entries = _shortcuts(home)
    assert entries[0] == binvdf.loads(STEAM_FILE)["shortcuts"]["0"]  # untouched, first
    ours = entries[1]
    appid = games.shortcut_appid(g)
    assert ours["appid"] == appid and ours["tags"] == {"0": "podstage"}
    assert ours["icon"] == f"/home/player/.local/share/Steam/userdata/1/config/grid/{appid}_icon.png"
    assert (cfg_dir / f"grid/{appid}p.png").read_bytes() == b"png"
    assert entries[2]["Exe"] == '"/home/player/.local/share/podstage/launchers/n.sh"'
    vdf = (home / ".local/share/Steam/config/config.vdf").read_text()
    assert f'"{appid}"' in vdf and "GE-Proton9" in vdf
    assert f'"{games.shortcut_appid(n)}"' not in vdf
    # the custom tool is not in the sandbox
    assert any("GE-Proton9" in p for p in res.problems)

    # Steam updates play time; a re-sync keeps it and changes nothing else
    data = binvdf.loads((cfg_dir / "shortcuts.vdf").read_bytes())
    data["shortcuts"]["1"]["LastPlayTime"] = 42
    (cfg_dir / "shortcuts.vdf").write_bytes(binvdf.dumps(data))
    res = games.sync(home, [g, n])
    assert not res.added and not res.updated and not res.removed
    assert _shortcuts(home)[1]["LastPlayTime"] == 42

    # removing the game removes shortcut, art, mapping and launcher
    res = games.sync(home, [])
    assert sorted(res.removed) == ["Native", "Some Game"]
    assert len(_shortcuts(home)) == 1
    assert not list((cfg_dir / "grid").iterdir())
    assert f'"{appid}"' not in (home / ".local/share/Steam/config/config.vdf").read_text()
    assert not list((home / games.LAUNCHER_DIR).iterdir())


def test_sync_default_tool_and_kind_change(tmp_path):
    home = _sandbox(tmp_path)
    provisioner.ensure_compat_default(home, "proton_9")
    g = GameEntry(id="g", name="G", target="/g/g.exe")
    games.sync(home, [g])
    vdf = home / ".local/share/Steam/config/config.vdf"
    assert provisioner.default_compat_tool(home) == "proton_9"
    assert vdf.read_text().count('"proton_9"') == 2
    # a game switched to native must not keep running through Proton
    g.kind = "native"
    games.sync(home, [g])
    assert vdf.read_text().count('"proton_9"') == 1


def test_sync_moves_prefix_on_appid_change(tmp_path):
    home = _sandbox(tmp_path)
    compat = home / ".local/share/Steam/steamapps/compatdata"
    g = GameEntry(id="g", name="G", target="/g/g.exe")
    games.sync(home, [g])
    old = games.shortcut_appid(g)
    (compat / f"{old}/pfx").mkdir(parents=True)
    (compat / f"{old}/pfx/save.dat").write_text("s")
    g.name = "G Renamed"
    res = games.sync(home, [g])
    new = games.shortcut_appid(g)
    assert res.moved == ["G Renamed"]
    assert (compat / f"{new}/pfx/save.dat").read_text() == "s"
    assert not (compat / str(old)).exists()
    # renamed back while the old id has a prefix again: nothing is overwritten
    (compat / f"{old}/pfx").mkdir(parents=True)
    g.name = "G"
    res = games.sync(home, [g])
    assert not res.moved and any("already exists" in p for p in res.problems)
    assert (compat / f"{new}/pfx/save.dat").exists() and (compat / str(old)).is_dir()


def _age(p: Path, seconds: int) -> None:
    import os
    os.utime(p, (seconds, seconds))


def test_own_prefix_left_from_before_the_takeover(tmp_path):
    # An entry refilled by a takeover keeps the prefix of its earlier runs:
    # unused, not a failure, until something runs in it again.
    home = _sandbox(tmp_path)
    g = _takeover()
    pfx = (home / ".local/share/Steam/steamapps/compatdata"
           / str(games.shortcut_appid(g)) / "pfx")
    assert games.own_prefix_used(home, g) is None
    pfx.mkdir(parents=True)
    (pfx / "user.reg").write_text("earlier runs")
    _age(pfx / "user.reg", 1_000_000_000)
    assert games.own_prefix_used(home, g) is False  # no session start since
    games.sync(home, [g])
    assert games.own_prefix_used(home, g) is False
    games.sync(home, [g])
    assert games.own_prefix_used(home, g) is False

    (pfx.parent / "pfx.lock").write_text("")  # Proton ran there
    assert games.own_prefix_used(home, g) is True
    games.sync(home, [g])  # a later start does not take it as the new base
    assert games.own_prefix_used(home, g) is True

    # Detached, the own prefix is the game's; taken over again, the stamp
    # is taken anew.
    detached = GameEntry.from_dict({**g.to_dict(), "shared_prefix": ""})
    games.sync(home, [detached])
    assert games.own_prefix_used(home, detached) is None
    games.sync(home, [g])
    assert games.own_prefix_used(home, g) is False


def test_own_prefix_made_after_the_takeover(tmp_path):
    home = _sandbox(tmp_path)
    g = _takeover()
    games.sync(home, [g])
    pfx = (home / ".local/share/Steam/steamapps/compatdata"
           / str(games.shortcut_appid(g)) / "pfx")
    pfx.mkdir(parents=True)
    _age(pfx, 1_000_000_000)
    assert games.own_prefix_used(home, g) is True
    games.sync(home, [g])
    assert games.own_prefix_used(home, g) is True
    # A game left out of a start keeps its stamp.
    games.sync(home, [])
    assert games.own_prefix_used(home, g) is True


def test_sync_leaves_unreadable_file(tmp_path):
    home = _sandbox(tmp_path)
    p = home / ".local/share/Steam/userdata/1/config/shortcuts.vdf"
    p.write_bytes(b"\x00broken")
    res = games.sync(home, [GameEntry(id="g", name="G", target="/g.exe")])
    assert "unreadable" in res.skipped
    assert p.read_bytes() == b"\x00broken"


def test_active_userdata_single_account_without_loginusers(tmp_path):
    home = _sandbox(tmp_path, login=False)
    (home / ".local/share/Steam/userdata/7/config").mkdir(parents=True)
    (home / ".local/share/Steam/userdata/0").mkdir()
    assert games.active_userdata(home).name == "7"


# -- host lock, autostart -----------------------------------------------------


def test_host_lock_hits(tmp_path):
    for pid, cmd in ((10, b"main\0Z:\\game.exe\0run\0"), (11, b"bash\0-c\0grep game")):
        (tmp_path / str(pid)).mkdir()
        (tmp_path / str(pid) / "cmdline").write_bytes(cmd)
    (tmp_path / "self").mkdir()
    g = GameEntry(id="g", name="G", target="/g.exe", host_lock=r"[g]ame[.]exe run")
    hits = games.host_lock_hits([g, GameEntry(id="h", name="H", target="/h")],
                                proc=tmp_path, session_pid=0)
    assert [(h.game.id, h.pid) for h in hits] == [("g", 10)]


def _proc_entry(proc, pid, ppid, cmd=b"", ns="pid:[1]", environ=None):
    d = proc / str(pid)
    (d / "ns").mkdir(parents=True)
    (d / "ns/pid").symlink_to(ns)
    (d / "cmdline").write_bytes(cmd)
    # comm with a space and a paren: stat is parsed after the last ')'
    (d / "stat").write_text(f"{pid} (a b) c) S {ppid} 0 0\n")
    if environ is not None:
        (d / "environ").write_bytes(b"".join(f"{k}={v}".encode() + b"\0"
                                             for k, v in environ.items()))


def test_host_lock_hits_skip_the_session_container(tmp_path):
    game = b"/g/SomeGame.exe\0"
    _proc_entry(tmp_path, 1, 0)
    _proc_entry(tmp_path, 40, 1)                         # conmon
    _proc_entry(tmp_path, 50, 40, b"catatonit\0", "pid:[2]")  # container init
    _proc_entry(tmp_path, 60, 50, game, "pid:[3]")       # nested pid ns
    _proc_entry(tmp_path, 61, 60, game, "pid:[3]")
    _proc_entry(tmp_path, 70, 40, game, "pid:[2]")       # podman exec
    g = GameEntry(id="g", name="G", target="/g.exe", host_lock="SomeGame")
    assert games.host_lock_hits([g], proc=tmp_path, session_pid=50) == []
    _proc_entry(tmp_path, 90, 1, game, "pid:[4]")        # desktop game
    hits = games.host_lock_hits([g], proc=tmp_path, session_pid=50)
    assert [h.pid for h in hits] == [90]
    # Without a session every match counts.
    assert games.host_lock_hits([g], proc=tmp_path, session_pid=0)[0].pid in (60, 61, 70, 90)


def test_host_lock_hits_look_up_the_session_only_on_a_match(tmp_path, monkeypatch):
    from podstage.core import runtime
    looked = []
    monkeypatch.setattr(runtime, "container_pid", lambda: looked.append(1) or 50)
    _proc_entry(tmp_path, 1, 0)
    _proc_entry(tmp_path, 50, 1, b"catatonit\0", "pid:[2]")
    _proc_entry(tmp_path, 60, 50, b"/g/SomeGame.exe\0", "pid:[2]")
    g = GameEntry(id="g", name="G", target="/g.exe", host_lock="Other")
    assert games.host_lock_hits([g], proc=tmp_path) == [] and looked == []
    g.host_lock = "SomeGame"
    assert games.host_lock_hits([g], proc=tmp_path) == [] and looked == [1]


def test_lock_pattern_forms():
    rx = re.compile(games.lock_pattern("/var/home/user/mods/ExampleList/ModOrganizer.exe"))
    for cmd in ("/home/user/mods/ExampleList/ModOrganizer.exe",
                "/var/home/user/mods/ExampleList/ModOrganizer.exe",
                "Z:\\home\\user\\mods\\ExampleList\\ModOrganizer.exe"):
        assert rx.search(cmd), cmd
    assert not rx.search("/home/user/mods/ExampleList2/ModOrganizer.exe")
    spaced = "/var/home/user/Some Game/game.exe"
    assert re.search(games.lock_pattern(spaced), "Z:\\home\\user\\Some Game\\game.exe")
    assert re.search(games.lock_pattern("/opt/Some Game/game.exe"), "/opt/Some Game/game.exe")


def test_prefix_lock_spellings_and_session_exclusion(tmp_path, monkeypatch):
    import shutil
    prefix = tmp_path / "var/home/user/mods/ExampleList/prefix"
    (prefix / "pfx").mkdir(parents=True)
    (tmp_path / "home").symlink_to("var/home")
    alias = tmp_path / "home/user/mods/ExampleList/prefix"
    proc = tmp_path / "proc"
    _proc_entry(proc, 1, 0)
    _proc_entry(proc, 40, 1)                                      # conmon
    _proc_entry(proc, 50, 40, b"catatonit\0", "pid:[2]")         # container init
    _proc_entry(proc, 60, 50, b"proton\0", "pid:[3]",            # nested pid ns
                environ={"STEAM_COMPAT_DATA_PATH": f"{alias}/"})
    _proc_entry(proc, 70, 40, b"wine\0", "pid:[2]",              # podman exec
                environ={"WINEPREFIX": f"{prefix}/pfx"})
    _proc_entry(proc, 80, 1, b"other\0", "pid:[4]",
                environ={"STEAM_COMPAT_DATA_PATH": f"{prefix}2"})
    _proc_entry(proc, 81, 1, b"locked\0", "pid:[4]")             # environ unreadable
    (proc / "81/environ").mkdir()
    g = GameEntry(id="m", name="Example Modlist", kind="proton",
                  target="/x/ModOrganizer.exe", shared_prefix=str(prefix))
    assert games.host_lock_hits([g], proc=proc, session_pid=50) == []
    for env in ({"STEAM_COMPAT_DATA_PATH": f"{alias}/"},
                {"STEAM_COMPAT_DATA_PATH": str(prefix)},
                {"WINEPREFIX": f"{alias}/pfx/"},
                {"WINEPREFIX": f"{prefix}/pfx"}):
        shutil.rmtree(proc / "90", ignore_errors=True)
        _proc_entry(proc, 90, 1, b"wine\0", "pid:[4]", environ=env)
        hits = games.host_lock_hits([g], proc=proc, session_pid=50)
        assert [(h.game.id, h.pid, h.via) for h in hits] == [("m", 90, "prefix")], env

    # pfx as a symlink: WINEPREFIX names the link target.
    shutil.rmtree(proc / "90")
    real_pfx = tmp_path / "elsewhere/pfx"
    real_pfx.mkdir(parents=True)
    (prefix / "pfx").rmdir()
    (prefix / "pfx").symlink_to(real_pfx)
    _proc_entry(proc, 90, 1, b"winecfg\0", "pid:[4]", environ={"WINEPREFIX": str(real_pfx)})
    hits = games.host_lock_hits([g], proc=proc, session_pid=50)
    assert [(h.pid, h.via) for h in hits] == [(90, "prefix")]

    # podstage's own ancestors (a shell with WINEPREFIX exported) never hit.
    shutil.rmtree(proc / "90")
    _proc_entry(proc, 95, 1, b"bash\0", "pid:[4]", environ={"WINEPREFIX": f"{alias}/pfx"})
    _proc_entry(proc, 96, 95, b"podstage\0", "pid:[4]")
    monkeypatch.setattr(games.os, "getpid", lambda: 96)
    assert games.host_lock_hits([g], proc=proc, session_pid=50) == []
    monkeypatch.setattr(games.os, "getpid", lambda: 999)
    assert [h.pid for h in games.host_lock_hits([g], proc=proc, session_pid=50)] == [95]
    _proc_entry(proc, 90, 1, b"wine\0", "pid:[4]", environ={"WINEPREFIX": str(real_pfx)})

    reads = []
    real = games._environ
    monkeypatch.setattr(games, "_environ", lambda d: reads.append(d) or real(d))
    plain = GameEntry(id="p", name="P", kind="proton", target="/x/p.exe",
                      host_lock="wine")
    hits = games.host_lock_hits([plain], proc=proc, session_pid=50)
    assert [(h.pid, h.via) for h in hits] == [(90, "pattern")] and reads == []
    assert games.host_lock_hits([g], proc=proc, session_pid=50) and reads


def test_autostart_app():
    g = GameEntry(id="g", name="G", target="/g.exe", autostart=True)
    s = SessionConfig(name="s", games=[GameEntry(id="a", name="A", target="/a"), g])
    assert games.autostart_app(s) == str(games.game_id64(g))
    assert games.autostart_app(SessionConfig(name="s")) == ""


# -- config -------------------------------------------------------------------


def test_games_toml_round_trip(tmp_path):
    path = tmp_path / "config.toml"
    g = GameEntry(id="g", name="G", kind="umu", target="~/G/g.exe",
                  env={"A": "1"}, mounts=["~/G:rw"], art={"grid": "~/c.png"})
    AppConfig(sessions=[SessionConfig(name="s", games=[g])],
              game_dirs=["~/Games"]).save(path)
    text = path.read_text()
    assert "[[sessions.games]]" in text and "autostart" not in text
    loaded = AppConfig.load(path)
    assert loaded.game_dirs == ["~/Games"]
    assert loaded.sessions[0].games == [g]


def test_config_without_games_still_loads(tmp_path):
    path = tmp_path / "config.toml"
    path.write_text('[[sessions]]\nname = "s"\n')
    assert AppConfig.load(path).sessions[0].games == []


def test_unknown_game_keys_are_dropped(tmp_path):
    path = tmp_path / "config.toml"
    path.write_text('[[sessions]]\nname = "s"\n[[sessions.games]]\n'
                    'id = "g"\nname = "G"\ntarget = "/g"\nfuture = 1\n')
    assert AppConfig.load(path).sessions[0].games[0].target == "/g"


# -- scan ---------------------------------------------------------------------


def _touch(p: Path, size: int = 1, data: bytes | None = None, mode: int = 0o644):
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_bytes(data if data is not None else b"x" * size)
    p.chmod(mode)


def test_scan_suggestions(tmp_path):
    root = tmp_path / "Games"
    _touch(root / "Alpha/Alpha.exe", 10)
    _touch(root / "Alpha/Engine/Binaries/Win64/Alpha-Win64-Shipping.exe", 500)
    _touch(root / "Alpha/unins000.exe", 99)
    _touch(root / "Alpha/_CommonRedist/vc_redist.x64.exe", 99)
    _touch(root / "Alpha/cover.png")
    _touch(root / "Alpha/logo.jpg")
    _touch(root / "Beta/start.sh", mode=0o755)
    _touch(root / "Beta/game/beta.exe", 50)
    _touch(root / "Gamma/beta-x86_64", data=b"\x7fELF" + b"x" * 10, mode=0o755)
    _touch(root / "Gamma/lib/libfoo.so", data=b"\x7fELF", mode=0o755)
    _touch(root / "Gamma/game.exe", 5)
    _touch(root / "Delta/Setup_Delta.exe", 5)
    _touch(root / "Empty/readme.txt")
    (root / "Link").symlink_to(root / "Alpha")

    existing = [GameEntry(id="b", name="B", kind="native", target=str(root / "Beta/start.sh"))]
    by_name = {s.name: s for s in gamescan.scan([root], existing)}
    assert sorted(by_name) == ["Alpha", "Beta", "Delta", "Empty", "Gamma"]

    a = by_name["Alpha"]
    assert a.best.path.name == "Alpha.exe" and a.best.kind == "proton"
    assert a.more_exe == 1
    assert set(a.art) == {"grid", "logo"}
    assert "cover in folder" in a.hints()

    assert by_name["Beta"].best.path.name == "start.sh"
    assert by_name["Beta"].present
    assert by_name["Gamma"].best.path.name == "game.exe"
    assert by_name["Gamma"].linux_build
    assert [c.path.name for c in by_name["Gamma"].candidates] == ["game.exe", "beta-x86_64"]
    assert by_name["Delta"].installer
    assert by_name["Empty"].ignored


def test_scan_prefers_mod_organizer(tmp_path):
    root = tmp_path / "Games"
    _touch(root / "List/Editor.exe", 900)
    _touch(root / "List/ModOrganizer.exe", 10)
    _touch(root / "List/Stock Game/script_loader.exe", 50)
    (s,) = gamescan.scan([root], [])
    assert s.best.path.name == "ModOrganizer.exe"


def test_scan_suggestion_to_entry(tmp_path, monkeypatch):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    _touch(tmp_path / "Games/Alpha/bin/alpha.exe", 10)
    _touch(tmp_path / "Games/Alpha/cover.png")
    sug = gamescan.scan([tmp_path / "Games"])[0]
    g = sug.to_entry({"alpha"})
    assert (g.id, g.name, g.kind) == ("alpha-2", "Alpha", "proton")
    assert g.target == "~/Games/Alpha/bin/alpha.exe"
    assert g.mounts == ["~/Games/Alpha"]
    assert g.art == {"grid": "~/Games/Alpha/cover.png"}


def test_scan_dir_that_is_a_game(tmp_path):
    _touch(tmp_path / "Solo/solo.exe", 3)
    _touch(tmp_path / "Solo/sub/other.exe", 3)
    (sug,) = gamescan.scan([tmp_path / "Solo"])
    assert sug.best.path.name == "solo.exe"


# -- session wiring -----------------------------------------------------------


def test_session_options_autostart_and_mounts(tmp_path):
    from podstage.core.session import Session
    (tmp_path / "g").mkdir()
    g = GameEntry(id="g", name="G", target=str(tmp_path / "g/g.exe"), autostart=True)
    sc = SessionConfig(name="deck", games=[g], extra_mounts=["/opt/x"])
    opts = Session(sc, app_config=AppConfig())._options()
    assert opts.app == str(games.game_id64(g))
    assert opts.extra_mounts == ["/opt/x", str(tmp_path / "g")]
    assert opts.games == [g]
    with pytest.raises(ValueError, match="starts with the session"):
        Session(sc, app_config=AppConfig())._options(app="440")


def test_session_start_refuses_on_host_lock(monkeypatch, seat_rule):
    from podstage.core import session
    g = GameEntry(id="g", name="G", target="/g.exe", host_lock="x")
    hit = games.LockHit(g, 7, "x run")
    monkeypatch.setattr(games, "host_lock_hits", lambda gs: [hit])
    s = session.Session(SessionConfig(name="deck", games=[g]), app_config=AppConfig())
    with pytest.raises(session.HostLockError) as e:
        s.start()
    assert e.value.hits == [hit] and "--force" in str(e.value)


# -- CLI ----------------------------------------------------------------------


def test_cli_game_lifecycle(tmp_path, monkeypatch, capsys):
    from podstage import cli
    path = tmp_path / "config.toml"
    monkeypatch.setattr(config, "CONFIG_FILE", path)
    AppConfig(sessions=[SessionConfig(name="a"), SessionConfig(name="b")]).save(path)

    def run(*argv):
        return cli.main(["game", *argv])

    assert run("add", "a", "--name", "Some Game", "--target", "/g/g.exe",
               "--env", "A=1", "--mount", "/g/saves:rw", "--art", "grid=/g/c.png",
               "--autostart") == 0
    g = AppConfig.load(path).get("a").games[0]
    assert (g.id, g.env, g.mounts, g.art, g.autostart) == (
        "some-game", {"A": "1"}, ["/g/saves:rw"], {"grid": "/g/c.png"}, True)

    assert run("edit", "a", "some-game", "--kind", "umu", "--unset-env", "A",
               "--art", "grid=", "--no-autostart") == 0
    g = AppConfig.load(path).get("a").games[0]
    assert (g.kind, g.env, g.art, g.autostart) == ("umu", {}, {}, False)

    assert run("edit", "a", "some-game", "--name", "Renamed") == 0
    assert "shortcut id changes" in capsys.readouterr().out

    assert run("copy", "a", "some-game", "b") == 0
    assert run("copy", "a", "some-game", "b") == 0
    assert [x.id for x in AppConfig.load(path).get("b").games] == ["some-game", "some-game-2"]

    assert run("edit", "a", "some-game", "--mount", "/usr") == 1
    own = config.own_copy_path("a", "some-game", "/g/x.ini")
    own.parent.mkdir(parents=True)
    own.write_text("x")
    assert run("remove", "a", "some-game") == 0
    assert AppConfig.load(path).get("a").games == []
    assert not own.exists()  # its own copies go with it


def test_cli_game_save_pairs(tmp_path, monkeypatch):
    from podstage import cli
    path = tmp_path / "config.toml"
    monkeypatch.setattr(config, "CONFIG_FILE", path)
    AppConfig(sessions=[SessionConfig(name="a")]).save(path)
    home = tmp_path / "h"
    monkeypatch.setattr(games, "host_home", lambda: home)

    def run(*argv):
        return cli.main(["game", *argv])

    def pairs():
        return [(p.host, p.sandbox) for p in AppConfig.load(path).get("a").games[0].saves]

    assert run("add", "a", "--name", "Some Game", "--target", "/g/g.exe",
               "--kind", "native", "--save", f"{home}/Games/One/saves",
               "--save", f"{home}/Games/Two/saves=/data/two") == 0
    assert pairs() == [(f"{home}/Games/One/saves", "${SANDBOX_HOME}/Games/One/saves"),
                       (f"{home}/Games/Two/saves", "/data/two")]

    assert run("edit", "a", "some-game", "--save", f"{home}/Games/One/saves/=/data/one") == 0
    assert pairs() == [(f"{home}/Games/One/saves", "/data/one"),
                       (f"{home}/Games/Two/saves", "/data/two")]

    assert run("edit", "a", "some-game", "--unsave", f"{home}/Games/One/saves") == 0
    assert pairs() == [(f"{home}/Games/Two/saves", "/data/two")]

    before = path.read_text()
    assert run("edit", "a", "some-game", "--save", "relative/saves") == 1
    assert run("edit", "a", "some-game", "--save", "/usr") == 1
    assert path.read_text() == before


def test_cli_scan_add_and_dirs(tmp_path, monkeypatch, capsys):
    from podstage import cli
    from podstage.core import steam
    path = tmp_path / "config.toml"
    monkeypatch.setattr(config, "CONFIG_FILE", path)
    # The scan with a sandbox reads the host shortcuts: no host Steam here.
    monkeypatch.setattr(steam, "find_steam_root", lambda: None)
    AppConfig(sessions=[SessionConfig(name="a", home=str(tmp_path / "a"))]).save(path)
    _touch(tmp_path / "G/Alpha/alpha.exe", 3)
    _touch(tmp_path / "G/Beta/start.sh", mode=0o755)
    assert cli.main(["game", "dirs", "add", str(tmp_path / "G")]) == 0
    assert AppConfig.load(path).game_dirs == [str(tmp_path / "G")]
    assert cli.main(["game", "scan", "--sandbox", "a", "--add", "2"]) == 0
    assert [g.name for g in AppConfig.load(path).get("a").games] == ["Beta"]
    capsys.readouterr()
    assert cli.main(["game", "scan", "--sandbox", "a"]) == 0
    assert "Beta (already added)" in capsys.readouterr().out
    assert cli.main(["game", "dirs", "remove", str(tmp_path / "G")]) == 0
    assert AppConfig.load(path).game_dirs == []


# -- doctor -------------------------------------------------------------------


def test_doctor_game_problems(tmp_path, monkeypatch):
    from podstage.core import doctor, runtime
    monkeypatch.setattr(runtime, "image_label", lambda image, label: "")
    monkeypatch.setattr(games, "host_lock_hits", lambda gs: [])
    (tmp_path / "g").mkdir()
    (tmp_path / "g/g.exe").write_bytes(b"x")
    sc = SessionConfig(name="s", home=str(tmp_path / "home"), games=[
        GameEntry(id="ok", name="OK", target=str(tmp_path / "g/g.exe")),
        GameEntry(id="gone", name="Gone", target=str(tmp_path / "x/x.exe"),
                  mounts=[str(tmp_path / "saves:rw")]),
        GameEntry(id="tool", name="Tool", target=str(tmp_path / "g/g.exe"),
                  compat_tool="GE-Proton9"),
        GameEntry(id="umu", name="Umu", kind="umu", target=str(tmp_path / "g/g.exe"))])
    problems = doctor.game_problems(sc)
    assert problems == [
        f"gone: target missing ({tmp_path}/x/x.exe)",
        f"gone: folder missing ({tmp_path}/saves)",
        "tool: compat tool GE-Proton9 is not in the sandbox",
        "umu: podstage-runtime:latest has no umu-run (podstage runtime build)",
    ]


# -- save sync ----------------------------------------------------------------

ROAMING = "drive_c/users/someone/AppData/Roaming/SomeGame"


def _sh_ok(text: str, tmp_path: Path) -> None:
    script = tmp_path / "check.sh"
    script.write_text(text)
    r = subprocess.run(["sh", "-n", str(script)], check=False,
                       capture_output=True, text=True)
    assert r.returncode == 0, r.stderr


def test_prefix_root(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    g = GameEntry(id="somegame", name="SomeGame", target="/g/SomeGame.exe")
    assert games.prefix_root(g) == (
        "/home/player/.local/share/Steam/steamapps/compatdata/"
        f"{games.shortcut_appid(g)}/pfx")
    u = GameEntry(id="somegame", name="SomeGame", kind="umu", target="/g/x.exe",
                  prefix="~/Games/umu/SomeGame")
    assert games.prefix_root(u) == f"{tmp_path}/Games/umu/SomeGame"
    u.prefix = ""
    assert games.prefix_root(u) == "/home/player/Games/umu/umu-default"
    u.env = {"GAMEID": "umu-1234"}
    assert games.prefix_root(u) == "/home/player/Games/umu/umu-1234"
    assert games.prefix_root(GameEntry(id="n", name="N", kind="native",
                                       target="/g/run.sh")) == ""


def test_default_sandbox_path(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    umu = GameEntry(id="somegame", name="SomeGame", kind="umu", target="/g/x.exe")
    native = GameEntry(id="somegame", name="SomeGame", kind="native", target="/g/run")
    proton = GameEntry(id="somegame", name="SomeGame", target="/g/x.exe")
    in_pfx = f"~/Games/umu/SomeGame/{ROAMING}"
    want = "${PREFIX}/drive_c/users/steamuser/AppData/Roaming/SomeGame"
    assert games.default_sandbox_path(umu, in_pfx) == want
    assert games.default_sandbox_path(proton, in_pfx) == want
    # A native game has no prefix: a folder below the home maps by home.
    assert games.default_sandbox_path(native, in_pfx) == (
        f"${{SANDBOX_HOME}}/Games/umu/SomeGame/{ROAMING}")
    assert games.default_sandbox_path(native, "~/.local/share/SomeGame/saves") == (
        "${SANDBOX_HOME}/.local/share/SomeGame/saves")
    assert games.default_sandbox_path(native, "/mnt/data/SomeGame/saves") == (
        "/mnt/data/SomeGame/saves")


def test_sandbox_save_path(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    g = GameEntry(id="somegame", name="SomeGame", target="/g/x.exe")
    pfx = games.prefix_root(g)
    assert games.sandbox_save_path(g, SavePair(f"~/pfx/{ROAMING}")) == (
        f"{pfx}/drive_c/users/steamuser/AppData/Roaming/SomeGame")
    assert games.sandbox_save_path(g, SavePair(
        "/mnt/s", "${SANDBOX_HOME}/.config/SomeGame")) == "/home/player/.config/SomeGame"
    assert games.staging_path(g, 1) == "/run/podstage-saves/somegame/1"


def test_prefix_save_candidates(tmp_path):
    import os
    users = tmp_path / "pfx/drive_c/users"
    u = users / "steamuser"
    _touch(u / "AppData/Roaming/SomeGame/a.sav", size=3)
    _touch(u / "AppData/Roaming/SomeGame/sub/c.sav", size=4)
    _touch(u / "Documents/My Games/Other/b.sav", size=5)
    _touch(u / "AppData/Local/Microsoft/x")
    _touch(u / "AppData/Local/dxvk/y")
    _touch(u / "AppData/Roaming/wine_gecko/z")
    (u / "Saved Games/Empty").mkdir(parents=True)
    # A link out of the prefix (Wine links Documents to the host's) is no
    # save folder of this game.
    _touch(tmp_path / "outside/Big/file")
    (u / "AppData/LocalLow").mkdir(parents=True)
    (u / "AppData/LocalLow/Linked").symlink_to(tmp_path / "outside/Big")
    for p, t in ((u / "AppData/Roaming/SomeGame/a.sav", 2000),
                 (u / "AppData/Roaming/SomeGame/sub/c.sav", 3000),
                 (u / "Documents/My Games/Other/b.sav", 1000)):
        os.utime(p, (t, t))
    found = games.prefix_save_candidates(tmp_path / "pfx")
    assert [c.rel for c in found] == ["AppData/Roaming/SomeGame",
                                      "Documents/My Games/Other"]
    first = found[0]
    assert first.path == u / "AppData/Roaming/SomeGame"
    assert (first.files, first.size, first.newest) == (2, 7, 3000)
    assert (found[1].files, found[1].size, found[1].newest) == (1, 5, 1000)
    assert games.prefix_save_candidates(tmp_path / "nothing") == []


def test_save_problems(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)

    def problems(kind="native", **kw):
        pair = SavePair(kw.pop("host", "/mnt/s"), kw.pop("sandbox", ""))
        g = GameEntry(id="somegame", name="SomeGame", kind=kind,
                      target="/g/run", saves=[pair], **kw)
        return " | ".join(games.save_problems(g))

    assert problems() == ""
    assert "system" in problems(host="/usr/share/SomeGame")
    assert "absolute" in problems(host="saves")
    assert ":" in problems(host="/mnt/a:b")
    assert ":" in problems(sandbox="/home/player/a:b")
    assert "absolute" in problems(sandbox="relative/x")
    assert "${PREFIX}" in problems(sandbox="${PREFIX}/drive_c/x")
    assert problems(kind="proton", sandbox="${PREFIX}/drive_c/x") == ""
    # Inside a folder the session shares live with the host.
    assert "/data/SomeGame" in problems(mounts=["/data/SomeGame:rw"],
                                        sandbox="/data/SomeGame/saves")
    assert problems(mounts=["/data/SomeGame"], sandbox="/data/SomeGame/saves") == ""
    assert f"{tmp_path}/pfx" in problems(
        kind="umu", prefix="~/pfx",
        sandbox="${PREFIX}/drive_c/users/steamuser/Saved Games/SomeGame")
    # The umu default prefix lives in the sandbox, nothing shared.
    assert problems(kind="umu", sandbox="${PREFIX}/drive_c/x") == ""


def test_save_problems_fail_validation(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    g = GameEntry(id="somegame", name="SomeGame", kind="native", target="/g/run",
                  saves=[SavePair("/mnt/s", "/srv/shared/saves")])
    SessionConfig(name="deck", games=[g]).validate_games()
    with pytest.raises(ValueError, match="/srv/shared"):
        SessionConfig(name="deck", games=[g],
                      extra_mounts=["/srv/shared:rw"]).validate_games()
    g.saves[0].sandbox = "${PREFIX}/x"
    with pytest.raises(ValueError, match="PREFIX"):
        SessionConfig(name="deck", games=[g]).validate_games()


def test_save_binds_create_host_folder_when_safe(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    (tmp_path / "Games/pfx/drive_c/users/someone/AppData/Roaming").mkdir(parents=True)
    a = GameEntry(id="somegame", name="SomeGame", kind="native", target="/g/run",
                  saves=[SavePair("~/.local/share/SomeGame/saves")])
    b = GameEntry(id="other", name="Other", target="/g/x.exe",
                  saves=[SavePair(f"~/Games/pfx/{ROAMING}")])
    plain = GameEntry(id="plain", name="Plain", target="/g/y.exe")
    sc = SessionConfig(name="deck", games=[a, b, plain])
    binds, pending = games.save_binds("deck", sc)
    root = config.SAVES_ROOT / "deck"
    assert binds == [
        (tmp_path / ".local/share/SomeGame/saves", "/run/podstage-saves/somegame/0"),
        (tmp_path / f"Games/pfx/{ROAMING}", "/run/podstage-saves/other/0"),
        (root, str(root))]
    assert pending == []
    assert all(h.is_dir() for h, _ in binds)
    assert games.save_binds("deck", SessionConfig(name="deck", games=[plain])) == ([], [])


def test_save_binds_pending_inside_missing_prefix(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    g = GameEntry(id="somegame", name="SomeGame", kind="umu", target="/g/x.exe",
                  saves=[SavePair(f"~/Games/umu/SomeGame/{ROAMING}")])
    binds, pending = games.save_binds("deck", SessionConfig(name="deck", games=[g]))
    root = config.SAVES_ROOT / "deck"
    assert binds == [(root, str(root))]
    assert len(pending) == 1 and "somegame" in pending[0]
    assert f"{tmp_path}/Games/umu/SomeGame/{ROAMING}" in pending[0]
    assert "drive_c" in pending[0]
    assert not (tmp_path / "Games/umu").exists()
    # The prefix exists: missing folders below drive_c are created.
    (tmp_path / "Games/umu/SomeGame/drive_c").mkdir(parents=True)
    binds, pending = games.save_binds("deck", SessionConfig(name="deck", games=[g]))
    assert pending == [] and (tmp_path / f"Games/umu/SomeGame/{ROAMING}").is_dir()


def test_save_binds_never_recreate_a_synced_host_folder(monkeypatch, tmp_path):
    import json
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    g = GameEntry(id="somegame", name="SomeGame", kind="native", target="/g/run",
                  saves=[SavePair("~/SomeGame/saves")])
    sc = SessionConfig(name="deck", games=[g])
    host = tmp_path / "SomeGame/saves"
    vault = config.saves_vault("deck", "somegame")
    vault.mkdir(parents=True)
    ident = [str(host), games.sandbox_save_path(g, g.saves[0])]
    (vault / "state.json").write_text(json.dumps(
        {"pairs": {"0": {"manifest": {}, "status": "synced", "identity": ident}}}))
    binds, pending = games.save_binds("deck", sc)
    assert binds == [(config.SAVES_ROOT / "deck", str(config.SAVES_ROOT / "deck"))]
    assert len(pending) == 1 and "synced before" in pending[0]
    assert not host.exists()
    # Another folder at that index: no agreed state for it, created.
    g.saves[0].host = "~/Other/saves"
    binds, pending = games.save_binds("deck", sc)
    assert pending == [] and (tmp_path / "Other/saves").is_dir()


def test_save_problems_guard_homes_and_engine_paths(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)

    def problems(host="/mnt/s", sandbox="", kind="proton"):
        g = GameEntry(id="somegame", name="SomeGame", kind=kind, target="/g/x.exe",
                      saves=[SavePair(host, sandbox)])
        return " | ".join(games.save_problems(g))

    steam = "${SANDBOX_HOME}/.local/share/Steam"
    assert "home" in problems(host="~")
    assert "home" in problems(host=str(tmp_path.parent))
    assert "vault" in problems(host=str(config.SAVES_ROOT / "deck/x"))
    assert "home" in problems(sandbox="${SANDBOX_HOME}")
    assert "home" in problems(sandbox="/home")
    assert "Steam" in problems(sandbox=f"{steam}/config")
    assert "Steam" in problems(sandbox=f"{steam}/steamapps/compatdata/1/pfx")
    assert problems(sandbox=f"{steam}/steamapps/compatdata/1/pfx/drive_c/x") == ""
    assert problems(sandbox="${PREFIX}/drive_c/users/steamuser/Saved Games/x") == ""
    assert "staging" in problems(sandbox="/run/podstage-saves/somegame/0")
    assert "vault" in problems(sandbox=str(config.SAVES_ROOT / "deck"))
    assert "vault" in problems(sandbox=str(config.SAVES_ROOT.parent))
    assert "system" in problems(sandbox="/usr/share/SomeGame")
    assert "system" in problems(sandbox="/run/x")
    assert problems(sandbox="${SANDBOX_HOME}/.config/SomeGame") == ""
    assert problems(sandbox="/mnt/data/SomeGame") == ""
    # Above, at or inside Steam's folders and podstage's own.
    for p in (".local", ".local/share", ".local/share/Steam", ".steam",
              ".steam/steam/userdata", ".local/share/podstage",
              ".local/share/podstage/launchers"):
        assert problems(sandbox=f"${{SANDBOX_HOME}}/{p}"), p
    assert problems(sandbox="${SANDBOX_HOME}/.local/share/SomeGame") == ""
    assert problems(sandbox="${SANDBOX_HOME}/.steamgames") == ""


def test_default_sandbox_path_inside_game_folder(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    g = GameEntry(id="somegame", name="SomeGame", kind="native",
                  target="~/Games/SomeGame/game.exe", mounts=["~/Data/SomeGame"])
    assert games.default_sandbox_path(g, "~/Games/SomeGame/saves") == (
        f"{tmp_path}/Games/SomeGame/saves")
    assert games.default_sandbox_path(g, "~/Data/SomeGame/cfg") == (
        f"{tmp_path}/Data/SomeGame/cfg")
    assert games.default_sandbox_path(g, "~/.local/share/SomeGame") == (
        "${SANDBOX_HOME}/.local/share/SomeGame")


def test_save_binds_and_hooks_quote_paths(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    monkeypatch.setattr(config, "SAVES_ROOT", tmp_path / "data dir/saves")
    host = tmp_path / "Games/Some Game/Spielstände"
    host.mkdir(parents=True)
    g = GameEntry(id="somegame", name="Some Game", kind="native",
                  target="~/Games/Some Game/run game.sh", args="--x 'two words'",
                  saves=[SavePair("~/Games/Some Game/Spielstände")])
    binds, _ = games.save_binds("deck", SessionConfig(name="deck", games=[g]))
    assert binds[0] == (host, "/run/podstage-saves/somegame/0")
    _sh_ok(games.launcher_script(g, sandbox="deck"), tmp_path)
    p = GameEntry(id="somegame", name="Some Game", target="~/Games/Some Game/x.exe",
                  saves=[SavePair("~/Games/Some Game/Spielstände")])
    _sh_ok(games.proton_wrapper(p, sandbox="deck"), tmp_path)
    vault = str(config.saves_vault("deck", "somegame"))
    assert vault in games.proton_wrapper(p, sandbox="deck").replace("'", "")
    from podstage.core import runtime
    args = runtime.podman_run_args(runtime.RuntimeOptions(
        home_dir=tmp_path / "home", client="deck",
        binds=[(str(h), c) for h, c in binds]), library_paths=[])
    assert f"{host}:/run/podstage-saves/somegame/0" in args
    i = args.index(f"{host}:/run/podstage-saves/somegame/0")
    assert args[i - 1] == "-v"


def test_launcher_hooks_per_kind(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    engine = "/home/player/.local/share/podstage/savesync.py"
    vault = config.saves_vault("deck", "somegame")
    saves = [SavePair("~/.local/share/SomeGame/saves")]
    for kind, cmd in (("native", "/g/run.sh"), ("umu", "umu-run /g/run.sh")):
        g = GameEntry(id="somegame", name="SomeGame", kind=kind, target="/g/run.sh",
                      saves=saves)
        text = games.launcher_script(g, sandbox="deck")
        assert "exec " not in text
        assert text.endswith(
            "export PODSTAGE_SAVES_GAME=somegame\n"
            f"python3 {engine} pre {vault} --pid $$ --game somegame || true\n"
            f'{cmd} "$@"\n'
            "rc=$?\n"
            f"python3 {engine} post {vault} || true\n"
            "exit $rc\n")
        _sh_ok(text, tmp_path)
        plain = GameEntry(id="somegame", name="SomeGame", kind=kind, target="/g/run.sh")
        assert games.launcher_script(plain).endswith(f"exec {cmd}\n")
    p = GameEntry(id="somegame", name="SomeGame", target="/g/x.exe", args="-x",
                  saves=saves)
    wrapper = f"/home/player/{games.LAUNCHER_DIR}/somegame-wrap.sh"
    opts = games.launch_options(p)
    assert opts == f"PRESSURE_VESSEL_FILESYSTEMS_RO=/g {wrapper} %command% -x"
    p.saves = []
    assert games.launch_options(p) == opts


def _run_wrapper(text: str, tmp_path: Path, *argv: str) -> subprocess.CompletedProcess:
    script = tmp_path / "wrap.sh"
    script.write_text(text)
    return subprocess.run(["sh", str(script), *argv], check=False,
                          capture_output=True, text=True)


def test_proton_wrapper_cd_then_exec(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    folder = tmp_path / "Games/Some Game"
    folder.mkdir(parents=True)
    g = GameEntry(id="somegame", name="Some Game", target="~/Games/Some Game/x.exe")
    assert games.proton_wrapper_path(g) == (
        f"/home/player/{games.LAUNCHER_DIR}/somegame-wrap.sh")
    text = games.proton_wrapper(g, sandbox="deck")
    assert text.endswith(f"cd '{folder}' || exit 1\nexec \"$@\"\n")
    # Steam starts the launch chain in its own root; the wrapper moves the
    # chain (pressure-vessel, Proton, the exe) into the start folder.
    r = _run_wrapper(text, tmp_path, "sh", "-c", 'pwd -P; echo "$1"', "_", "a b")
    assert r.returncode == 0, r.stderr
    assert r.stdout.splitlines() == [str(folder.resolve()), "a b"]
    # workdir wins over the target's folder
    (tmp_path / "Data").mkdir()
    g.workdir = "~/Data"
    r = _run_wrapper(games.proton_wrapper(g, sandbox="deck"), tmp_path, "pwd", "-P")
    assert r.stdout.strip() == str((tmp_path / "Data").resolve())
    # a missing start folder stops before the game runs
    g.workdir = "~/Gone"
    r = _run_wrapper(games.proton_wrapper(g, sandbox="deck"), tmp_path, "echo", "ran")
    assert r.returncode == 1 and "ran" not in r.stdout


def test_proton_wrapper_with_saves(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    engine = "/home/player/.local/share/podstage/savesync.py"
    vault = config.saves_vault("deck", "somegame")
    p = GameEntry(id="somegame", name="SomeGame", target="/g/x.exe",
                  saves=[SavePair("~/.local/share/SomeGame/saves")])
    text = games.proton_wrapper(p, sandbox="deck")
    assert "exec " not in text
    assert text.endswith(
        "cd /g || exit 1\n"
        "export PODSTAGE_SAVES_GAME=somegame\n"
        f"python3 {engine} pre {vault} --pid $$ --game somegame || true\n"
        '"$@"\n'
        "rc=$?\n"
        f"python3 {engine} post {vault} || true\n"
        "exit $rc\n")
    _sh_ok(text, tmp_path)
    with pytest.raises(ValueError, match="sandbox name"):
        games.proton_wrapper(p, sandbox="")


def test_write_launchers_drops_old_saves_wrapper(tmp_path):
    d = tmp_path / games.LAUNCHER_DIR
    d.mkdir(parents=True)
    (d / "somegame-saves.sh").write_text("#!/bin/sh\n")
    p = GameEntry(id="somegame", name="SomeGame", target="/g/x.exe")
    games.write_launchers(tmp_path, [p], sandbox="deck")
    assert sorted(f.name for f in d.iterdir()) == ["somegame-wrap.sh"]
    w = d / "somegame-wrap.sh"
    assert w.stat().st_mode & 0o111
    p.saves = [SavePair("/mnt/s")]
    games.write_launchers(tmp_path, [p], sandbox="deck")
    assert "post" in w.read_text()
    games.write_launchers(tmp_path, [], sandbox="deck")
    assert not w.exists()


def test_write_save_plans(monkeypatch, tmp_path):
    import json

    from podstage.core import savesync
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    home = tmp_path / "sandbox"
    g = GameEntry(id="somegame", name="SomeGame", target="/g/x.exe",
                  saves=[SavePair(f"~/pfx/{ROAMING}"),
                         SavePair("/mnt/cfg", "${SANDBOX_HOME}/.config/SomeGame")])
    plain = GameEntry(id="plain", name="Plain", target="/g/y.exe")
    games.write_save_plans(home, "deck", [g, plain])
    vault = config.saves_vault("deck", "somegame")
    assert json.loads((vault / "pairs.json").read_text()) == [
        {"host": "/run/podstage-saves/somegame/0",
         "sandbox": games.prefix_root(g)
         + "/drive_c/users/steamuser/AppData/Roaming/SomeGame",
         "host_real": f"{tmp_path}/pfx/{ROAMING}"},
        {"host": "/run/podstage-saves/somegame/1",
         "sandbox": "/home/player/.config/SomeGame",
         "host_real": "/mnt/cfg"}]
    assert not config.saves_vault("deck", "plain").exists()
    engine = home / ".local/share/podstage/savesync.py"
    assert engine.read_text() == Path(savesync.__file__).read_text()


def test_sync_games_writes_save_plans(monkeypatch, tmp_path):
    from podstage.core import runtime
    g = GameEntry(id="somegame", name="SomeGame", kind="native", target="/g/run",
                  saves=[SavePair("/mnt/s")])
    runtime._sync_games(runtime.RuntimeOptions(home_dir=tmp_path / "home",
                                               client="deck", games=[g]))
    assert (config.saves_vault("deck", "somegame") / "pairs.json").is_file()
    launcher = (tmp_path / "home" / games.LAUNCHER_DIR / "somegame.sh").read_text()
    assert str(config.saves_vault("deck", "somegame")) in launcher


# -- save sync: CLI and doctor ------------------------------------------------


def _conflict_vault(tmp_path, sandbox="deck", gid="somegame"):
    """Config pair host folder + a vault whose only pair is in conflict."""
    import json

    from podstage.core import savesync
    host, inside = tmp_path / "host/SomeGame", tmp_path / "inside/SomeGame"
    (host).mkdir(parents=True)
    (host / "a.sav").write_text("host")
    inside.mkdir(parents=True)
    (inside / "a.sav").write_text("sandbox")
    vault = config.saves_vault(sandbox, gid)
    vault.mkdir(parents=True)
    (vault / "pairs.json").write_text(json.dumps(
        [{"host": str(host), "sandbox": str(inside), "host_real": str(host)}]))
    savesync.pre(vault, 1, "SomeGame")
    savesync.post(vault)
    assert savesync.status(vault)["status"] == "conflict"
    return host, inside, vault


def _saves_cli(tmp_path, monkeypatch, *, running: bool, lock: bool = False):
    from podstage import cli
    from podstage.core import runtime
    host, inside, vault = _conflict_vault(tmp_path)
    path = tmp_path / "config.toml"
    monkeypatch.setattr(config, "CONFIG_FILE", path)
    g = GameEntry(id="somegame", name="SomeGame", kind="native", target="/g/run",
                  host_lock="SomeGame" if lock else "",
                  saves=[SavePair(str(host), str(inside))])
    AppConfig(sessions=[SessionConfig(name="deck", games=[g])]).save(path)
    monkeypatch.setattr(runtime, "status",
                        lambda: runtime.RuntimeStatus(running, client="deck"))
    monkeypatch.setattr(games, "host_lock_hits", lambda gs, proc=None: [
        games.LockHit(x, 42, "SomeGame.exe") for x in gs if x.host_lock])
    calls: list[list[str]] = []

    def fake_run(cmd, timeout=15):
        calls.append(cmd)
        return 0, ""

    monkeypatch.setattr(runtime, "_run", fake_run)

    def run(*argv):
        return cli.main(["game", "saves", "deck", "somegame", *argv])

    return run, calls, vault


def test_cli_saves_status_and_resolve_stopped_session(tmp_path, monkeypatch, capsys):
    from podstage.core import savesync
    run, calls, vault = _saves_cli(tmp_path, monkeypatch, running=False)
    assert run() == 0
    out = capsys.readouterr().out
    assert "conflict" in out and str(tmp_path / "host/SomeGame") in out
    assert all(n in out for n in savesync.status(vault)["snapshots"])
    assert run("resolve", "--keep", "host") == 0
    assert "next session start" in capsys.readouterr().out
    assert savesync.status(vault)["pending_resolution"] == "host"
    assert (tmp_path / "inside/SomeGame/a.sav").read_text() == "sandbox"
    snap = savesync.status(vault)["snapshots"][0]
    assert run("restore", snap) == 1
    assert "start the session first" in capsys.readouterr().err
    assert run("sync") == 1
    assert calls == []


def test_cli_resolve_refused_while_game_runs(tmp_path, monkeypatch, capsys):
    from podstage.core import savesync
    run, calls, vault = _saves_cli(tmp_path, monkeypatch, running=True)
    savesync.pre(vault, 7, "somegame")  # running marker, game alive
    assert run("resolve", "--keep", "host") == 1
    assert "runs in the session" in capsys.readouterr().err
    assert [c[c.index("python3") + 2] for c in calls] == ["reconcile"]
    assert savesync.status(vault)["status"] == "conflict"


def test_cli_resolve_refused_while_host_lock_matches(tmp_path, monkeypatch, capsys):
    run, calls, _ = _saves_cli(tmp_path, monkeypatch, running=True, lock=True)
    assert run("resolve", "--keep", "host") == 1
    assert "desktop" in capsys.readouterr().err
    assert run("sync") == 1
    assert calls == []


def test_cli_saves_running_session_goes_through_exec(tmp_path, monkeypatch):
    import os
    run, calls, vault = _saves_cli(tmp_path, monkeypatch, running=True)
    root = str(config.SAVES_ROOT / "deck")
    head = ["podman", "exec", "-u", f"{os.getuid()}:{os.getgid()}",
            "podstage-runtime", "python3", games.ENGINE_PATH]
    (config.SAVES_ROOT / "deck/other").mkdir()
    assert run("resolve", "--keep", "sandbox") == 0
    assert calls == [head + ["reconcile", root, "--skip", "other"],
                     head + ["resolve", str(vault), "sandbox"]]
    calls.clear()
    assert run("sync") == 0
    assert calls == [head + ["reconcile", root, "--skip", "other"]]


def test_doctor_reports_save_conflict(tmp_path, monkeypatch):
    from podstage.core import doctor, savesync
    monkeypatch.setattr(games, "host_lock_hits", lambda gs, proc=None: [])
    host, inside, vault = _conflict_vault(tmp_path)
    (tmp_path / "run").write_text("")
    gone = tmp_path / "gone/SomeGame"
    pending = tmp_path / f"pfx/{ROAMING}"
    fresh = tmp_path / "fresh/SomeGame"
    g = GameEntry(id="somegame", name="SomeGame", kind="native",
                  target=str(tmp_path / "run"),
                  saves=[SavePair(str(host), str(inside)),
                         SavePair(str(gone), "/home/player/gone"),
                         SavePair(str(pending), "/home/player/pending"),
                         SavePair(str(fresh), "/home/player/fresh")])
    # pair 2 synced before with these folders: its host folder is gone.
    state = json.loads((vault / "state.json").read_text())
    state["pairs"]["1"] = {"identity": [str(gone), "/home/player/gone"],
                           "manifest": {}, "status": "synced"}
    (vault / "state.json").write_text(json.dumps(state))
    sc = SessionConfig(name="deck", home=str(tmp_path / "home"), games=[g])
    problems = doctor.game_problems(sc)
    assert problems == [
        ("somegame: save conflict open (podstage game saves deck somegame "
         "resolve --keep host|sandbox)"),
        (f"somegame: save folder {gone} is missing; it synced before, so it is "
         "not recreated empty (unmounted drive or moved folder?)"),
    ]
    assert doctor.game_notes(sc) == [
        (f"somegame: save folder {pending} lies in a Wine prefix that is not "
         "set up yet (no drive_c), pending"),
        (f"somegame: save folder {fresh} is missing, created at the next "
         "session start"),
    ]
    assert not fresh.exists()
    assert savesync.status(vault)["status"] == "conflict"


def test_host_folder_that_cannot_be_created(tmp_path, monkeypatch):
    """Start and doctor agree: the pair waits, doctor names it a problem."""
    import os

    from podstage.core import doctor
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    monkeypatch.setattr(games, "host_lock_hits", lambda gs, proc=None: [])
    (tmp_path / "run").write_text("")
    (tmp_path / "file").write_text("")
    blocked = tmp_path / "file/SomeGame"
    assert games.missing_host_folder(blocked, False) == (
        "problem", f"cannot be created: {tmp_path}/file is not a folder")
    g = GameEntry(id="somegame", name="SomeGame", kind="native",
                  target=str(tmp_path / "run"),
                  saves=[SavePair(str(blocked), "/home/player/saves")])
    sc = SessionConfig(name="deck", home=str(tmp_path / "home"), games=[g])
    binds, pending = games.save_binds("deck", sc)
    assert binds == [(config.SAVES_ROOT / "deck", str(config.SAVES_ROOT / "deck"))]
    assert len(pending) == 1 and "is not a folder" in pending[0]
    assert doctor.game_problems(sc) == [
        (f"somegame: save folder {blocked} cannot be created: {tmp_path}/file "
         "is not a folder")]
    assert doctor.game_notes(sc) == []
    if os.geteuid() != 0:
        ro = tmp_path / "ro"
        ro.mkdir()
        ro.chmod(0o555)
        try:
            assert games.missing_host_folder(ro / "a/b", False) == (
                "problem", f"cannot be created: {ro} is not writable")
        finally:
            ro.chmod(0o755)


# -- desktop takeover ---------------------------------------------------------

_PREFIX = "~/.local/share/Steam/steamapps/compatdata/3000000001"


def _takeover(**kw) -> GameEntry:
    base = {"id": "example-modlist", "name": "Example Modlist", "kind": "proton",
            "target": "~/mods/ExampleList/ModOrganizer.exe",
            "mounts": ["~/mods/ExampleList:rw"], "shared_prefix": _PREFIX}
    return GameEntry(**(base | kw))


def test_takeover_validation(monkeypatch, tmp_path):
    import re
    host = tmp_path / "host"
    monkeypatch.setattr(Path, "home", lambda: host)
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", tmp_path / "homes")
    sandbox_home = tmp_path / "sandboxes/deck"

    def check(*entries: GameEntry) -> None:
        SessionConfig(name="deck", home=str(sandbox_home),
                      games=list(entries)).validate_games()

    def fails(fragment: str, *entries: GameEntry) -> None:
        with pytest.raises(ValueError, match=re.escape(fragment)):
            check(*entries)

    check(_takeover())  # no host_lock: the prefix lock still holds
    fails("shared_prefix needs kind proton",
          _takeover(kind="umu", target="~/mods/ExampleList/x.exe"))
    fails("absolute", _takeover(shared_prefix="compatdata/3000000001"))
    fails("':'", _takeover(shared_prefix="/data/compat:data/3000000001"))
    fails("system path", _takeover(shared_prefix="/usr/x"))
    fails("inside the sandbox",
          _takeover(shared_prefix=str(sandbox_home / "prefixes/3000000001")))
    fails("inside the sandbox",
          _takeover(shared_prefix=str(tmp_path / "homes/other/3000000001")))
    fails("shared prefix: saves are the desktop's, no sync",
          _takeover(saves=[SavePair("~/saves/ExampleList", "${PREFIX}/drive_c/x")]))
    fails("STEAM_COMPAT_DATA_PATH",
          _takeover(env={"STEAM_COMPAT_DATA_PATH": "/data/compat/1"}))
    # own files: only below a folder the session shares live
    check(_takeover(own_files=["~/mods/ExampleList/profiles/Default/gameprefs.ini"]))
    check(_takeover(own_files=[
        f"{_PREFIX}/pfx/drive_c/users/steamuser/AppData/Local/Some Game/settings.ini"]))
    fails("not in a folder the session shares live",
          _takeover(own_files=["~/elsewhere/gameprefs.ini"]))
    fails("already per sandbox",
          _takeover(mounts=["~/mods/ExampleList:rw", "~/data/Shared"],
                    own_files=["~/data/Shared/gameprefs.ini"]))
    fails("absolute", _takeover(own_files=["mods/ExampleList/gameprefs.ini"]))
    fails("':'", _takeover(own_files=["~/mods/ExampleList/a:b.ini"]))
    # one desktop shortcut, one entry per sandbox
    other = GameEntry(id="some-game", name="Some Game", target="/g/x.exe",
                      desktop_appid=3000000001)
    fails("taken over twice", _takeover(desktop_appid=3000000001), other)
    other.desktop_appid = 3000000002
    check(_takeover(desktop_appid=3000000001), other)


def test_prefix_row_and_root(monkeypatch, tmp_path):
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    prefix = f"{tmp_path}/.local/share/Steam/steamapps/compatdata/3000000001"
    g = _takeover()
    assert games.MountRow(Path(prefix), True, "prefix") in games.game_mount_rows(g)
    assert games.prefix_root(g) == prefix + "/pfx"
    plain = _takeover(shared_prefix="")
    assert all(r.origin != "prefix" for r in games.game_mount_rows(plain))
    assert games.prefix_root(plain).startswith("/home/player/")


_RW, _RO = games._PV_KEYS


def test_runtime_env_merges_pv_rows():
    # The target folder is a derived read-only row; listed again :rw it must
    # land in one list only, pressure-vessel has no rule for a path in both.
    g = GameEntry(id="g", name="Some Game", target="/data/game/g.exe",
                  mounts=["/data/game:rw", "/data/game/sub:rw", "/data/other"])
    env = games.runtime_env(g)
    assert env[_RW] == "/data/game"
    assert env[_RO] == "/data/other"


def test_runtime_env_alias_paths(linked_home):
    g = _takeover(mounts=["~/mods/ExampleList:rw", "~/Games/Some Game", "/data/x"])
    env = games.runtime_env(g)
    prefix = "/var/home/user/.local/share/Steam/steamapps/compatdata/3000000001"
    assert env[_RW].split(":") == [
        "/var/home/user/.local/share/Steam/steamapps/compatdata/3000000001",
        "/home/user/.local/share/Steam/steamapps/compatdata/3000000001",
        "/var/home/user/mods/ExampleList", "/home/user/mods/ExampleList"]
    assert env[_RO].split(":") == [
        "/data/x", "/var/home/user/Games/Some Game", "/home/user/Games/Some Game"]
    assert env["STEAM_COMPAT_DATA_PATH"] == prefix


def test_launch_options_shared_prefix(monkeypatch):
    monkeypatch.setattr(games, "host_home", lambda: Path("/var/home/user"))
    g = _takeover(shared_prefix="~/Steam Library/steamapps/compatdata/3000000001")
    opts = games.launch_options(g)
    want = ("STEAM_COMPAT_DATA_PATH="
            "'/var/home/user/Steam Library/steamapps/compatdata/3000000001'")
    assert want in opts
    assert opts.index(want) < opts.index("%command%")
    assert "STEAM_COMPAT_DATA_PATH" not in games.launch_options(
        _takeover(shared_prefix=""))


def test_home_link_plain_and_clashing_homes(linked_home, monkeypatch):
    assert games.home_link() == ("user", Path("/var/home/user"))
    assert games.home_link_problem() == ""
    assert games.home_alias(Path("/var/home/user/mods")) == Path("/home/user/mods")
    assert games.home_alias(Path("/var/home/user")) == Path("/home/user")
    assert games.home_alias(Path("/data/mods")) is None
    # plain /home, not a link
    monkeypatch.setattr(games, "host_home", lambda: Path("/home/user"))
    assert games.home_link() is None
    assert games.home_alias(Path("/home/user/mods")) is None
    # a home outside /home, linked elsewhere
    monkeypatch.setattr(Path, "home", lambda: Path("/data/user"))
    monkeypatch.setattr(games, "host_home", lambda: Path("/mnt/data/user"))
    assert games.home_link() is None
    assert games.home_link_problem() == ""
    # host user named like the sandbox user
    monkeypatch.setattr(Path, "home", lambda: Path("/home/player"))
    monkeypatch.setattr(games, "host_home", lambda: Path("/var/home/player"))
    assert games.home_link() is None
    assert games.home_alias(Path("/var/home/player/mods")) is None
    assert "player" in games.home_link_problem()


def test_own_file_path_home_link_spelling(linked_home):
    # The file dialog's "Home" gives the /home spelling; the session's live
    # folders are the resolved one.
    assert games.own_file_path("/home/user/mods/a.ini") == "/var/home/user/mods/a.ini"
    assert games.own_file_path("/home/user") == "/var/home/user"
    assert games.own_file_path("/home/username/a.ini") == "/home/username/a.ini"
    g = _takeover(own_files=["/home/user/mods/ExampleList/profiles/a.ini"])
    assert games.own_file_problems(g) == []


def test_session_games_leave_out(tmp_path):
    ready = tmp_path / "compatdata/ready"
    (ready / "pfx").mkdir(parents=True)
    bare = tmp_path / "compatdata/bare"
    bare.mkdir()

    def entry(gid: str, prefix: Path | None = None) -> GameEntry:
        return GameEntry(id=gid, name=f"Game {gid}", target=f"/data/{gid}/g.exe",
                         shared_prefix=str(prefix or ""))

    sc = SessionConfig(name="deck", games=[
        entry("locked", ready), entry("plain"), entry("bare", bare),
        entry("gone", tmp_path / "compatdata/gone"), entry("asked", ready),
        entry("kept", ready)])
    kept, msgs = games.session_games(sc, locked={"locked", "plain"},
                                     leave_out={"asked"})
    assert [g.id for g in kept] == ["plain", "kept"]
    gone = tmp_path / "compatdata/gone/pfx"
    lead = "left out of this session"
    assert msgs == [
        f"Game locked: {lead}, runs on the desktop",
        f"Game bare: {lead}, prefix missing ({bare}/pfx)",
        f"Game gone: {lead}, prefix missing ({gone})",
        f"Game asked: {lead}, desktop Steam runs with the same account"]
    assert games.session_games(sc) == (
        [g for g in sc.games if g.id in ("locked", "plain", "asked", "kept")],
        msgs[1:3])


def test_session_mounts_and_autostart_follow_the_kept_list(tmp_path):
    (tmp_path / "a").mkdir()
    (tmp_path / "b").mkdir()
    a = GameEntry(id="a", name="A", target=str(tmp_path / "a/a.exe"), autostart=True)
    b = GameEntry(id="b", name="B", target=str(tmp_path / "b/b.exe"))
    sc = SessionConfig(name="deck", games=[a, b])
    assert games.session_mounts(sc, [b]) == ([str(tmp_path / "b")], [])
    assert games.autostart_app(sc, [b]) == ""
    assert games.autostart_app(sc, None) == str(games.game_id64(a))


def _own_entry(tmp_path: Path, *own: str) -> GameEntry:
    """A taken-over entry with its folders under tmp_path."""
    mods, prefix = tmp_path / "mods/ExampleList", tmp_path / "compatdata/3000000001"
    (prefix / "pfx").mkdir(parents=True, exist_ok=True)
    mods.mkdir(parents=True, exist_ok=True)
    return _takeover(target=str(mods / "ModOrganizer.exe"), mounts=[f"{mods}:rw"],
                     shared_prefix=str(prefix), own_files=list(own))


def test_own_binds_copy_once(tmp_path):
    ini = tmp_path / "mods/ExampleList/profiles/Default/gameprefs.ini"
    g = _own_entry(tmp_path, str(ini))
    ini.parent.mkdir(parents=True)
    ini.write_text("[Display]\nwidth=1920\n")
    copy = config.own_copy_path("deck", g.id, str(ini))
    [state] = games.own_files_state("deck", g)
    assert (state.host, state.copy, state.copied, state.desktop_missing) == \
        (ini, copy, None, False)
    assert not copy.exists()  # state is read-only

    assert games.own_binds("deck", [g]) == ([(copy, str(ini))], [])
    assert copy.read_text() == "[Display]\nwidth=1920\n"
    assert games.own_files_state("deck", g)[0].copied is not None

    ini.write_text("[Display]\nwidth=1280\n")
    assert games.own_binds("deck", [g]) == ([(copy, str(ini))], [])
    assert copy.read_text() == "[Display]\nwidth=1920\n"  # never refreshed
    assert games.reset_own_copy("deck", g, ini) == copy
    assert copy.read_text() == "[Display]\nwidth=1280\n"
    games.drop_own_copy("deck", g, ini)
    assert not copy.exists() and ini.exists()
    games.drop_own_copy("deck", g, ini)  # already gone: no error


def test_drop_own_copies_of_a_removed_game(tmp_path):
    # A later entry with the same id would otherwise pick up the old copy:
    # ensure_own_copy never refreshes one.
    ini = tmp_path / "mods/ExampleList/profiles/Default/gameprefs.ini"
    g = _own_entry(tmp_path, str(ini))
    ini.parent.mkdir(parents=True)
    ini.write_text("x")
    copy = games.ensure_own_copy("deck", g, ini)
    other = games.ensure_own_copy("deck", config.GameEntry.from_dict(
        {**g.to_dict(), "id": "other"}), ini)
    games.drop_own_copies("deck", g.id)
    assert not copy.parent.exists() and other.exists() and ini.exists()
    games.drop_own_copies("deck", g.id)  # already gone: no error


@pytest.mark.parametrize("sandbox, game_id", [
    ("deck", ""), ("", "some-game"),            # a whole sandbox or all of OWN_ROOT
    ("deck", "a/b"), ("de/ck", "some-game"),
    ("deck", "a\\b"), ("de\\ck", "some-game"),
    ("deck", ".."), ("..", "some-game"), ("deck", "a..b"),
    ("deck", ".hidden"), (".deck", "some-game"), ("deck", "."),
])
def test_drop_own_copies_refuses_odd_names(tmp_path, sandbox, game_id):
    keep = config.OWN_ROOT / "deck/other/abc-gameprefs.ini"
    keep.parent.mkdir(parents=True)
    keep.write_text("x")
    with pytest.raises(ValueError):
        games.drop_own_copies(sandbox, game_id)
    assert keep.exists()


def test_drop_own_copies_stays_inside_own_root(tmp_path, monkeypatch):
    # A symlinked game folder that leads out of OWN_ROOT is not followed.
    outside = tmp_path / "elsewhere"
    outside.mkdir()
    (outside / "keep.ini").write_text("x")
    (config.OWN_ROOT / "deck").mkdir(parents=True)
    (config.OWN_ROOT / "deck/some-game").symlink_to(outside)
    with pytest.raises(ValueError, match="outside"):
        games.drop_own_copies("deck", "some-game")
    assert (outside / "keep.ini").exists()


def test_own_binds_missing_desktop_file(tmp_path):
    ini = tmp_path / "mods/ExampleList/profiles/Default/gameprefs.ini"
    g = _own_entry(tmp_path, str(ini))
    ini.parent.mkdir(parents=True)
    ini.write_text("x")
    copy = games.ensure_own_copy("deck", g, ini)
    ini.unlink()
    assert games.own_binds("deck", [g]) == (
        [], [f"own copy of {ini} not applied, the file is gone on the desktop"])
    assert copy.read_text() == "x"  # the sandbox's copy stays
    assert games.own_files_state("deck", g)[0].desktop_missing


def test_own_binds_odd_files(tmp_path):
    mods = tmp_path / "mods/ExampleList"
    a, b = mods / "a/gameprefs.ini", mods / "b/gameprefs.ini"
    folder, link = mods / "folder.ini", mods / "link.ini"
    in_prefix = (tmp_path / "compatdata/3000000001/pfx/drive_c/users/steamuser"
                 "/Documents/My Games/Some Game/gameprefs.ini")
    g = _own_entry(tmp_path, str(a), str(b), str(folder), str(link), str(in_prefix))
    assert games.own_file_problems(g) == []
    for f in (a, b, in_prefix):
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(str(f))
    folder.mkdir()
    link.symlink_to(a)

    binds, msgs = games.own_binds("deck", [g])
    copies = [c for c, _ in binds]
    assert [h for _, h in binds] == [str(a), str(b), str(in_prefix)]
    assert len(set(copies)) == 3  # same basename, distinct copies
    assert [c.read_text() for c in copies] == [str(a), str(b), str(in_prefix)]
    assert msgs == [f"own copy of {folder} not applied, not a regular file",
                    f"own copy of {link} not applied, not a regular file"]
    assert not config.own_copy_path("deck", g.id, str(link)).exists()
    # The state names them: the session uses the desktop file there.
    states = {st.host: (st.desktop_missing, st.not_regular)
              for st in games.own_files_state("deck", g)}
    assert states == {a: (False, False), b: (False, False),
                      in_prefix: (False, False), folder: (False, True),
                      link: (False, True)}
    a.unlink()  # a dangling link is a link, not a missing file
    assert games.own_files_state("deck", g)[3].not_regular
    assert not games.own_files_state("deck", g)[3].desktop_missing


# -- desktop Steam with the same account --------------------------------------

DESKTOP_STEAM = "4243 /home/user/.local/share/Steam/ubuntu12_32/steamwebhelper"


def _steam_login(steam: Path, *users: tuple[int, bool]) -> Path:
    """A Steam root whose loginusers.vdf lists ``(steam id, most recent)``,
    each account with a userdata folder."""
    (steam / "config").mkdir(parents=True, exist_ok=True)
    body = "".join(f'\t"{sid}"\n\t{{\n\t\t"MostRecent"\t\t"{int(most)}"\n\t}}\n'
                   for sid, most in users)
    (steam / "config/loginusers.vdf").write_text(f'"users"\n{{\n{body}}}\n')
    for sid, _ in users:
        (steam / "userdata" / str(sid & 0xFFFFFFFF)).mkdir(parents=True, exist_ok=True)
    return steam


def test_same_steam_account(tmp_path, monkeypatch):
    home = _sandbox(tmp_path)                                  # account 1
    host = _steam_login(tmp_path / "host", (STEAMID, True))
    assert games.same_steam_account(home, host) is True
    other = _steam_login(tmp_path / "other", (STEAMID + 1, True))
    assert games.same_steam_account(home, other) is False
    # Two accounts, none most recent: the desktop's one is unknown.
    both = _steam_login(tmp_path / "both", (STEAMID, False), (STEAMID + 1, False))
    assert games.same_steam_account(home, both) is False
    assert games.same_steam_account(home, tmp_path / "no-steam") is False
    assert games.same_steam_account(_sandbox(tmp_path / "x", login=False), host) is False
    # No host root given: the desktop Steam is looked up.
    from podstage.core import steam
    monkeypatch.setattr(steam, "find_steam_root", lambda: host)
    assert games.same_steam_account(home) is True
    monkeypatch.setattr(steam, "find_steam_root", lambda: None)
    assert games.same_steam_account(home) is False


def test_desktop_conflicts(tmp_path, monkeypatch):
    from podstage.core import steam
    home = _sandbox(tmp_path)
    host = _steam_login(tmp_path / "host", (STEAMID, True))
    prefix = tmp_path / "compatdata/3000000001"
    (prefix / "pfx").mkdir(parents=True)
    m = GameEntry(id="m", name="Example Modlist", kind="proton",
                  target="/x/ModOrganizer.exe", shared_prefix=str(prefix))
    g = GameEntry(id="g", name="Some Game", target="/g.exe", host_lock="SomeGame")
    sc = SessionConfig(name="deck", home=str(home), games=[m, g])
    proc = tmp_path / "proc"
    _proc_entry(proc, 1, 0)
    _proc_entry(proc, 90, 1, b"wine\0", environ={"WINEPREFIX": f"{prefix}/pfx"})
    _proc_entry(proc, 91, 1, b"/g/SomeGame.exe\0")
    read: list = []
    real_same = games.same_steam_account
    monkeypatch.setattr(games, "same_steam_account",
                        lambda *a: read.append(a) or real_same(*a))

    dc = games.desktop_conflicts(sc, proc, 0, host)
    # No desktop Steam: the accounts are not read. Only shared_prefix games.
    assert dc == games.DesktopConflicts(False, ["Example Modlist"])
    assert read == []
    monkeypatch.setattr(steam, "pgrep_steam", lambda: DESKTOP_STEAM)
    assert games.desktop_conflicts(sc, proc, 0, host).steam_same_account is True
    other = _steam_login(tmp_path / "other", (STEAMID + 1, True))
    assert games.desktop_conflicts(sc, proc, 0, other).steam_same_account is False
    plain = SessionConfig(name="deck", home=str(home), games=[g])
    assert games.desktop_conflicts(plain, proc, 0, host).games == []
