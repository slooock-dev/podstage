"""CLI command structure (sandbox owns the profile lifecycle, session the
running stream), and the takeover and own-copy commands on a fake host."""

import argparse

import pytest
import test_hostshortcuts
from test_hostshortcuts import APPID, Host, _config_vdf, _exe, _record, _write

from podstage import cli, config
from podstage.config import AppConfig, GameEntry, SessionConfig
from podstage.core import games, hostshortcuts

fake_host = test_hostshortcuts.fake_host   # the fixture, under its name


def test_sandbox_owns_the_profile_verbs():
    p = cli.build_parser()
    assert p.parse_args(["sandbox", "list"]).func is cli.cmd_sandbox_list
    assert p.parse_args(["sandbox", "add", "x"]).func is cli.cmd_sandbox_add
    assert p.parse_args(["sandbox", "remove", "x"]).func is cli.cmd_sandbox_remove
    assert p.parse_args(["sandbox", "setup", "x"]).func is cli.cmd_sandbox_setup
    assert p.parse_args(["sandbox", "login", "x"]).func is cli.cmd_sandbox_login
    assert (p.parse_args(["sandbox", "clear-overlay", "x"]).func
            is cli.cmd_sandbox_clear_overlay)


def test_session_owns_the_stream_verbs():
    p = cli.build_parser()
    assert p.parse_args(["session", "start", "x"]).func is cli.cmd_session_start
    assert p.parse_args(["session", "stop", "x"]).func is cli.cmd_session_stop
    assert p.parse_args(["session", "status", "x"]).func is cli.cmd_session_status
    assert (p.parse_args(["session", "pair", "x", "1234"]).func
            is cli.cmd_session_pair)
    # Acts on the one running container, so it takes no profile name.
    gr = p.parse_args(["session", "gamepad-reconnect"])
    assert gr.func is cli.cmd_session_gamepad_reconnect
    assert gr.hold_ms == 3000


def test_moved_flags_travel_with_their_verbs():
    p = cli.build_parser()
    a = p.parse_args(["sandbox", "add", "x", "--backend", "moonshine",
                      "--fixed-resolution", "--mount", "/opt/g:rw",
                      "--library-rw"])
    assert (a.backend, a.fixed_resolution, a.mount) == ("moonshine", True, ["/opt/g:rw"])
    assert a.library_rw is True
    assert p.parse_args(["sandbox", "add", "x"]).library_rw is False
    s = p.parse_args(["session", "start", "x", "--mode", "probe"])
    assert s.mode == "probe"


@pytest.mark.parametrize("argv", [
    ["session", "list"],
    ["session", "add", "x"],
    ["session", "remove", "x"],
    ["session", "setup", "x"],
    ["session", "login", "x"],
    ["session", "clear-overlay", "x"],
    ["sandbox", "start", "x"],
    ["sandbox", "stop", "x"],
    ["sandbox", "status", "x"],
    ["sandbox", "pair", "x", "1234"],
])
def test_moved_verbs_fail_hard(argv, capsys):
    with pytest.raises(SystemExit) as e:
        cli.build_parser().parse_args(argv)
    assert e.value.code == 2
    assert "invalid choice" in capsys.readouterr().err


def test_top_level_help_names_both_subcommands():
    help_text = cli.build_parser().format_help()
    assert "manage sandboxes (isolated Steam profiles)" in help_text
    assert "manage the running streaming session" in help_text


@pytest.mark.parametrize("argv", [["sandbox"], ["session"]])
def test_bare_subcommand_requires_an_action(argv, capsys):
    with pytest.raises(SystemExit) as e:
        cli.build_parser().parse_args(argv)
    assert e.value.code == 2
    assert "required: action" in capsys.readouterr().err


def test_runtime_owns_prune_images():
    p = cli.build_parser()
    assert (p.parse_args(["runtime", "prune-images"]).func
            is cli.cmd_runtime_prune_images)


