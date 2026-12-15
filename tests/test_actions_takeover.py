"""Takeover actions: the desktop's shortcuts, the preview and the takeover
(core.actions.takeover), on a fake host Steam under tmp_path."""

from dataclasses import dataclass
from pathlib import Path

import pytest

from podstage import config
from podstage.config import AppConfig, GameEntry, SessionConfig
from podstage.core import binvdf, steam
from podstage.core.actions import ActionError, FieldErrors, NotFound
from podstage.core.actions import games as ga
from podstage.core.actions import takeover as ta
from podstage.core.session import Session

STEAMID = 76561197960265729   # account id 1
APPID = 3000000001
MO2_APPID = 3000000002
MO2_INI = ("[General]\nselected_profile=@ByteArray(Default)\n"
           "[customExecutables]\nsize=1\n"
           "1\\title=Play Game\n1\\binary=Z:\\\\opt\\\\games\\\\example\\\\game.exe\n")


@dataclass
class Host:
    home: Path
    steam: Path
    shortcuts: Path


def _compat_vdf(mapping: dict[str, str]) -> str:
    t = "\t" * 5
    entries = "".join(f'{t}"{app}"\n{t}{{\n{t}\t"name"\t\t"{tool}"\n'
                      f'{t}\t"config"\t\t""\n{t}\t"priority"\t\t"250"\n{t}}}\n'
                      for app, tool in mapping.items())
    return ('"InstallConfigStore"\n{\n\t"Software"\n\t{\n\t\t"Valve"\n\t\t{\n'
            '\t\t\t"Steam"\n\t\t\t{\n\t\t\t\t"CompatToolMapping"\n\t\t\t\t{\n'
            f'{entries}\t\t\t\t}}\n\t\t\t}}\n\t\t}}\n\t}}\n}}\n')


def _record(appid: int, name: str, exe: Path, options: str = "") -> dict:
    return {"appid": appid, "AppName": name, "Exe": f'"{exe}"',
            "StartDir": f'"{exe.parent}/"', "icon": "", "LaunchOptions": options,
            "FlatpakAppID": ""}


@pytest.fixture
def host(tmp_path, monkeypatch) -> Host:
    """Host home and Steam under tmp_path: "Example Game" on a custom
    Proton, the MO2 shortcut "ExampleList" and one Linux shortcut."""
    home = (tmp_path / "home").resolve()
    st = home / ".local/share/Steam"
    (st / "config").mkdir(parents=True)
    (st / "config/loginusers.vdf").write_text(
        f'"users"\n{{\n\t"{STEAMID}"\n\t{{\n\t\t"AccountName"\t\t"user"\n'
        '\t\t"MostRecent"\t\t"1"\n\t}\n}\n')
    (st / "config/config.vdf").write_text(_compat_vdf(
        {"0": "proton_experimental", str(APPID): "GE-Proton-Example",
         str(MO2_APPID): "GE-Proton-Example"}))
    (st / "compatibilitytools.d/GE-Proton-Example").mkdir(parents=True)
    for app in (APPID, MO2_APPID):
        (st / f"steamapps/compatdata/{app}/pfx").mkdir(parents=True)
    cfg = st / "userdata/1/config"
    (cfg / "grid").mkdir(parents=True)
    (cfg / "grid" / f"{APPID}p.png").write_bytes(b"")
    game = home / "Games/Example/game.exe"
    game.parent.mkdir(parents=True)
    game.write_bytes(b"MZ")
    mo2 = home / "Games/ExampleList/ModOrganizer.exe"
    mo2.parent.mkdir(parents=True)
    mo2.write_bytes(b"MZ")
    (mo2.parent / "ModOrganizer.ini").write_text(MO2_INI)
    records = [_record(APPID, "Example Game", game),
               _record(MO2_APPID, "ExampleList", mo2, '"moshortcut://:Play Game"'),
               {"appid": 3000000003, "AppName": "Example Tool", "Exe": '"/usr/bin/true"'}]
    shortcuts = cfg / "shortcuts.vdf"
    shortcuts.write_bytes(binvdf.dumps(
        {"shortcuts": {str(i): r for i, r in enumerate(records)}}))
    monkeypatch.setattr(Path, "home", lambda: home)
    monkeypatch.setattr(ga, "_steam_root", lambda: st)
    return Host(home, st, shortcuts)


def _cfg(*sessions: SessionConfig) -> None:
    AppConfig(sessions=list(sessions) or [SessionConfig(name="deck")],
              sessions_home_root=str(config.SESSIONS_HOME_ROOT)).save(config.CONFIG_FILE)


def _sb(name: str = "deck") -> SessionConfig:
    sc = AppConfig.load(config.CONFIG_FILE).get(name)
    assert sc is not None
    return sc


def _official(host: Host) -> None:
    (host.steam / "config/config.vdf").write_text(_compat_vdf(
        {"0": "proton_experimental", str(APPID): "proton_experimental"}))


# -- list ----------------------------------------------------------------------

def test_desktop_shortcuts_lists_the_windows_games_read_only(host):
    _cfg()
    before = (host.shortcuts.read_bytes(), host.shortcuts.stat().st_mtime_ns)
    out = ta.desktop_shortcuts("deck")
    assert (out["other"], out["reason"]) == (1, "")
    item = {i["appid"]: i for i in out["items"]}[APPID]
    assert item == {
        "appid": APPID, "name": "Example Game", "exe": "~/Games/Example/game.exe",
        "start_dir": "~/Games/Example", "launch_options": "", "tool": "GE-Proton-Example",
        "state": "ready", "reason": "", "needs_library_rw": False, "taken_by": "",
        "art": ["grid"]}
    assert (host.shortcuts.read_bytes(), host.shortcuts.stat().st_mtime_ns) == before


