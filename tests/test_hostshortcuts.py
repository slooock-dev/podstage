"""Host shortcut reader: a fake host Steam under tmp_path, never the real one.

The fake host has ``home -> var/home`` like an image-based distro, so the
home link is a spelling difference and every other symlink is not.
"""

from dataclasses import dataclass
from pathlib import Path

import pytest

from podstage.core import binvdf, games, gamescan, hostshortcuts, steam
from podstage.core.hostshortcuts import read_host_shortcuts, split_launch_options

STEAMID = 76561197960265729  # account id 1
APPID = 3000000001


@dataclass
class Host:
    steam: Path      # resolved Steam root
    home: Path       # /home/user spelling (through the link)
    real: Path       # resolved home
    config: Path     # userdata/<id>/config


def _config_vdf(mapping: dict[str, str]) -> str:
    t = "\t" * 5
    entries = "".join(f'{t}"{app}"\n{t}{{\n{t}\t"name"\t\t"{tool}"\n'
                      f'{t}\t"config"\t\t""\n{t}\t"priority"\t\t"250"\n{t}}}\n'
                      for app, tool in mapping.items())
    return ('"InstallConfigStore"\n{\n\t"Software"\n\t{\n\t\t"Valve"\n\t\t{\n'
            '\t\t\t"Steam"\n\t\t\t{\n\t\t\t\t"CompatToolMapping"\n\t\t\t\t{\n'
            f'{entries}\t\t\t\t}}\n\t\t\t}}\n\t\t}}\n\t}}\n}}\n')


def _login(steam_root: Path, *users: tuple[int, bool]) -> None:
    body = "".join(f'\t"{sid}"\n\t{{\n\t\t"AccountName"\t\t"x{sid % 10}"\n'
                   f'\t\t"MostRecent"\t\t"{int(recent)}"\n\t}}\n'
                   for sid, recent in users)
    (steam_root / "config/loginusers.vdf").write_text(f'"users"\n{{\n{body}}}\n')


@pytest.fixture
def fake_host(tmp_path, monkeypatch) -> Host:
    root = tmp_path.resolve()
    real = root / "var/home/user"
    real.mkdir(parents=True)
    (root / "home").symlink_to("var/home")
    home = root / "home/user"
    monkeypatch.setattr(Path, "home", lambda: home)

    st = real / ".local/share/Steam"
    (st / "config").mkdir(parents=True)
    _login(st, (STEAMID, True))
    (st / "config/config.vdf").write_text(_config_vdf(
        {"0": "proton_experimental", str(APPID): "GE-Proton-Example"}))
    (st / "compatibilitytools.d/GE-Proton-Example").mkdir(parents=True)
    (st / f"steamapps/compatdata/{APPID}/pfx").mkdir(parents=True)
    cfg = st / "userdata/1/config"
    (cfg / "grid").mkdir(parents=True)
    mo2 = real / "mods/ExampleList/ModOrganizer.exe"
    mo2.parent.mkdir(parents=True)
    mo2.write_bytes(b"MZ")
    return Host(steam=st, home=home, real=real, config=cfg)


def _record(host: Host, **fields) -> dict:
    rec = {"appid": APPID, "AppName": "Example Modlist",
           "Exe": f'"{host.home}/mods/ExampleList/ModOrganizer.exe"',
           "StartDir": f'"{host.home}/mods/ExampleList/"',
           "icon": "", "LaunchOptions": "", "FlatpakAppID": ""}
    rec.update(fields)
    return rec


def _write(host: Host, *records: dict | str) -> None:
    data = {"shortcuts": {str(i): r for i, r in enumerate(records)}}
    (host.config / "shortcuts.vdf").write_bytes(binvdf.dumps(data))


def _exe(host: Host, rel: str) -> Path:
    p = host.real / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_bytes(b"MZ")
    return p


def _by_appid(res: hostshortcuts.HostShortcuts) -> dict[int, hostshortcuts.HostShortcut]:
    return {s.appid: s for s in res.items}


# -- reading ------------------------------------------------------------------


def test_reads_proton_shortcut(fake_host):
    _write(fake_host, _record(fake_host))
    res = read_host_shortcuts(fake_host.steam)
    assert res.reason == "" and res.other == 0
    [s] = res.items
    assert s.name == "Example Modlist"
    assert s.appid == APPID              # unsigned, from the record
    assert s.exe == fake_host.real / "mods/ExampleList/ModOrganizer.exe"
    assert s.start_dir == fake_host.real / "mods/ExampleList"
    assert s.tool == "GE-Proton-Example" and s.tool_ok
    assert s.prefix == fake_host.steam / f"steamapps/compatdata/{APPID}"
    assert s.state == "ready"
    assert s.symlinked == []             # the home link is not noted