def test_prune_images_refuses_while_a_session_runs(monkeypatch, capsys):
    """`podman image rm -f` stops containers using the image. Rebuilding
    during a session leaves that session's image untagged and labelled, so an
    unguarded prune would kill the live stream."""
    from podstage.core import runtime as rt

    monkeypatch.setattr(cli.runtime, "status",
                        lambda: rt.RuntimeStatus(running=True, client="deck"))
    called = []
    monkeypatch.setattr(cli.runtime, "prune_stale_images",
                        lambda: called.append(1))

    rc = cli.cmd_runtime_prune_images(argparse.Namespace())

    assert rc == 1
    assert called == []
    assert "session is running" in capsys.readouterr().err


def test_prune_images_runs_when_idle(monkeypatch, capsys):
    from podstage.core import runtime as rt

    monkeypatch.setattr(cli.runtime, "status",
                        lambda: rt.RuntimeStatus(running=False, client=None))
    monkeypatch.setattr(cli.runtime, "prune_stale_images", lambda: (2, 7662782561))

    assert cli.cmd_runtime_prune_images(argparse.Namespace()) == 0
    out = capsys.readouterr().out
    assert "2" in out and "7.7 GB" in out


def test_a_busy_lock_is_one_line_not_a_traceback(monkeypatch, capsys):
    def busy(_args):
        raise cli.locks.LockBusy("config.toml is locked by another process")
    monkeypatch.setattr(cli.config, "pin_sessions_home_root", lambda: None)
    monkeypatch.setattr(cli, "cmd_runtime_prune_images", busy)

    assert cli.main(["runtime", "prune-images"]) == 1
    assert capsys.readouterr().err == (
        "podstage: config.toml is locked by another process; try again in a moment\n")


def test_setup_applied_records_the_ufw_fixes(monkeypatch, tmp_path):
    """The CLI never elevates, so `--applied` is the user saying the printed
    commands ran; without it a root-only ufw rule file warns forever."""
    from podstage import config
    from podstage.core import doctor, udev

    monkeypatch.setattr(config, "CONFIG_FILE", tmp_path / "config.toml")

    mdns = doctor.CheckResult("mdns firewall", doctor.Status.WARN, "blocked",
                              fix="sudo ufw allow 5353/udp")
    stream = doctor.CheckResult("stream firewall", doctor.Status.WARN, "closed",
                                fix="sudo ufw allow 47989/tcp")
    monkeypatch.setattr(cli.doctor, "run_all", lambda: [mdns, stream])
    monkeypatch.setattr(udev, "stage", lambda: {"static": "a", "owner": "b", "modules": "c"})

    assert cli.cmd_setup(argparse.Namespace(applied=True)) == 0

    state = doctor._ufw_fix_state()
    assert state["mdns firewall"] is True
    # recorded with the ports podstage opened, not the single one it printed
    assert "47989/tcp" in state["stream firewall"]


def test_uninstall_prints_the_root_steps_and_never_elevates(monkeypatch, capsys):
    """The CLI has no root runner: the removal is user-level only and the
    root steps come out as sudo lines."""
    from podstage.core import elevate, teardown

    udev_art = teardown.Artifact("udev", "udev rules", True, "rules", root=True)
    monkeypatch.setattr(teardown, "inventory", lambda: [
        udev_art, teardown.Artifact("ports", "ports", False, root=True),
        teardown.Artifact("mdns", "mdns", False, root=True, shared=True),
        teardown.Artifact("cdi", "cdi", False, root=True, shared=True)])
    monkeypatch.setattr(teardown, "_firewall_kind", lambda: None)
    monkeypatch.setattr(teardown, "leftovers", lambda include_shared=False: [])
    monkeypatch.setattr(elevate, "run_root", lambda *a, **kw: pytest.fail("elevated"))
    removed = []
    monkeypatch.setattr(teardown, "remove_user_artifacts",
                        lambda keep_sandboxes=False, *, root_ok=True:
                        removed.append((keep_sandboxes, root_ok)) or [("image", "removed")])

    args = argparse.Namespace(all=False, dry_run=False, yes=True, keep_sandboxes=True)
    assert cli.cmd_uninstall(args) == 0
    assert removed == [(True, False)]
    out = capsys.readouterr().out
    assert "image: removed" in out and "\n  sudo rm -f " in out


