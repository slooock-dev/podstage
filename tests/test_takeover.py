"""Takeover builder and scan matching, on the fake host of test_hostshortcuts."""

from dataclasses import replace
from pathlib import Path

import pytest
import test_hostshortcuts
from test_hostshortcuts import APPID, Host, _config_vdf, _exe, _record, _write

from podstage.config import AppConfig, GameEntry, SessionConfig
from podstage.core import games, gamescan, takeover
from podstage.core.hostshortcuts import HostShortcut, read_host_shortcuts

fake_host = test_hostshortcuts.fake_host   # the fixture, under its name

MO2_INI = (
    "[General]\nselected_profile=@ByteArray(Default)\n"
    "[customExecutables]\nsize=2\n"
    "1\\title=Play Game\n1\\binary=Z:\\\\games\\\\Some Game\\\\game.exe\n"
    "2\\title=Example SE\n"
    "2\\binary=Z:\\\\games\\\\Some Game\\\\some_se64_loader.exe\n")


def _modlist(host: Host) -> Path:
    """The fixture's modlist folder with an ini, a profile with local INIs
    and the four grid pictures of the shortcut."""
    folder = host.real / "mods/ExampleList"
    (folder / "ModOrganizer.ini").write_text(MO2_INI)
    profile = folder / "profiles/Default"
    profile.mkdir(parents=True)
    (profile / "settings.ini").write_text("[General]\nLocalSettings=true\n")
    (profile / "gameprefs.ini").write_text("")
    (profile / "modlist.txt").write_text("")
    for stem in (f"{APPID}p", f"{APPID}", f"{APPID}_hero", f"{APPID}_logo"):
        (host.config / "grid" / f"{stem}.png").write_bytes(b"")
    return folder


def _shortcut(host: Host, **fields) -> HostShortcut:
    _write(host, _record(host, **fields))
    [sh] = read_host_shortcuts(host.steam).items
    return sh


def _sandbox(tmp_path: Path, **kw) -> SessionConfig:
    return SessionConfig(name="deck", home=str(tmp_path / "sandboxes/deck"), **kw)


def _set_tool(host: Host, tool: str) -> None:
    (host.steam / "config/config.vdf").write_text(
        _config_vdf({"0": "proton_experimental", str(APPID): tool}))


# -- build --------------------------------------------------------------------


def test_build_modlist_entry(fake_host, tmp_path):
    _modlist(fake_host)
    sh = _shortcut(fake_host, LaunchOptions='"moshortcut://:Play Game"')
    sc = _sandbox(tmp_path)
    t = takeover.build(sc, sh)
    assert t.state == "ready" and not t.needs_library_rw
    g = t.entry
    assert g is not None
    assert g.id == "example-modlist" and g.name == "Example Modlist"
    assert g.kind == "proton"
    assert g.target == "~/mods/ExampleList/ModOrganizer.exe"
    assert g.args == '"moshortcut://:Play Game"'
    assert g.compat_tool == "GE-Proton-Example"
    assert g.mounts == ["~/mods/ExampleList:rw"]
    assert g.workdir == ""             # StartDir is the exe folder
    assert g.shared_prefix == (
        f"~/.local/share/Steam/steamapps/compatdata/{APPID}")
    assert g.desktop_appid == APPID
    assert g.host_lock == games.lock_pattern(
        str(fake_host.real / "mods/ExampleList/ModOrganizer.exe"))
    assert g.own_files == ["~/mods/ExampleList/profiles/Default/gameprefs.ini"]
    assert set(g.art) == {"grid", "wide", "hero", "logo"}
    assert g.art["grid"].startswith("~/.local/share/Steam/userdata/1/")
    assert t.start == "Play Game" and t.mo2 is not None
    assert t.own == g.own_files and t.not_taken == []
    sc.games.append(g)
    sc.validate_games()

    lines = takeover.dry_run_lines(t)
    assert lines[0].startswith("Fills: name, artwork (4 pictures), compat tool, "
                               "folder (write), shared prefix, desktop lock, "
                               'direct start "Play Game", own copy gameprefs.ini')
    assert not any(line.startswith("Not taken over") for line in lines)