def test_read_odd_record_shapes(fake_host):
    """Review Focus 1: quoted or bare Exe, spaces and non-ASCII, lower-case
    keys, no LaunchOptions, StartDir with a trailing slash."""
    odd = _exe(fake_host, "Games/Some Gäme Ü/game.exe")
    bare = _exe(fake_host, "Games/Bare/run.EXE")
    _write(fake_host,
           {"appid": APPID + 1, "appname": "Some Gäme Ü",
            "exe": f'"{fake_host.home}/Games/Some Gäme Ü/game.exe"',
            "startdir": f'"{fake_host.home}/Games/Some Gäme Ü/"'},
           {"AppID": APPID + 2, "AppName": "Bare Game",
            "Exe": str(bare), "StartDir": "", "LaunchOptions": ""},
           {"appid": APPID + 3, "AppName": "Broken", "Exe": 7},
           "not a record")
    res = read_host_shortcuts(fake_host.steam)
    items = _by_appid(res)
    assert set(items) == {APPID + 1, APPID + 2}
    a = items[APPID + 1]
    assert a.name == "Some Gäme Ü"
    assert a.exe == odd
    assert a.start_dir == odd.parent
    assert (a.launch_options, a.env, a.args, a.wrappers) == ("", {}, "", [])
    b = items[APPID + 2]
    assert b.exe == bare and b.start_dir is None
    assert res.other == 1                # the record without a usable Exe


def test_scope_filter(fake_host):
    _exe(fake_host, "Games/Flat/game.exe")
    _write(fake_host,
           _record(fake_host),
           _record(fake_host, appid=APPID + 1, FlatpakAppID="org.example.Game",
                   Exe=f'"{fake_host.home}/Games/Flat/game.exe"'),
           _record(fake_host, appid=APPID + 2, Exe='"/usr/bin/lutris"',
                   LaunchOptions="lutris:rungameid/1"),
           _record(fake_host, appid=APPID + 3, Exe=f'"{fake_host.home}/Games/start.sh"'),
           _record(fake_host, appid=APPID + 4, Exe=f'"{fake_host.home}/Games/game.x86_64"'))
    res = read_host_shortcuts(fake_host.steam)
    assert [s.appid for s in res.items] == [APPID]
    assert res.other == 4


def test_tool_resolution(fake_host):
    (fake_host.steam / "config/config.vdf").write_text(_config_vdf(
        {"0": "proton_experimental", str(APPID): "GE-Proton-Example",
         str(APPID + 2): "GE-Proton-Missing"}))
    for app in (APPID + 1, APPID + 2):
        (fake_host.steam / f"steamapps/compatdata/{app}/pfx").mkdir(parents=True)
    _write(fake_host, _record(fake_host),
           _record(fake_host, appid=APPID + 1), _record(fake_host, appid=APPID + 2))
    items = _by_appid(read_host_shortcuts(fake_host.steam))
    assert (items[APPID].tool, items[APPID].tool_ok) == ("GE-Proton-Example", True)
    # No own entry: the global default, an official tool counts by name.
    assert (items[APPID + 1].tool, items[APPID + 1].tool_ok) == ("proton_experimental", True)
    assert items[APPID + 1].state == "ready"
    # A custom tool without its compatibilitytools.d folder.
    assert items[APPID + 2].tool == "GE-Proton-Missing"
    assert items[APPID + 2].state == "tool_missing"

    assert hostshortcuts.host_compat_tool(fake_host.steam, APPID + 9) == "proton_experimental"
    (fake_host.steam / "config/config.vdf").write_text(_config_vdf({}))
    assert hostshortcuts.host_compat_tool(fake_host.steam, APPID) == ""
    (fake_host.steam / "config/config.vdf").unlink()
    assert hostshortcuts.host_compat_tool(fake_host.steam, APPID) == ""


def test_prefix_from_launch_options(fake_host):
    pfx = fake_host.real / "mods/ExampleList/prefix/pfx"
    pfx.mkdir(parents=True)
    opts = (f'STEAM_COMPAT_DATA_PATH="{fake_host.home}/mods/ExampleList/prefix/" '
            "PROTON_LOG=1 %command%")
    _write(fake_host, _record(fake_host, appid=APPID + 1, LaunchOptions=opts))
    (fake_host.steam / f"steamapps/compatdata/{APPID + 1}/pfx").mkdir(parents=True)
    [s] = read_host_shortcuts(fake_host.steam).items
    assert s.prefix == pfx.parent        # resolved, the default is not used
    assert s.env == {"PROTON_LOG": "1"}
    assert s.launch_options == opts