def test_session_start_force_help_names_left_out_games(capsys):
    with pytest.raises(SystemExit):
        cli.build_parser().parse_args(["session", "start", "x", "--help"])
    help_text = " ".join(capsys.readouterr().out.split())
    assert "taken-over games are left out" in help_text


# -- game takeover / own (fake host under tmp_path) ----------------------------

MO2_INI = (
    "[General]\nselected_profile=@ByteArray(Default)\n"
    "[customExecutables]\nsize=1\n"
    "1\\title=Play Game\n1\\binary=Z:\\\\games\\\\Some Game\\\\game.exe\n")


INI = "~/mods/ExampleList/profiles/Default/gameprefs.ini"
PREFIX = f"~/.local/share/Steam/steamapps/compatdata/{APPID}"
LIBRARY_RW = ("official Proton in an overlay sandbox: pass --library-rw to "
              "switch the sandbox to library_rw")


def _modlist(host: Host) -> None:
    folder = host.real / "mods/ExampleList"
    (folder / "ModOrganizer.ini").write_text(MO2_INI)
    profile = folder / "profiles/Default"
    profile.mkdir(parents=True)
    (profile / "settings.ini").write_text("[General]\nLocalSettings=true\n")
    (profile / "gameprefs.ini").write_text("desktop")


def _set_tool(host: Host, tool: str) -> None:
    (host.steam / "config/config.vdf").write_text(
        _config_vdf({"0": "proton_experimental", str(APPID): tool}))


def _cli(host: Host, tmp_path, monkeypatch, *names: str, **kw):
    """Config with tmp-home sandboxes; the host Steam lookup finds the fake
    host (patched through the module the reader calls at run time)."""
    path = tmp_path / "config.toml"
    monkeypatch.setattr(config, "CONFIG_FILE", path)
    monkeypatch.setattr(hostshortcuts.steam, "find_steam_root", lambda: host.steam)
    AppConfig(sessions=[SessionConfig(name=n, home=str(tmp_path / "sandboxes" / n), **kw)
                        for n in names or ("deck",)]).save(path)
    config.pin_sessions_home_root()   # cli.main does it; "unchanged" checks follow

    def run(*argv):
        return cli.main(["game", *argv])

    def sandbox(name="deck"):
        return AppConfig.load(path).get(name)

    return path, run, sandbox


def test_cli_takeover_list(fake_host, tmp_path, monkeypatch, capsys):
    _exe(fake_host, "Games/Old/old.exe")
    _write(fake_host, _record(fake_host),
           _record(fake_host, appid=APPID + 1, AppName="Old Game",
                   Exe=f'"{fake_host.home}/Games/Old/old.exe"'),
           _record(fake_host, appid=APPID + 2, Exe='"/usr/bin/lutris"'))
    _, run, _ = _cli(fake_host, tmp_path, monkeypatch)
    assert run("takeover", "deck") == 0
    out = capsys.readouterr().out.splitlines()
    first = next(line for line in out if "Example Modlist" in line)
    assert first.split()[0] == "1"
    assert "~/mods/ExampleList/ModOrganizer.exe" in first
    assert "GE-Proton-Example" in first and first.endswith("ready")
    second = next(line for line in out if "Old Game" in line)
    assert second.split()[0] == "2"
    assert second.endswith("never started on the desktop, it has no prefix yet")
    assert "1 other shortcut is not a Windows game." in out

    monkeypatch.setattr(hostshortcuts.steam, "find_steam_root", lambda: None)
    assert run("takeover", "deck") == 1
    assert "host Steam not found" in capsys.readouterr().err


def test_cli_takeover_dry_run_prints_toml_and_lines(fake_host, tmp_path,
                                                    monkeypatch, capsys):
    _modlist(fake_host)
    _write(fake_host, _record(fake_host, LaunchOptions='"moshortcut://:Play Game"'))
    path, run, sandbox = _cli(fake_host, tmp_path, monkeypatch)
    before = path.read_text()
    assert run("takeover", "deck", "1", "--dry-run") == 0
    out = capsys.readouterr().out
    assert "[[games]]" in out and 'id = "example-modlist"' in out
    assert f'shared_prefix = "{PREFIX}"' in out
    assert f"desktop_appid = {APPID}" in out
    assert ('Fills: name, compat tool, folder (write), shared prefix, desktop '
            'lock, direct start "Play Game", own copy gameprefs.ini') in out
    assert path.read_text() == before
    assert sandbox().games == []