def test_build_choices(fake_host, tmp_path):
    """Explicit start, own files, name and id win over the defaults."""
    folder = _modlist(fake_host)
    sh = _shortcut(fake_host)
    taken = GameEntry(id="example-modlist", name="Other", target="/g/x.exe")
    sc = _sandbox(tmp_path, games=[taken])
    t = takeover.build(sc, sh)
    assert t.entry.id == "example-modlist-2"
    assert t.start == "Example SE"     # no moshortcut argument: the loader
    t = takeover.build(sc, sh, start="", own=[], name="Renamed", game_id="mine")
    g = t.entry
    assert (g.id, g.name, g.args, g.own_files) == ("mine", "Renamed", "", [])
    assert 'MO2 window' in takeover.dry_run_lines(t)[0]
    own = str(folder / "profiles/Default/../Default/gameprefs.ini")
    t = takeover.build(sc, sh, own=[own, own])
    assert t.entry.own_files == ["~/mods/ExampleList/profiles/Default/gameprefs.ini"]


def test_start_dir_rules(fake_host, tmp_path):
    sc = _sandbox(tmp_path)
    data = fake_host.real / "Games/Data"
    data.mkdir(parents=True)
    g = takeover.build(sc, _shortcut(fake_host, StartDir=f'"{fake_host.home}/Games/Data"')).entry
    assert g.workdir == "~/Games/Data"
    assert g.mounts == ["~/mods/ExampleList:rw", "~/Games/Data:rw"]

    # a subfolder of the exe folder is already shared
    (fake_host.real / "mods/ExampleList/bin").mkdir()
    sub = f'"{fake_host.home}/mods/ExampleList/bin"'
    g = takeover.build(sc, _shortcut(fake_host, StartDir=sub)).entry
    assert g.workdir == "~/mods/ExampleList/bin"
    assert g.mounts == ["~/mods/ExampleList:rw"]

    # a missing start folder: neither workdir nor mount
    t = takeover.build(sc, _shortcut(fake_host, StartDir=f'"{fake_host.home}/Gone"'))
    assert t.entry.workdir == "" and t.entry.mounts == ["~/mods/ExampleList:rw"]
    assert t.notes == ["start folder ~/Gone does not exist, not taken over"]

    # the bare home or a folder above it: neither workdir nor mount (C7)
    for start, shown in ((fake_host.home, "~"),
                         (fake_host.real.parent, str(fake_host.real.parent))):
        t = takeover.build(sc, _shortcut(fake_host, StartDir=f'"{start}"'))
        g = t.entry
        assert g.workdir == "" and g.mounts == ["~/mods/ExampleList:rw"]
        note = f"start folder {shown} is the home or a folder above it, not taken over"
        assert t.notes == [note]
        home = games.host_home()
        assert not any(home.is_relative_to(r.path) for r in games.game_mount_rows(g))

    # STEAM_COMPAT_MOUNTS folders are shared writable
    lib = fake_host.real / "Library/A"
    lib.mkdir(parents=True)
    g = takeover.build(sc, _shortcut(
        fake_host,
        LaunchOptions=f"STEAM_COMPAT_MOUNTS={fake_host.home}/Library/A %command%")).entry
    assert g.mounts == ["~/mods/ExampleList:rw", "~/Library/A:rw"]
    assert g.env == {}