def test_desktop_shortcuts_without_a_host_steam(host, monkeypatch):
    _cfg()
    monkeypatch.setattr(ga, "_steam_root", lambda: None)
    assert ta.desktop_shortcuts("deck") == {
        "items": [], "other": 0, "reason": "host Steam not found"}


def test_desktop_shortcuts_order_and_states(host):
    _cfg()
    out = ta.desktop_shortcuts("deck", target=str(host.home / "Games/ExampleList/ModOrganizer.exe"))
    assert [i["name"] for i in out["items"]] == ["ExampleList", "Example Game"]
    _official(host)
    item = {i["appid"]: i for i in ta.desktop_shortcuts("deck")["items"]}[APPID]
    assert (item["state"], item["needs_library_rw"]) == ("ready", True)
    with pytest.raises(NotFound):
        ta.desktop_shortcuts("nope")
    with pytest.raises(NotFound):
        ta.desktop_shortcuts("deck", game_id="missing")


# -- preview -------------------------------------------------------------------

def test_preview_shows_the_entry_and_writes_nothing(host):
    _cfg()
    before = config.CONFIG_FILE.read_text()
    p = ta.takeover_preview("deck", APPID)
    assert (p["state"], p["needs_library_rw"], p["mo2"]) == ("ready", False, False)
    g = p["entry"]
    assert (g["name"], g["target"], g["desktop_appid"]) == (
        "Example Game", "~/Games/Example/game.exe", APPID)
    assert g["shared_prefix"] == f"~/.local/share/Steam/steamapps/compatdata/{APPID}"
    assert g["mounts"] == ["~/Games/Example:rw"] and "id" in g
    assert p["lines"][0].startswith("Fills: name")
    assert config.CONFIG_FILE.read_text() == before


def test_preview_of_an_mo2_shortcut_names_its_start(host):
    _cfg()
    p = ta.takeover_preview("deck", MO2_APPID)
    assert (p["mo2"], p["start"]) == (True, "Play Game")
    assert p["entry"]["args"] == '"moshortcut://:Play Game"'


def test_preview_of_a_refused_shortcut(host):
    _cfg()
    (host.steam / f"steamapps/compatdata/{APPID}/pfx").rmdir()
    p = ta.takeover_preview("deck", APPID)
    assert (p["state"], p["entry"]) == ("no_prefix", None)
    assert p["reason"].startswith("never started on the desktop")
    assert p["lines"][0].startswith("Not possible: ")


def test_preview_and_takeover_check_the_appid_and_name(host):
    _cfg()
    for bad in ("3000000001", True, None):
        with pytest.raises(FieldErrors):
            ta.takeover_preview("deck", bad)
    with pytest.raises(NotFound):
        ta.takeover_preview("deck", 123)
    with pytest.raises(FieldErrors):
        ta.take_over("deck", APPID, name="bad\x00name")


# -- takeover ------------------------------------------------------------------

def test_takeover_adds_the_entry_once(host):
    _cfg()
    res = ta.take_over("deck", APPID, name="Example Game Desktop")
    assert res["game"]["id"] == "example-game-desktop" and res["game"]["desktop"]
    [g] = _sb().games
    assert (g.name, g.desktop_appid, g.autostart, g.mounts) == (
        "Example Game Desktop", APPID, False, ["~/Games/Example:rw"])
    item = {i["appid"]: i for i in ta.desktop_shortcuts("deck")["items"]}[APPID]
    assert (item["state"], item["taken_by"]) == ("taken", "example-game-desktop")
    with pytest.raises(ActionError) as e:
        ta.take_over("deck", APPID)
    assert (e.value.code, e.value.status, e.value.extra) == (
        "takeover_refused", 409, {"state": "taken"})
    assert len(_sb().games) == 1


def test_takeover_on_steams_own_proton_asks_for_library_rw(host):
    _cfg()
    _official(host)
    before = config.CONFIG_FILE.read_text()
    with pytest.raises(ActionError) as e:
        ta.take_over("deck", APPID)
    assert (e.value.code, e.value.extra["confirm"]) == ("confirm_needed", ["library_rw"])
    assert config.CONFIG_FILE.read_text() == before
    res = ta.take_over("deck", APPID, confirm=["library_rw"])
    assert res["library_rw"] and _sb().library_rw


def test_takeover_refills_an_existing_entry(host):
    old = GameEntry(id="example", name="Example", target="/opt/games/example/game.exe",
                    autostart=True, env={"KEEP": "1"})
    _cfg(SessionConfig(name="deck", games=[old]))
    with pytest.raises(ActionError) as e:
        ta.take_over("deck", APPID, game_id="example")
    assert e.value.extra["confirm"] == ["new_shortcut_id"]
    ta.take_over("deck", APPID, game_id="example", confirm=["new_shortcut_id"])
    [g] = _sb().games
    assert (g.id, g.name, g.autostart, g.desktop_appid, g.env) == (
        "example", "Example Game", True, APPID, {})
    # The entry itself holds the shortcut: refilling it is no second takeover.
    item = {i["appid"]: i for i in ta.desktop_shortcuts("deck", game_id="example")["items"]}
    assert item[APPID]["state"] == "ready"


def test_takeover_neither_asks_about_nor_closes_the_desktop_steam(host, monkeypatch):
    """The takeover writes the podstage config only: the desktop Steam is a
    question of the session start, never of the takeover."""
    _cfg()
    monkeypatch.setattr(steam, "pgrep_steam", lambda: "4242")

    def closed(*_a, **_kw):
        raise AssertionError("the takeover closed a Steam")

    monkeypatch.setattr(Session, "close_desktop_steam", closed)
    monkeypatch.setattr(Session, "close_host_steam", closed)
    assert ta.take_over("deck", APPID)["game"]["desktop"]