def test_cli_takeover_adds_entry(fake_host, tmp_path, monkeypatch, capsys):
    _modlist(fake_host)
    _exe(fake_host, "Games/Some Game/game.exe")
    _write(fake_host, _record(fake_host),
           _record(fake_host, appid=APPID + 1, AppName="Some Game",
                   Exe=f'"{fake_host.home}/Games/Some Game/game.exe"',
                   StartDir=f'"{fake_host.home}/Games/Some Game/"'))
    (fake_host.steam / f"steamapps/compatdata/{APPID + 1}/pfx").mkdir(parents=True)
    (fake_host.steam / "config/config.vdf").write_text(_config_vdf(
        {str(APPID): "GE-Proton-Example", str(APPID + 1): "GE-Proton-Example"}))
    _, run, sandbox = _cli(fake_host, tmp_path, monkeypatch, "deck", "two")

    assert run("takeover", "deck", "1") == 0
    [g] = sandbox().games
    assert (g.id, g.desktop_appid, g.shared_prefix) == ("example-modlist", APPID, PREFIX)
    assert g.own_files == [INI] and g.args == '"moshortcut://:Play Game"'
    assert "Took over 'Example Modlist' into 'deck' as 'example-modlist'." in (
        capsys.readouterr().out)

    # by name, with every choice; the window start drops the MO2 word
    assert run("takeover", "two", "example MODLIST", "--name", "Renamed",
               "--id", "mine", "--start", "window", "--no-own") == 0
    [g] = sandbox("two").games
    assert (g.id, g.name, g.args, g.own_files) == ("mine", "Renamed", "", [])
    assert run("takeover", "two", str(APPID + 1), "--own",
               f"{fake_host.real}/Games/Some Game/./game.ini") == 0
    g = sandbox("two").game("some-game")
    assert g.own_files == ["~/Games/Some Game/game.ini"]
    capsys.readouterr()

    # by appid; taken over already
    assert run("takeover", "deck", str(APPID)) == 1
    assert "already taken over in this sandbox by 'example-modlist'" in (
        capsys.readouterr().err)
    assert run("takeover", "deck", "nope") == 1
    assert "no desktop shortcut 'nope'" in capsys.readouterr().err

    # --start on a shortcut without MO2 is named, not silently dropped
    assert run("takeover", "deck", "2", "--start", "Play Game", "--dry-run") == 0
    assert "--start ignored, Some Game does not start through MO2" in (
        capsys.readouterr().out)


def test_cli_takeover_refused_states(fake_host, tmp_path, monkeypatch, capsys):
    _write(fake_host, _record(fake_host))
    path, run, sandbox = _cli(fake_host, tmp_path, monkeypatch)
    before = path.read_text()
    pfx = fake_host.steam / f"steamapps/compatdata/{APPID}/pfx"
    pfx.rmdir()
    assert run("takeover", "deck", "1") == 1
    assert run("takeover", "deck", "1", "--dry-run") == 1
    err = capsys.readouterr().err
    assert err.count("Not possible: never started on the desktop, it has no "
                     "prefix yet") == 2
    pfx.mkdir()

    _set_tool(fake_host, "Missing-Tool")
    assert run("takeover", "deck", "1") == 1
    assert "compat tool Missing-Tool is not installed on the host" in capsys.readouterr().err
    _set_tool(fake_host, "GE-Proton-Example")

    _write(fake_host, _record(fake_host, Exe=f'"{fake_host.home}/game.exe"',
                              StartDir=f'"{fake_host.home}"'))
    assert run("takeover", "deck", "1") == 1
    assert "game folder ~ is the home or a folder above it" in capsys.readouterr().err
    assert path.read_text() == before and sandbox().games == []