def test_refusals(fake_host, tmp_path):
    sc = _sandbox(tmp_path)
    (fake_host.steam / f"steamapps/compatdata/{APPID}/pfx").rmdir()
    t = takeover.build(sc, _shortcut(fake_host))
    assert (t.state, t.entry) == ("no_prefix", None)
    assert "never started on the desktop" in takeover.dry_run_lines(t)[0]
    (fake_host.steam / f"steamapps/compatdata/{APPID}/pfx").mkdir()

    _set_tool(fake_host, "Missing-Tool")
    t = takeover.build(sc, _shortcut(fake_host))
    assert (t.state, t.entry) == ("tool_missing", None)
    assert "Missing-Tool" in t.notes[0]

    _set_tool(fake_host, "GE-Proton-Example")
    sc.games.append(GameEntry(id="some-game", name="Some Game",
                              target="/g/x.exe", desktop_appid=APPID))
    t = takeover.build(sc, _shortcut(fake_host))
    assert (t.state, t.entry) == ("taken", None)
    assert "some-game" in t.notes[0]
    # refilling the entry that holds the shortcut is no second takeover
    assert takeover.build(sc, _shortcut(fake_host), game_id="some-game").state == "ready"


def test_unmountable_paths_refused(fake_host, tmp_path):
    """Entries that would validate and then stop the session start."""
    sc = _sandbox(tmp_path)
    home = fake_host.home
    t = takeover.build(sc, _shortcut(fake_host, Exe=f'"{home}/game.exe"',
                                     StartDir=f'"{home}"'))
    assert (t.state, t.entry) == ("bad_path", None)
    assert t.notes[0] == ("game folder ~ is the home or a folder above it, "
                          "the session cannot mount it")
    t = takeover.build(sc, _shortcut(fake_host, Exe='"/usr/games/x.exe"'))
    assert t.state == "bad_path" and "system path" in t.notes[0]

    _exe(fake_host, "Games/Title: Sub/game.exe")
    t = takeover.build(sc, _shortcut(fake_host,
                                     Exe=f'"{home}/Games/Title: Sub/game.exe"',
                                     StartDir=f'"{home}/Games/Title: Sub"'))
    assert (t.state, t.entry) == ("bad_path", None)
    assert t.notes[0] == ("~/Games/Title: Sub contains ':', which a podman "
                          "mount cannot carry")
    (fake_host.real / "Games/A:B").mkdir()
    t = takeover.build(sc, _shortcut(fake_host, StartDir=f'"{home}/Games/A:B"'))
    assert t.state == "bad_path" and "~/Games/A:B contains ':'" in t.notes[0]
    assert "Not possible: ~/Games/A:B" in takeover.dry_run_lines(t)[0]


def test_mo2_keeps_desktop_arguments(fake_host, tmp_path):
    _modlist(fake_host)
    sc = _sandbox(tmp_path)
    t = takeover.build(sc, _shortcut(
        fake_host, LaunchOptions='-p "Other Profile" "moshortcut://:Play Game"'))
    assert t.entry.args == "-p 'Other Profile' \"moshortcut://:Play Game\""
    assert t.notes == []
    assert "MO2 arguments" in takeover.dry_run_lines(t)[0]
    # a chosen start swaps only the moshortcut word, the window drops it
    t = takeover.build(sc, _shortcut(
        fake_host, LaunchOptions='-p Other "moshortcut://Inst:Play Game" -x'),
        start="Example SE")
    assert t.entry.args == '-p Other "moshortcut://Inst:Example SE" -x'
    sh = _shortcut(fake_host, LaunchOptions='-p Other "moshortcut://:Play Game"')
    assert takeover.build(sc, sh, start="").entry.args == "-p Other"
    # the desktop's title is gone from the INI: the fallback is named
    t = takeover.build(sc, _shortcut(
        fake_host, LaunchOptions='-p Other "moshortcut://:Old Start"'))
    assert t.start == "Example SE"
    assert t.entry.args == '-p Other "moshortcut://:Example SE"'
    assert t.notes == [('desktop start "Old Start" is not listed in '
                       'ModOrganizer.ini, starts "Example SE"')]