def test_no_pfx_is_no_prefix(fake_host):
    (fake_host.steam / f"steamapps/compatdata/{APPID + 1}").mkdir(parents=True)
    (fake_host.real / "mods/ExampleList/prefix").mkdir()
    opts = f"STEAM_COMPAT_DATA_PATH={fake_host.home}/mods/ExampleList/prefix %command%"
    _write(fake_host, _record(fake_host, appid=APPID + 1),
           _record(fake_host, appid=APPID + 2, LaunchOptions=opts))
    items = _by_appid(read_host_shortcuts(fake_host.steam))
    for app in (APPID + 1, APPID + 2):
        assert items[app].prefix is None
        assert items[app].state == "no_prefix"


def test_split_launch_options(fake_host):
    assert split_launch_options("PROTON_LOG=1 mangohud %command% -skipintro") == (
        {"PROTON_LOG": "1"}, ["mangohud"], "-skipintro")
    assert split_launch_options("-skipintro -windowed") == ({}, [], "-skipintro -windowed")
    assert split_launch_options("") == ({}, [], "")
    assert split_launch_options('A="x y" gamemoderun mangohud %command%') == (
        {"A": "x y"}, ["gamemoderun", "mangohud"], "")
    # Unbalanced quotes are split on blanks, never raised.
    assert split_launch_options('A="x %command% -b')[2] == "-b"

    a, b = fake_host.real / "data/a", fake_host.real / "data/b"
    a.mkdir(parents=True)
    b.mkdir()
    data = fake_host.steam / f"steamapps/compatdata/{APPID}"
    opts = (f"STEAM_COMPAT_MOUNTS={fake_host.home}/data/a:{b}:/nonexistent "
            f"STEAM_COMPAT_DATA_PATH={data} DXVK_HUD=1 %command%")
    _write(fake_host, _record(fake_host, LaunchOptions=opts))
    [s] = read_host_shortcuts(fake_host.steam).items
    assert s.mounts == [a, b]
    assert s.env == {"DXVK_HUD": "1"}
    assert s.prefix == data


def test_art_slots_and_fallback(fake_host, monkeypatch):
    grid = fake_host.config / "grid"
    for name in (f"{APPID}p.png", f"{APPID}.jpg", f"{APPID}_hero.png",
                 f"{APPID}_logo.png", f"{APPID + 1}p.jpeg"):
        (grid / name).write_bytes(b"x")
    icon = fake_host.real / "mods/ExampleList/icon.png"
    icon.write_bytes(b"x")
    folder = fake_host.real / "Games/Some Game"
    _exe(fake_host, "Games/Some Game/game.exe")
    for name in ("logo.png", "background.jpg", "cover.png"):
        (folder / name).write_bytes(b"x")
    _write(fake_host, _record(fake_host, icon=str(icon)),
           _record(fake_host, appid=APPID + 1, icon="C:\\game.ico",
                   Exe=f'"{fake_host.home}/Games/Some Game/game.exe"',
                   StartDir=f'"{fake_host.home}/Games/Some Game"'))
    # The list read walks no folder: grid files and the record's icon only.
    real_scan = gamescan.scan_folder
    monkeypatch.setattr(gamescan, "scan_folder", lambda *a, **kw: pytest.fail("walked"))
    items = _by_appid(read_host_shortcuts(fake_host.steam))
    full = {"grid": grid / f"{APPID}p.png", "wide": grid / f"{APPID}.jpg",
            "hero": grid / f"{APPID}_hero.png", "logo": grid / f"{APPID}_logo.png",
            "icon": icon}
    assert items[APPID].art == full
    assert items[APPID + 1].art == {"grid": grid / f"{APPID + 1}p.jpeg"}
    assert hostshortcuts.complete_art(items[APPID]) == full   # nothing missing

    # Missing slots from the folder scan, bounded to the depth art is
    # collected at; a grid file still wins.
    depths: list[int] = []

    def scan(folder, max_depth=gamescan.MAX_DEPTH):
        depths.append(max_depth)
        return real_scan(folder, max_depth)

    monkeypatch.setattr(gamescan, "scan_folder", scan)
    assert hostshortcuts.complete_art(items[APPID + 1]) == {
        "grid": grid / f"{APPID + 1}p.jpeg", "logo": folder / "logo.png",
        "hero": folder / "background.jpg"}
    assert depths == [gamescan.ART_DEPTH]
    assert items[APPID + 1].art == {"grid": grid / f"{APPID + 1}p.jpeg"}  # unchanged