def test_cli_takeover_library_rw_flag(fake_host, tmp_path, monkeypatch, capsys):
    _set_tool(fake_host, "proton_experimental")
    _write(fake_host, _record(fake_host))
    path, run, sandbox = _cli(fake_host, tmp_path, monkeypatch)
    before = path.read_text()
    assert run("takeover", "deck", "1") == 1
    assert LIBRARY_RW in capsys.readouterr().err
    assert path.read_text() == before

    assert run("takeover", "deck", "1", "--library-rw") == 0
    sc = sandbox()
    assert sc.library_rw is True and [g.id for g in sc.games] == ["example-modlist"]
    assert "Switched 'deck' to library_rw." in capsys.readouterr().out


def test_cli_copy_follows_library_rw_rule(fake_host, tmp_path, monkeypatch, capsys):
    """game copy of a taken-over game on Steam's own Proton into an overlay
    sandbox is refused like the takeover; into a library_rw one it copies."""
    _set_tool(fake_host, "proton_experimental")
    _write(fake_host, _record(fake_host))
    path, run, sandbox = _cli(fake_host, tmp_path, monkeypatch, "deck", "two")
    assert run("takeover", "deck", "1", "--library-rw") == 0
    capsys.readouterr()
    before = path.read_text()
    assert run("copy", "deck", "example-modlist", "two") == 1
    err = capsys.readouterr().err
    assert "not copied: 'example-modlist'" in err and "library_rw" in err
    assert path.read_text() == before and sandbox("two").games == []

    cfg = AppConfig.load(path)
    cfg.get("two").library_rw = True
    cfg.save(path)
    assert run("copy", "deck", "example-modlist", "two") == 0
    assert [g.desktop_appid for g in sandbox("two").games] == [APPID]


def test_cli_edit_shared_prefix_and_own(fake_host, tmp_path, monkeypatch, capsys):
    _modlist(fake_host)
    _, run, sandbox = _cli(fake_host, tmp_path, monkeypatch)
    assert run("add", "deck", "--name", "Some Game", "--target",
               "~/mods/ExampleList/ModOrganizer.exe",
               "--mount", "~/mods/ExampleList:rw") == 0
    assert run("edit", "deck", "some-game", "--shared-prefix", PREFIX,
               "--own", f"{fake_host.real}/mods/ExampleList/profiles/Default/gameprefs.ini") == 0
    g = sandbox().games[0]
    assert (g.shared_prefix, g.own_files) == (PREFIX, [INI])
    # another spelling of the same file is no second entry
    assert run("edit", "deck", "some-game", "--own",
               "~/mods/ExampleList/profiles/./Default/gameprefs.ini") == 0
    assert sandbox().games[0].own_files == [INI]
    # outside a live-shared folder: refused, nothing saved
    assert run("edit", "deck", "some-game", "--own", "~/elsewhere.ini") == 1
    assert sandbox().games[0].own_files == [INI]

    copy = games.ensure_own_copy("deck", g, fake_host.real / INI[2:])
    capsys.readouterr()
    assert run("edit", "deck", "some-game", "--unown", INI, "--no-shared-prefix") == 0
    g = sandbox().games[0]
    assert (g.shared_prefix, g.own_files) == ("", [])
    assert not copy.exists() and (fake_host.real / INI[2:]).read_text() == "desktop"
    out = capsys.readouterr().out
    assert f"Removed the own copy of {fake_host.real / INI[2:]}." in out
    assert "The sandbox then starts an empty prefix of its own." in out

    with pytest.raises(SystemExit) as e:
        run("edit", "deck", "some-game", "--shared-prefix", PREFIX, "--no-shared-prefix")
    assert e.value.code == 2