def test_own_suggestion_follows_desktop_profile(fake_host, tmp_path):
    """MO2 runs the -p profile, not the INI's selected one."""
    folder = _modlist(fake_host)
    other = folder / "profiles/Other Profile"
    other.mkdir()
    (other / "settings.ini").write_text("[General]\nLocalSettings=true\n")
    (other / "gameprefs.ini").write_text("")
    sc = _sandbox(tmp_path)
    t = takeover.build(sc, _shortcut(
        fake_host, LaunchOptions='-p "Other Profile" "moshortcut://:Play Game"'))
    assert t.entry.own_files == [
        "~/mods/ExampleList/profiles/Other Profile/gameprefs.ini"]
    assert t.mo2.profile == "Other Profile"
    # without -p the INI's selection holds
    t = takeover.build(sc, _shortcut(fake_host))
    assert t.entry.own_files == ["~/mods/ExampleList/profiles/Default/gameprefs.ini"]
    # a -p profile without a folder suggests nothing
    t = takeover.build(sc, _shortcut(fake_host, LaunchOptions="-p Gone"))
    assert t.entry.own_files == [] and t.entry.args.startswith("-p Gone ")


def test_library_rw_rule(fake_host, tmp_path):
    _set_tool(fake_host, "proton_experimental")
    sh = _shortcut(fake_host)
    t = takeover.build(_sandbox(tmp_path), sh)
    assert t.needs_library_rw and t.entry is not None and t.state == "ready"
    assert any("library_rw" in n for n in t.notes)
    assert not takeover.build(_sandbox(tmp_path, library_rw=True), sh).needs_library_rw
    _set_tool(fake_host, "GE-Proton-Example")
    assert not takeover.build(_sandbox(tmp_path), _shortcut(fake_host)).needs_library_rw


def test_entry_library_rw_rule(fake_host, tmp_path):
    """A taken-over entry copied into another sandbox follows the same rule
    as the takeover: Steam's own Proton needs library_rw there."""
    _set_tool(fake_host, "proton_experimental")
    g = takeover.build(_sandbox(tmp_path, library_rw=True), _shortcut(fake_host)).entry
    assert takeover.entry_needs_library_rw(_sandbox(tmp_path), g)
    assert not takeover.entry_needs_library_rw(_sandbox(tmp_path, library_rw=True), g)
    assert not takeover.entry_needs_library_rw(
        _sandbox(tmp_path), replace(g, compat_tool="GE-Proton-Example"))
    assert not takeover.entry_needs_library_rw(
        _sandbox(tmp_path), replace(g, shared_prefix=""))


def test_wrappers_named(fake_host, tmp_path):
    _exe(fake_host, "Games/Some Game/game.exe")
    sh = _shortcut(fake_host, Exe=f'"{fake_host.home}/Games/Some Game/game.exe"',
                   StartDir=f'"{fake_host.home}/Games/Some Game/"',
                   LaunchOptions="DXVK_ASYNC=1 mangohud %command% -fullscreen")
    t = takeover.build(_sandbox(tmp_path), sh)
    g = t.entry
    assert t.not_taken == ["mangohud"]
    assert g.env == {"DXVK_ASYNC": "1"} and g.args == "-fullscreen"
    assert t.mo2 is None and t.start == "" and g.own_files == []
    lines = takeover.dry_run_lines(t)
    assert "Not taken over: mangohud (wrapper before %command%)" in lines
    assert "environment" in lines[0] and "launch options" in lines[0]


def test_round_trip_through_toml(fake_host, tmp_path):
    _modlist(fake_host)
    sc = _sandbox(tmp_path)
    g = takeover.build(sc, _shortcut(fake_host)).entry
    sc.games.append(g)
    path = tmp_path / "config.toml"
    AppConfig(sessions=[sc]).save(path)
    assert AppConfig.load(path).sessions[0].games == [g]