def test_read_without_steam_login_or_valid_vdf(fake_host, monkeypatch):
    """Review Focus 2: every failure is an empty list plus one reason."""
    _write(fake_host, _record(fake_host))
    sc = fake_host.config / "shortcuts.vdf"

    # The default root is looked up at call time, through the steam module.
    monkeypatch.setattr(steam, "find_steam_root", lambda: None)
    res = read_host_shortcuts()
    assert (res.items, res.reason) == ([], "host Steam not found")
    monkeypatch.setattr(steam, "find_steam_root", lambda: fake_host.steam)
    assert [s.appid for s in read_host_shortcuts().items] == [APPID]

    def empty(why: str) -> None:
        res = read_host_shortcuts(fake_host.steam)
        assert res.items == [] and res.other == 0
        assert why in res.reason

    good = sc.read_bytes()
    sc.write_bytes(b"")
    empty("shortcuts.vdf unreadable")
    sc.write_bytes(good[:-7])
    empty("shortcuts.vdf unreadable")
    # Cut inside the appid int32, not only inside a string.
    field = good.index(b"\x02appid\x00") + len(b"\x02appid\x00")
    for n in (1, 3):
        sc.write_bytes(good[:field + n])
        empty("shortcuts.vdf unreadable")
    sc.write_bytes(binvdf.dumps({"other": {}}))
    empty("shortcuts.vdf unreadable")
    # Nested maps past the parser's depth, and a file far past Steam's size.
    deep = 5000
    sc.write_bytes(b"".join(b"\x00k\x00" for _ in range(deep)) + b"\x08" * (deep + 1))
    empty("shortcuts.vdf unreadable")
    sc.write_bytes(good + b"\x00" * hostshortcuts.SHORTCUTS_MAX)
    empty("shortcuts.vdf unreadable")
    sc.unlink()
    empty("no non-Steam shortcuts")

    # Two accounts, none most recent: the host side refuses to guess.
    sc.write_bytes(good)
    (fake_host.steam / "userdata/2/config").mkdir(parents=True)
    _login(fake_host.steam, (STEAMID, False), (STEAMID + 1, False))
    empty("several Steam accounts, none marked most recent")
    assert games.active_userdata_in(fake_host.steam, strict=True) is None
    # The sandbox semantics stay: the first account with user data.
    assert games.active_userdata_in(fake_host.steam) == fake_host.steam / "userdata/1"

    (fake_host.steam / "config/loginusers.vdf").unlink()
    empty("no Steam login on the host")


def test_host_account_is_most_recent_or_only(fake_host):
    """Strict: the MostRecent account or the only one listed, never another
    account's user data found by elimination."""
    _write(fake_host, _record(fake_host))
    steam_root = fake_host.steam

    def strict():
        return games.active_userdata_in(steam_root, strict=True)

    # MostRecent account 2 has no user data, account 1 does.
    _login(steam_root, (STEAMID, False), (STEAMID + 1, True))
    assert strict() is None
    res = read_host_shortcuts(steam_root)
    assert res.items == [] and res.reason == "no user data for the host's Steam account"
    assert games.active_userdata_in(steam_root) == steam_root / "userdata/1"  # sandbox

    # One account, not marked: it is the account.
    _login(steam_root, (STEAMID, False))
    assert strict() == steam_root / "userdata/1"
    assert [s.appid for s in read_host_shortcuts(steam_root).items] == [APPID]

    # No login listed: one userdata folder is not enough on the host.
    (steam_root / "config/loginusers.vdf").unlink()
    assert strict() is None
    assert read_host_shortcuts(steam_root).reason == "no Steam login on the host"
    assert games.active_userdata_in(steam_root) == steam_root / "userdata/1"  # sandbox


def test_active_userdata_reads_the_sandbox_steam(tmp_path):
    steam_root = tmp_path / "home" / games.STEAM_DIR
    (steam_root / "config").mkdir(parents=True)
    (steam_root / "userdata/1").mkdir(parents=True)
    _login(steam_root, (STEAMID, True))
    assert games.active_userdata(tmp_path / "home") == steam_root / "userdata/1"
    assert games.active_userdata_in(steam_root) == steam_root / "userdata/1"


def test_symlinked_spelling_noted(fake_host):
    real_game = fake_host.real.parents[2] / "data/Some Game"   # outside the home
    real_game.mkdir(parents=True)
    (real_game / "game.exe").write_bytes(b"MZ")
    (fake_host.real / "Games").mkdir()
    (fake_host.real / "Games/link").symlink_to(real_game)
    raw_exe = f"{fake_host.home}/Games/link/game.exe"
    raw_dir = f"{fake_host.home}/Games/link"
    _write(fake_host, _record(fake_host, Exe=f'"{raw_exe}"', StartDir=f'"{raw_dir}"'))
    [s] = read_host_shortcuts(fake_host.steam).items
    assert s.exe == real_game / "game.exe"
    assert s.start_dir == real_game
    assert s.symlinked == [raw_exe, raw_dir]