def test_cli_own_list_path_reset(fake_host, tmp_path, monkeypatch, capsys):
    _modlist(fake_host)
    desktop = fake_host.real / INI[2:]
    _, run, _ = _cli(fake_host, tmp_path, monkeypatch)
    assert run("add", "deck", "--name", "Some Game", "--target",
               "~/mods/ExampleList/ModOrganizer.exe",
               "--mount", "~/mods/ExampleList:rw") == 0
    assert run("add", "deck", "--name", "Plain", "--target", "/g/x.exe") == 0
    assert run("edit", "deck", "some-game", "--own", INI) == 0
    capsys.readouterr()

    assert run("own", "deck", "some-game") == 0
    assert f"  1: {INI}  [not copied yet]" in capsys.readouterr().out
    assert run("own", "deck", "some-game", "path", "1") == 0
    copy = config.own_copy_path("deck", "some-game", str(desktop))
    assert capsys.readouterr().out.strip() == str(copy)
    assert copy.read_text() == "desktop"
    copy.write_text("sandbox")
    assert run("own", "deck", "some-game", "path", "1") == 0   # never refreshed
    assert copy.read_text() == "sandbox"
    assert run("own", "deck", "some-game", "list") == 0
    assert "[copied " in capsys.readouterr().out

    assert run("own", "deck", "some-game", "reset", "1") == 0
    assert copy.read_text() == "desktop"
    assert "applies at the next session start" in capsys.readouterr().out

    assert run("own", "deck", "some-game", "reset", "2") == 1
    assert "no own file 2 in 'some-game'" in capsys.readouterr().err
    assert run("own", "deck", "plain") == 0
    assert "No own files in 'plain'." in capsys.readouterr().out

    copy.unlink()
    desktop.unlink()
    assert run("own", "deck", "some-game") == 0
    assert "[not copied yet, desktop file missing]" in capsys.readouterr().out
    desktop.mkdir()
    assert run("own", "deck", "some-game") == 0
    assert ("[not copied yet, a link or a folder on the desktop]"
            in capsys.readouterr().out)
    desktop.rmdir()
    assert run("own", "deck", "some-game", "path", "1") == 1
    assert "path failed" in capsys.readouterr().err


def test_cli_scan_never_walks_into_a_sandbox_home(fake_host, tmp_path, monkeypatch, capsys):
    _exe(fake_host, "Games/Example/game.exe")
    _exe(fake_host, "Games/SandboxHome/Inner/inner.exe")
    path, run, _ = _cli(fake_host, tmp_path, monkeypatch)
    c = AppConfig.load(path)
    c.sessions.append(SessionConfig(name="tv", home=str(fake_host.home / "Games/SandboxHome")))
    c.save(path)
    assert run("scan", str(fake_host.home / "Games")) == 0
    out = capsys.readouterr().out
    assert "game.exe" in out and "inner.exe" not in out


def test_cli_scan_marks_and_takes_over(fake_host, tmp_path, monkeypatch, capsys):
    _modlist(fake_host)
    _exe(fake_host, "mods/Other/game.exe")
    _, run, sandbox = _cli(fake_host, tmp_path, monkeypatch, "deck", "two", "three")
    mods = str(fake_host.real / "mods")
    _write(fake_host, _record(fake_host))

    assert run("scan", mods, "--sandbox", "deck") == 0
    out = capsys.readouterr().out
    assert out.count("desktop shortcut: take over") == 1
    block = out[out.index("ExampleList"):]
    assert "desktop shortcut: take over" in block[:block.index("Other")]

    assert run("scan", mods, "--sandbox", "deck", "--add", "1", "2") == 0
    by_name = {g.name: g for g in sandbox().games}
    assert by_name["Example Modlist"].shared_prefix == PREFIX
    assert by_name["Example Modlist"].desktop_appid == APPID
    assert not by_name["Other"].shared_prefix
    assert "took over 1: Example Modlist as 'example-modlist'" in capsys.readouterr().out

    # official Proton in an overlay sandbox: nothing added, pointed to --library-rw
    _set_tool(fake_host, "proton_experimental")
    assert run("scan", mods, "--sandbox", "two", "--add", "1") == 1
    assert sandbox("two").games == []
    err = capsys.readouterr().err
    assert ("skipped 1 (ExampleList): official Proton in an overlay sandbox; "
            f"take it over with: podstage game takeover two {APPID} --library-rw") in err

    # refused shortcut: the explicit pick is added as a plain entry
    (fake_host.steam / f"steamapps/compatdata/{APPID}/pfx").rmdir()
    assert run("scan", mods, "--sandbox", "three") == 0
    assert "desktop shortcut: never started on the desktop" in capsys.readouterr().out
    assert run("scan", mods, "--sandbox", "three", "--add", "1") == 0
    [g] = sandbox("three").games
    assert (g.shared_prefix, g.desktop_appid) == ("", 0)
    assert ("plain entry, desktop shortcut not taken over: never started on "
            "the desktop") in capsys.readouterr().out