def test_validate_rejects_duplicate_own_files(fake_host, tmp_path):
    """Two binds on one destination make podman refuse the whole session."""
    _modlist(fake_host)
    sh = _shortcut(fake_host)
    sc = _sandbox(tmp_path)
    g = takeover.build(sc, sh).entry
    ini = g.own_files[0]
    g.own_files = [ini, ini.replace("/Default/", "/Default/./")]
    sc.games.append(g)
    with pytest.raises(ValueError, match="listed twice"):
        sc.validate_games()
    g.own_files = [ini]
    sc.games.append(replace(g, id="other", desktop_appid=0))
    with pytest.raises(ValueError, match="also kept by"):
        sc.validate_games()


# -- scan matching ------------------------------------------------------------


def _host_shortcut(appid: int, exe: Path, start: Path | None = None) -> HostShortcut:
    return HostShortcut(appid=appid, name=f"Game {appid}", exe=exe,
                        start_dir=start, launch_options="", icon="",
                        tool="GE-Proton-Example", tool_ok=True, prefix=None)


def test_match_scan_by_exe_or_start_dir(fake_host):
    real = fake_host.real
    sugg = [gamescan.Suggestion(folder=fake_host.home / "Games/A", name="A"),
            gamescan.Suggestion(folder=real / "Games/B", name="B"),
            gamescan.Suggestion(folder=real / "Games/C", name="C")]
    for s in sugg:
        (real / "Games" / s.name).mkdir(parents=True)
    by_start = _host_shortcut(1, real / "Launchers/b.exe", real / "Games/B/data")
    by_exe = _host_shortcut(2, real / "Games/A/bin/a.exe", real / "Games/A")
    start_only = _host_shortcut(3, real / "Other/x.exe", real / "Games/A")
    elsewhere = _host_shortcut(4, real / "Other/y.exe", real / "Other")
    matched = takeover.match_scan(sugg, [start_only, by_start, elsewhere, by_exe])
    # the /home spelling of A resolves to the shortcut's spelling
    assert matched == {0: by_exe, 1: by_start}


def test_order_for(fake_host):
    real = fake_host.real
    exact = _host_shortcut(1, real / "mods/ExampleList/ModOrganizer.exe")
    near = _host_shortcut(2, real / "mods/ExampleList/tools/t.exe")
    by_dir = _host_shortcut(3, real / "Other/o.exe", real / "mods/ExampleList")
    other = _host_shortcut(4, real / "Other/p.exe")
    order = takeover.order_for([other, by_dir, near, exact],
                               "~/mods/ExampleList/ModOrganizer.exe")
    assert order == [exact, near, by_dir, other]
    assert takeover.order_for([other, exact], "") == [other, exact]


def test_in_folder_ranks(fake_host):
    real = fake_host.real
    sh = _host_shortcut(1, real / "Games/A/a.exe", real / "Games/A/data")
    assert takeover.in_folder(sh, real / "Games/A") == 2
    assert takeover.in_folder(sh, real / "Games/A/data") == 1
    assert takeover.in_folder(sh, real / "Games/B") == 0


# -- editor start choice --------------------------------------------------------


def test_editor_start_swap():
    """The editor's "Starts" choice reads and swaps only the moshortcut word;
    the desktop's other MO2 arguments and the instance stay."""
    args = '-p Other "moshortcut://Inst:Play Game" -x'
    assert takeover.mo2_start(args) == "Play Game"
    assert takeover.mo2_start("-p Other") == ""
    assert takeover.mo2_start('"moshortcut://:unclosed') == ""
    assert (takeover.with_mo2_start(args, "Example SE")
            == '-p Other "moshortcut://Inst:Example SE" -x')
    assert takeover.with_mo2_start(args, "") == "-p Other -x"
    assert (takeover.with_mo2_start("-p 'Other Profile'", "Play Game")
            == "-p 'Other Profile' \"moshortcut://:Play Game\"")
    assert takeover.with_mo2_start("", "") == ""
    # unreadable arguments are left as they are
    assert takeover.with_mo2_start('"unclosed', "Play Game") == '"unclosed'