def test_cli_list_marks_desktop(tmp_path, monkeypatch, capsys):
    path = tmp_path / "config.toml"
    monkeypatch.setattr(config, "CONFIG_FILE", path)
    taken = GameEntry(id="example-modlist", name="Example Modlist", target="/g/m.exe",
                      shared_prefix="/g/compatdata/3000000001", desktop_appid=APPID)
    plain = GameEntry(id="some-game", name="Some Game", target="/g/g.exe")
    AppConfig(sessions=[SessionConfig(name="deck", home=str(tmp_path / "deck"),
                                      games=[taken, plain])]).save(path)
    assert cli.main(["game", "list", "deck"]) == 0
    out = capsys.readouterr().out.splitlines()
    assert "Example Modlist (desktop)" in out[0]
    assert "(desktop)" not in out[1]


def test_cli_session_status_warnings(tmp_path, monkeypatch, capsys):
    from podstage.core import runtime
    sc = SessionConfig(name="deck", home=str(tmp_path / "deck"))
    monkeypatch.setattr(cli, "_load_or_seed_config", lambda: AppConfig(sessions=[sc]))
    seen: list = []

    def conflicts(s, *a, **kw):
        seen.append(s)
        return games.DesktopConflicts(True, ["Example Modlist"])

    monkeypatch.setattr(games, "desktop_conflicts", conflicts)
    monkeypatch.setattr(runtime, "status",
                        lambda: runtime.RuntimeStatus(running=True, client="deck"))
    assert cli.main(["session", "status", "deck"]) == 0
    assert capsys.readouterr().out.splitlines() == [
        "running",
        ("Desktop Steam is running with the same account. Desktop game "
         "starts fail until it is restarted after the session."),
        ("Example Modlist runs on the desktop and is available in this "
         "session. Quit one side now.")]
    # stopped: the desktop is not looked at
    seen.clear()
    monkeypatch.setattr(runtime, "status",
                        lambda: runtime.RuntimeStatus(running=False, client=None))
    assert cli.main(["session", "status", "deck"]) == 0
    assert capsys.readouterr().out.splitlines() == ["stopped"]
    assert seen == []


def test_desktop_autostart_tray(tmp_path, monkeypatch, capsys):
    from podstage.core import desktop
    launcher = tmp_path / "ui.sh"
    launcher.write_text("")
    monkeypatch.delenv("APPIMAGE", raising=False)
    monkeypatch.setattr(desktop.resources, "IS_CHECKOUT", True)
    monkeypatch.setattr(desktop.resources, "ROOT", tmp_path)
    monkeypatch.setattr(desktop, "ICON_SRC", tmp_path / "none.svg")
    assert cli.main(["desktop", "autostart", "tray"]) == 0
    assert desktop.AUTOSTART_FILE.read_text().count(" --tray\n") == 1
    capsys.readouterr()
    assert cli.main(["desktop"]) == 0
    assert "autostart  on (tray)" in capsys.readouterr().out
    assert cli.main(["desktop", "autostart"]) == 0
    assert capsys.readouterr().out.strip() == "tray"
    assert cli.main(["desktop", "autostart", "on"]) == 0
    capsys.readouterr()
    assert cli.main(["desktop", "autostart"]) == 0
    assert capsys.readouterr().out.strip() == "on"
    assert cli.main(["desktop", "autostart", "off"]) == 0
    capsys.readouterr()
    assert cli.main(["desktop", "autostart"]) == 0
    assert capsys.readouterr().out.strip() == "off"
    assert cli.main(["desktop", "menu", "tray"]) == 2


def test_setup_hints_tray_autostart_while_off(monkeypatch, capsys):
    from podstage.core import desktop
    plan = {"web": None, "checks": [], "staged": {"static": "a", "owner": "b",
            "modules": "c"}, "ufw_checks": [], "commands": []}
    monkeypatch.setattr(cli.setup, "setup_plan", lambda: plan)
    monkeypatch.setattr(cli, "_print_web_default", lambda _w: None)
    monkeypatch.setattr(cli, "_render_checks", lambda *_a: None)
    hint = "Start at login: podstage desktop autostart tray"
    for mode, shown in (("off", True), ("window", False), ("tray", False)):
        monkeypatch.setattr(desktop, "autostart_mode", lambda m=mode: m)
        assert cli.cmd_setup(argparse.Namespace(applied=False)) == 0
        assert (hint in capsys.readouterr().out) is shown


def test_desktop_refresh_calls_refresh_entries(monkeypatch, tmp_path, capsys):
    from podstage.core import desktop
    moved = tmp_path / "podstage.desktop"
    monkeypatch.setattr(desktop, "refresh_entries", lambda: [moved])
    assert cli.main(["desktop", "refresh"]) == 0
    assert str(moved) in capsys.readouterr().out


def test_setup_fix_all_prints_one_sudo_line(monkeypatch, capsys):
    from podstage.core import doctor, elevate
    monkeypatch.setattr(cli.setup, "setup_plan", lambda **_k: pytest.fail("plan"))
    monkeypatch.setattr(elevate, "run_root", lambda *_a: pytest.fail("elevated"))
    monkeypatch.setattr(doctor, "run_all", lambda: [
        doctor.CheckResult("cdi", doctor.Status.WARN, "x", fix="sudo modprobe cuse"),
        doctor.CheckResult("ntsync", doctor.Status.WARN, "x", fix="sudo modprobe ntsync")])
    assert cli.cmd_setup(argparse.Namespace(applied=False, fix_all=True)) == 0
    out = capsys.readouterr().out
    assert out.count("sudo sh -c") == 1
    assert "modprobe cuse" in out and "modprobe ntsync" in out


def test_web_requests_allow_deny(capsys):
    from podstage.web import auth
    p = cli.build_parser()
    assert p.parse_args(["web", "requests"]).func is cli.cmd_web_requests
    assert p.parse_args(["web", "allow", "x"]).func is cli.cmd_web_allow
    assert p.parse_args(["web", "deny", "x"]).func is cli.cmd_web_deny
    assert cli.main(["web", "requests"]) == 0
    assert "No device is asking for access." in capsys.readouterr().out
    req = auth.request_access("steamdeck", "192.0.2.20")
    assert cli.main(["web", "requests"]) == 0
    out = capsys.readouterr().out
    assert req["id"] in out and "192.0.2.20" in out and "steamdeck" in out
    assert str(req["check"]) in out and req["poll"] not in out
    assert cli.main(["web", "allow", req["id"]]) == 0
    assert cli.main(["web", "allow", req["id"]]) == 1
    assert auth.poll_access(req["id"], req["poll"])["state"] == "allowed"
    other = auth.request_access("notebook", "192.0.2.21")
    assert cli.main(["web", "deny", other["id"]]) == 0
    assert cli.main(["web", "deny", other["id"]]) == 1
    assert "No pending request" in capsys.readouterr().err
    assert auth.poll_access(other["id"], other["poll"]) == {"state": "denied"}


def test_web_allow_refused_while_access_requests_off(capsys):
    from podstage.web import auth
    cfg = AppConfig()
    cfg.web.access_requests = False
    cfg.save(config.CONFIG_FILE)
    req = auth.request_access("steamdeck", "192.0.2.20")
    capsys.readouterr()
    assert cli.main(["web", "allow", req["id"]]) == 1
    assert "access_requests" in capsys.readouterr().err
    assert auth.poll_access(req["id"], req["poll"])["state"] == "pending"
    assert cli.main(["web", "deny", req["id"]]) == 0
