import pytest

from podstage.config import AppConfig, SessionConfig
from podstage.core.session import Session

# Every start here passes the seat rule check unless a test removes the rule.
pytestmark = pytest.mark.usefixtures("seat_rule")


def test_options_forward_preview_interval_env():
    env = Session(SessionConfig(name="deck", preview_interval_s=25))._options().env
    assert env["PS_THUMBNAIL_INTERVAL"] == "25"
    assert "PS_THUMBNAIL" not in env


def test_options_disable_preview_when_zero():
    env = Session(SessionConfig(name="deck", preview_interval_s=0))._options().env
    assert env["PS_THUMBNAIL"] == "disabled"
    assert "PS_THUMBNAIL_INTERVAL" not in env


def test_options_forward_sunshine_extra_env():
    sc = SessionConfig(name="deck", sunshine_extra={"nvenc_preset": "4"})
    env = Session(sc)._options().env
    assert "nvenc_preset = 4" in env["PS_SUNSHINE_EXTRA"]


def test_options_forward_experimental_env():
    sc = SessionConfig(name="deck")
    on = AppConfig(experimental={"hdr": True}, mouse_keyboard=True)
    env = Session(sc, app_config=on)._options().env
    assert env["PS_HDR"] == "enabled"
    assert env["PS_MOUSE_INPUT"] == "enabled"
    off = Session(sc, app_config=AppConfig())._options().env
    assert "PS_MOUSE_INPUT" not in off and "PS_HDR" not in off


def test_start_requires_steam_login(monkeypatch):
    import pytest

    from podstage.core import sandbox

    s = Session(SessionConfig(name="deck"))
    monkeypatch.setattr(s, "is_bootstrapped", lambda: True)
    monkeypatch.setattr(sandbox, "steam_logged_in", lambda home: False)
    with pytest.raises(RuntimeError, match="no Steam login"):
        s.start()


def test_start_refuses_while_sandbox_steam_open(monkeypatch):
    import pytest

    from podstage.core import sandbox

    s = Session(SessionConfig(name="deck"))
    monkeypatch.setattr(s, "is_bootstrapped", lambda: True)
    monkeypatch.setattr(sandbox, "steam_logged_in", lambda home: True)
    monkeypatch.setattr(s, "sandbox_steam_running", lambda: True)
    with pytest.raises(RuntimeError, match="still open"):
        s.start()


def test_login_skips_gates_and_provisioning(tmp_path, monkeypatch):
    """The streamed login must start a completely fresh sandbox (no
    bootstrap, no Steam login) and must not provision into the empty HOME."""
    from podstage.core import runtime

    sc = SessionConfig(name="fresh", home=str(tmp_path / "fresh"))
    s = Session(sc)
    monkeypatch.setattr(s, "sandbox_steam_running", lambda: False)
    monkeypatch.setattr(s, "close_host_steam", lambda timeout=20: None)
    captured = {}

    def fake_start(opts):
        captured["opts"] = opts
        return runtime.RuntimeStatus(running=True)

    monkeypatch.setattr(runtime, "start", fake_start)
    st = s.login()
    assert st.running
    opts = captured["opts"]
    assert opts.provision is False and opts.login is True
    assert opts.mode == "pipeline"
    assert (tmp_path / "fresh").is_dir()   # HOME created for the volume mount


def test_login_refuses_while_sandbox_steam_open(tmp_path, monkeypatch):
    import pytest

    sc = SessionConfig(name="fresh", home=str(tmp_path / "fresh"))
    s = Session(sc)
    monkeypatch.setattr(s, "sandbox_steam_running", lambda: True)
    with pytest.raises(RuntimeError, match="still open"):
        s.login()


def test_close_sandbox_steam_without_binary(monkeypatch):
    import shutil

    s = Session(SessionConfig(name="deck"))
    monkeypatch.setattr(s, "sandbox_steam_running", lambda: False)
    assert s.close_sandbox_steam() is True  # nothing to close
    monkeypatch.setattr(s, "sandbox_steam_running", lambda: True)
    monkeypatch.setattr(shutil, "which", lambda name: None)
    assert s.close_sandbox_steam() is False  # cannot shut it down


def test_setup_refuses_while_session_running(monkeypatch):
    import pytest

    from podstage.core import runtime

    monkeypatch.setattr(runtime, "is_running", lambda: True)
    with pytest.raises(RuntimeError, match="streaming session is running"):
        Session(SessionConfig(name="deck")).setup()


def test_options_forward_dynamic_resolution():
    on = Session(SessionConfig(name="deck"))._options().env
    assert on["PS_DYNAMIC_RES"] == "enabled"
    off = Session(SessionConfig(name="deck", dynamic_resolution=False))._options().env
    assert off["PS_DYNAMIC_RES"] == "disabled"


def test_host_steam_running_ignores_container_steam(monkeypatch):
    from podstage.core import steam

    s = Session(SessionConfig(name="deck"))
    container = ("4242 /home/player/.local/share/Steam/ubuntu12_32/"
                 "steamwebhelper -nocrashdialog")
    desktop = "4243 /home/someone/.local/share/Steam/ubuntu12_32/steamwebhelper"
    own = f"4244 {s.home}/.local/share/Steam/ubuntu12_32/steamwebhelper"

    monkeypatch.setattr(steam, "pgrep_steam", lambda: container)
    assert s._host_steam_running() is False  # container Steam is not the desktop's

    monkeypatch.setattr(steam, "pgrep_steam",
                        lambda: f"{container}\n{desktop}")
    assert s._host_steam_running() is True

    monkeypatch.setattr(steam, "pgrep_steam", lambda: own)
    assert s._host_steam_running() is False
    assert s.sandbox_steam_running() is True


def test_options_forward_perf_metrics():
    sc = SessionConfig(name="deck")
    on = Session(sc, app_config=AppConfig())._options().env
    assert on["PS_PERF_METRICS"] == "enabled"
    off = Session(sc, app_config=AppConfig(perf_metrics=False))._options().env
    assert "PS_PERF_METRICS" not in off


def test_options_forward_guide_hold():
    sc = SessionConfig(name="deck")
    on = Session(sc, app_config=AppConfig())._options().env
    assert on["PS_GUIDE_HOLD_MS"] == "2000"
    # 0 must arrive as "0" (explicit off), not fall back to the default.
    off = Session(sc, app_config=AppConfig(guide_hold_ms=0))._options().env
    assert off["PS_GUIDE_HOLD_MS"] == "0"


# -- backend wiring ----------------------------------------------------------

def _moonshine(name="tv", **kw):
    return SessionConfig(name=name, backend="moonshine", **kw)


def test_options_carry_the_profiles_backend_and_base_port():
    opts = Session(_moonshine(sunshine_port_base=48989))._options()
    assert opts.backend == "moonshine"
    assert opts.stream_port == 48989
    assert opts.image_name == "podstage-moonshine:latest"


def test_moonshine_options_skip_the_sunshine_only_settings():
    """Setting these would be dead env; the honest gap is documented instead."""
    sc = _moonshine(sunshine_extra={"nvenc_preset": "4"})
    env = Session(sc, app_config=AppConfig(mouse_keyboard=True))._options().env
    for key in ("PS_SUNSHINE_EXTRA", "PS_MOUSE_INPUT"):
        assert key not in env, key
    # What it does need: the shared gamescope probe. The advertised name is
    # not here, runtime.container_env derives it for both backends.
    assert "PS_MOONSHINE_NAME" not in env
    assert env["PS_PERF_METRICS"] == "enabled"


def test_moonshine_options_carry_the_preview_settings():
    """Both backends run a preview loop into the same file, each capturing the
    way its compositor allows (moonshine: a nested-gamescope screenshot)."""
    env = Session(_moonshine(preview_interval_s=25))._options().env
    assert env["PS_THUMBNAIL_INTERVAL"] == "25"
    assert "PS_THUMBNAIL" not in env
    env = Session(_moonshine(preview_interval_s=0))._options().env
    assert env["PS_THUMBNAIL"] == "disabled"


def test_moonshine_options_carry_dynamic_resolution():
    """app.sh sizes the nested gamescope from MOONSHINE_CLIENT_*; without the
    opt-out it would stay pinned to the profile canvas."""
    assert Session(_moonshine())._options().env["PS_DYNAMIC_RES"] == "enabled"
    env = Session(_moonshine(dynamic_resolution=False))._options().env
    assert env["PS_DYNAMIC_RES"] == "disabled"


def test_ds5_experimental_does_not_leak_into_moonshine():
    """gamepad_ds5 configures sunshine's emulated pad; inputtino has its own
    gamepad model and would ignore the flag."""
    app = AppConfig(experimental={"gamepad_ds5": True, "hdr": True,
                                  "gamepad_reconnect": True})
    env = Session(_moonshine(), app_config=app)._options().env
    assert "PS_GAMEPAD_DS5" not in env
    # The input mirror rides on the sunshine device path (hidraw gap).
    assert "PS_GAMEPAD_RECONNECT" not in env
    assert env["PS_HDR"] == "enabled"          # HDR does carry over
    sun = Session(SessionConfig(name="deck"), app_config=app)._options().env
    assert sun["PS_GAMEPAD_DS5"] == "enabled"
    assert sun["PS_GAMEPAD_RECONNECT"] == "enabled"


def test_a_pinned_pad_wins_over_the_ds5_switch():
    """The pin and the switch both write a `gamepad` line into sunshine.conf,
    and sunshine silently reads one of them, so the explicit pin takes it."""
    app = AppConfig(experimental={"gamepad_ds5": True})
    for pad in ("ds4", "ds5", "x360"):
        sc = SessionConfig(name="deck", sunshine_extra={"gamepad": pad})
        env = Session(sc, app_config=app)._options().env
        assert "PS_GAMEPAD_DS5" not in env, pad
    # An unpinned profile keeps the switch doing its job.
    env = Session(SessionConfig(name="deck"), app_config=app)._options().env
    assert env["PS_GAMEPAD_DS5"] == "enabled"


def test_moonshine_rejects_the_sunshine_only_modes():
    import pytest

    s = Session(_moonshine())
    with pytest.raises(RuntimeError, match="only supports mode=pipeline"):
        s._options(mode="desktop")
    assert s._options(mode="pipeline").mode == "pipeline"


# -- moonshine's own settings ------------------------------------------------

def test_moonshine_settings_are_only_forwarded_when_set():
    """An untouched profile must keep moonshine's own defaults: the FEC
    default is not readable from the outside, so overwriting it blindly would
    silently change upstream behaviour."""
    env = Session(_moonshine())._options().env
    for key in ("PS_MOONSHINE_FEC", "PS_MOONSHINE_KB_LAYOUT",
                "PS_MOONSHINE_KB_VARIANT"):
        assert key not in env, key


def test_moonshine_settings_reach_the_container():
    sc = _moonshine(moonshine_fec_percent=30,
                    moonshine_keyboard_layout="de",
                    moonshine_keyboard_variant="nodeadkeys")
    env = Session(sc)._options().env
    assert env["PS_MOONSHINE_FEC"] == "30"
    assert env["PS_MOONSHINE_KB_LAYOUT"] == "de"
    assert env["PS_MOONSHINE_KB_VARIANT"] == "nodeadkeys"


def test_moonshine_disconnect_grace_reaches_the_container():
    """The timeout is always written: moonshine ends the session, Steam and
    the running game with it, once it runs out."""
    assert Session(_moonshine())._options().env["PS_MOONSHINE_TIMEOUT"] == "600"
    env = Session(_moonshine(moonshine_disconnect_grace_min=0))._options().env
    assert env["PS_MOONSHINE_TIMEOUT"] == "60"


def test_fec_zero_is_a_real_setting_not_an_unset_marker():
    """0 means "no FEC", which is a legitimate choice on a wired LAN; -1 is
    the sentinel for "leave moonshine's default alone"."""
    assert Session(_moonshine(moonshine_fec_percent=0))._options().env[
        "PS_MOONSHINE_FEC"] == "0"
    assert "PS_MOONSHINE_FEC" not in Session(
        _moonshine(moonshine_fec_percent=-1))._options().env


def test_keyboard_variant_needs_a_layout():
    """A variant without a layout is meaningless to XKB, so it is dropped
    rather than written into the config on its own."""
    env = Session(_moonshine(moonshine_keyboard_variant="nodeadkeys"))._options().env
    assert "PS_MOONSHINE_KB_VARIANT" not in env
    assert "PS_MOONSHINE_KB_LAYOUT" not in env


def test_moonshine_settings_never_leak_into_a_sunshine_session():
    sc = SessionConfig(name="deck", moonshine_fec_percent=30,
                       moonshine_keyboard_layout="de")
    env = Session(sc)._options().env
    assert not [k for k in env if k.startswith("PS_MOONSHINE_")]


def test_start_prunes_duplicate_pairing_records(tmp_path, monkeypatch):
    """sunshine refuses a certificate that appears in two paired records, so a
    sandbox carrying duplicates must be healed before the container starts."""
    from podstage.core import runtime, sandbox

    sc = SessionConfig(name="deck", home=str(tmp_path / "deck"))
    s = Session(sc)
    monkeypatch.setattr(s, "is_bootstrapped", lambda: True)
    monkeypatch.setattr(sandbox, "steam_logged_in", lambda home: True)
    monkeypatch.setattr(s, "sandbox_steam_running", lambda: False)
    monkeypatch.setattr(s, "close_host_steam", lambda timeout=20: None)
    monkeypatch.setattr(runtime, "start",
                        lambda opts: runtime.RuntimeStatus(running=True))
    seen: list = []
    monkeypatch.setattr(sandbox, "prune_duplicate_client_certs",
                        lambda home: seen.append(home) or [("deck", "u1")])
    assert s.start().running
    assert seen == [s.home]


def test_setup_launches_steam_isolated_from_the_host_xdg(tmp_path, monkeypatch):
    # Regression: the login button used to pass HOME only, so Steam kept
    # resolving its data dir from the host XDG_DATA_HOME, opened the desktop
    # client, and wrote loginusers.vdf into the desktop profile.
    import subprocess as sp

    from podstage.core import runtime
    from podstage.core import session as session_mod

    sc = SessionConfig(name="deck", home=str(tmp_path))
    s = Session(sc)
    monkeypatch.setattr(runtime, "is_running", lambda: False)
    monkeypatch.setattr(Session, "close_host_steam",
                        lambda self, timeout=20: None)
    monkeypatch.setenv("XDG_DATA_HOME", "/host/.local/share")
    seen: dict = {}

    def fake_run(cmd, env=None, **kwargs):
        seen["cmd"] = cmd
        seen["env"] = env
        return sp.CompletedProcess(cmd, 0)

    monkeypatch.setattr(session_mod.subprocess, "run", fake_run)
    s.setup()

    assert seen["cmd"] == ["steam"]
    assert seen["env"]["HOME"] == str(tmp_path)
    assert seen["env"]["XDG_DATA_HOME"] == str(tmp_path / ".local/share")
    assert seen["env"]["XDG_CONFIG_HOME"] == str(tmp_path / ".config")


def test_pinned_playstation_pad_requests_uhid():
    sc = SessionConfig(name="deck", sunshine_extra={"gamepad": "ds4"})
    assert Session(sc)._options().env["PS_NEEDS_UHID"] == "enabled"

    sc = SessionConfig(name="deck", sunshine_extra={"gamepad": "ds5"})
    assert Session(sc)._options().env["PS_NEEDS_UHID"] == "enabled"


def test_other_pads_do_not_request_uhid():
    for pad in ("auto", "x360", "xone", "switch"):
        sc = SessionConfig(name="deck", sunshine_extra={"gamepad": pad})
        assert "PS_NEEDS_UHID" not in Session(sc)._options().env, pad
    assert "PS_NEEDS_UHID" not in Session(SessionConfig(name="deck"))._options().env


def test_session_options_bind_saves(tmp_path, monkeypatch, capsys):
    from pathlib import Path

    from podstage import config
    from podstage.config import GameEntry, SavePair
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    (tmp_path / "SomeGame/saves").mkdir(parents=True)
    g = GameEntry(id="somegame", name="SomeGame", kind="native", target="/g/run",
                  saves=[SavePair("~/SomeGame/saves"),
                         SavePair("~/pfx/drive_c/users/someone/Saved Games/SomeGame")])
    opts = Session(SessionConfig(name="deck", games=[g]),
                   app_config=AppConfig())._options()
    root = str(config.SAVES_ROOT / "deck")
    assert opts.binds == [(f"{tmp_path}/SomeGame/saves", "/run/podstage-saves/somegame/0"),
                          (root, root)]
    assert opts.env["PS_SAVES_VAULT"] == root
    out = capsys.readouterr().out
    assert "somegame" in out and "Saved Games/SomeGame" in out
    plain = Session(SessionConfig(name="deck"), app_config=AppConfig())._options()
    assert plain.binds == [] and "PS_SAVES_VAULT" not in plain.env


def test_forced_start_leaves_out_saves_of_locked_games(tmp_path, monkeypatch, capsys):
    from pathlib import Path

    from podstage import config
    from podstage.config import GameEntry, SavePair
    from podstage.core import games, runtime
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    gs = [GameEntry(id=gid, name=gid, kind="native", target="/g/run",
                    host_lock=lock, saves=[SavePair(f"~/{gid}/saves")])
          for gid, lock in (("locked", "SomeGame"), ("free", ""))]
    for gid in ("locked", "free"):
        (tmp_path / gid / "saves").mkdir(parents=True)
    monkeypatch.setattr(games, "host_lock_hits", lambda gs, proc=None: [
        games.LockHit(g, 42, "SomeGame.exe") for g in gs if g.host_lock])
    s = Session(SessionConfig(name="deck", games=gs), app_config=AppConfig())
    monkeypatch.setattr(s, "is_bootstrapped", lambda: True)
    monkeypatch.setattr(s, "sandbox_steam_running", lambda: False)
    monkeypatch.setattr(s, "close_host_steam", lambda: None)
    monkeypatch.setattr("podstage.core.sandbox.steam_logged_in", lambda home: True)
    monkeypatch.setattr("podstage.core.sandbox.prune_duplicate_client_certs",
                        lambda home: [])
    seen = {}
    monkeypatch.setattr(runtime, "start", lambda opts: seen.setdefault("opts", opts))
    s.start(force=True)
    root = str(config.SAVES_ROOT / "deck")
    assert seen["opts"].binds == [(f"{tmp_path}/free/saves",
                                   "/run/podstage-saves/free/0"), (root, root)]
    out = capsys.readouterr().out
    assert "locked" in out and "desktop" in out


def test_host_lock_error_names_left_out():
    from podstage.config import GameEntry
    from podstage.core import games, session
    g = GameEntry(id="m", name="Example Modlist", kind="proton",
                  target="/x/ModOrganizer.exe", shared_prefix="/var/home/user/prefix")
    msg = str(session.HostLockError([games.LockHit(g, 42, "wine", "prefix")]))
    assert "Example Modlist: pid 42 uses the shared prefix" in msg
    assert "left out of the session" in msg
    plain = GameEntry(id="g", name="Some Game", target="/g.exe", host_lock="SomeGame")
    msg = str(session.HostLockError([games.LockHit(plain, 7, "SomeGame.exe")]))
    assert "matches 'SomeGame'" in msg and "left out" not in msg


def _saves_session(tmp_path, monkeypatch, run_result=(0, "")):
    """A running 'deck' session with two save-synced games; records the
    podman calls and the stop."""
    import os

    from podstage.config import GameEntry, SavePair
    from podstage.core import runtime
    gs = [GameEntry(id=gid, name=gid, kind="native", target="/g/run",
                    host_lock=lock, saves=[SavePair(str(tmp_path / gid), "/s")])
          for gid, lock in (("locked", "SomeGame"), ("free", ""))]
    calls: list = []
    monkeypatch.setattr(runtime, "status",
                        lambda: runtime.RuntimeStatus(True, client="deck"))

    def fake_run(cmd, timeout=15):
        calls.append(("run", cmd, timeout))
        if isinstance(run_result, Exception):
            raise run_result
        return run_result

    monkeypatch.setattr(runtime, "_run", fake_run)
    monkeypatch.setattr(runtime, "stop", lambda: calls.append(("stop",)) or True)
    user = f"{os.getuid()}:{os.getgid()}"
    return Session(SessionConfig(name="deck", games=gs)), calls, user


def test_stop_reconciles_and_skips_locked_games(tmp_path, monkeypatch):
    from podstage import config
    from podstage.core import games
    s, calls, user = _saves_session(tmp_path, monkeypatch)
    monkeypatch.setattr(games, "host_lock_hits", lambda gs, proc=None: [
        games.LockHit(g, 42, "SomeGame.exe") for g in gs if g.host_lock])
    assert s.stop() is True
    assert calls == [
        ("run", ["podman", "exec", "-u", user, "podstage-runtime", "python3",
                 games.ENGINE_PATH, "reconcile", str(config.SAVES_ROOT / "deck"),
                 "--final", "--skip", "locked"], 60),
        ("stop",),
    ]


def test_stop_continues_when_reconcile_fails(tmp_path, monkeypatch, capsys):
    from podstage.core import games
    monkeypatch.setattr(games, "host_lock_hits", lambda gs, proc=None: [])
    s, calls, _ = _saves_session(tmp_path, monkeypatch, run_result=(1, "boom"))
    assert s.stop() is True
    assert calls[-1] == ("stop",)
    assert "boom" in capsys.readouterr().out
    s, calls, _ = _saves_session(tmp_path, monkeypatch, run_result=OSError("gone"))
    assert s.stop() is True
    assert calls[-1] == ("stop",)
    assert "gone" in capsys.readouterr().out


def test_stop_of_a_replaced_session_ends_no_game(tmp_path, monkeypatch):
    """The stamp check comes before the final reconcile: a refused stop must
    not end the open games of the session that replaced the checked one."""
    import pytest

    from podstage.core import games, runtime
    monkeypatch.setattr(games, "host_lock_hits", lambda gs, proc=None: [])
    s, calls, _ = _saves_session(tmp_path, monkeypatch)
    monkeypatch.setattr(runtime, "load_state", lambda: {"client": "deck", "started": 200})
    with pytest.raises(runtime.SessionChanged):
        s.stop(started=100)
    assert calls == []


def test_stop_without_saves_runs_no_reconcile(monkeypatch):
    from podstage.core import runtime
    calls = []
    monkeypatch.setattr(runtime, "status",
                        lambda: runtime.RuntimeStatus(True, client="deck"))
    monkeypatch.setattr(runtime, "_run", lambda cmd, timeout=15: calls.append(cmd))
    monkeypatch.setattr(runtime, "stop", lambda: True)
    assert Session(SessionConfig(name="deck")).stop() is True
    assert calls == []


def _modlist_session(tmp_path):
    """A 'deck' sandbox with a taken-over modlist (autostart) and a plain
    game, every folder present under tmp_path."""
    from podstage.config import GameEntry
    mods = tmp_path / "mods/ExampleList"
    prefix = tmp_path / "compatdata/3000000001"
    (prefix / "pfx").mkdir(parents=True)
    mods.mkdir(parents=True)
    (tmp_path / "games/some").mkdir(parents=True)
    m = GameEntry(id="m", name="Example Modlist",
                  target=str(mods / "ModOrganizer.exe"), mounts=[f"{mods}:rw"],
                  shared_prefix=str(prefix), autostart=True)
    g = GameEntry(id="g", name="Some Game", target=str(tmp_path / "games/some/g.exe"))
    sc = SessionConfig(name="deck", home=str(tmp_path / "deck"), games=[m, g])
    return Session(sc, app_config=AppConfig()), m


def test_options_drop_left_out_games(tmp_path, capsys):
    from podstage.core import games
    s, m = _modlist_session(tmp_path)
    full = s._options()
    assert [g.id for g in full.games] == ["m", "g"]
    assert full.app == str(games.game_id64(m))
    assert f"{tmp_path}/compatdata/3000000001:rw" in full.extra_mounts
    capsys.readouterr()

    for opts in (s._options(locked=frozenset({"m"})),
                 s._options(leave_out=frozenset({"m"}))):
        assert [g.id for g in opts.games] == ["g"]
        assert opts.app == ""
        assert opts.extra_mounts == [f"{tmp_path}/games/some"]
    out = capsys.readouterr().out
    assert ("[podstage] Example Modlist: left out of this session, runs on "
            "the desktop") in out
    assert ("[podstage] Example Modlist: left out of this session, desktop "
            "Steam runs with the same account") in out


def test_options_pass_own_binds(tmp_path, capsys):
    from podstage import config
    s, m = _modlist_session(tmp_path)
    ini = tmp_path / "mods/ExampleList/profiles/Default/gameprefs.ini"
    gone = tmp_path / "mods/ExampleList/profiles/Default/gone.ini"
    m.own_files = [str(ini), str(gone)]
    ini.parent.mkdir(parents=True)
    ini.write_text("x")
    copy = config.own_copy_path("deck", m.id, str(ini))

    assert s._options(locked=frozenset({"m"})).binds == []  # left out
    assert not config.OWN_ROOT.exists()
    capsys.readouterr()

    assert s._options().binds == [(str(copy), str(ini))]
    assert copy.read_text() == "x"
    assert (f"[podstage] own copy of {gone} not applied, the file "
            "is gone on the desktop") in capsys.readouterr().out


def test_options_bind_home_root(tmp_path, linked_home, monkeypatch):
    import os
    from pathlib import Path

    from podstage.core import games, runtime
    sc = SessionConfig(name="deck", home=str(tmp_path / "deck"))
    opts = Session(sc, app_config=AppConfig())._options()
    assert opts.binds == [(str(runtime.HOME_ROOT), "/home")]
    assert os.readlink(runtime.HOME_ROOT / "user") == "/var/home/user"
    assert (runtime.HOME_ROOT / "player").is_dir()
    assert "PS_SAVES_VAULT" not in opts.env  # the volume is no save bind

    # Host user named like the sandbox user: no link, the session still starts.
    monkeypatch.setattr(runtime, "HOME_ROOT", tmp_path / "root-2")
    monkeypatch.setattr(Path, "home", lambda: Path("/home/player"))
    monkeypatch.setattr(games, "host_home", lambda: Path("/var/home/player"))
    assert Session(sc, app_config=AppConfig())._options().binds == []
    assert not runtime.HOME_ROOT.exists()


# -- desktop Steam with the same account ---------------------------------------

DESKTOP_STEAM = "4243 /home/user/.local/share/Steam/ubuntu12_32/steamwebhelper"
STEAMID = 76561197960265729  # account id 1


def _steam_login(steam, steamid=STEAMID):
    (steam / "config").mkdir(parents=True, exist_ok=True)
    (steam / "config/loginusers.vdf").write_text(
        f'"users"\n{{\n\t"{steamid}"\n\t{{\n\t\t"MostRecent"\t\t"1"\n\t}}\n}}\n')
    (steam / "userdata" / str(steamid & 0xFFFFFFFF)).mkdir(parents=True, exist_ok=True)


def _same_account(tmp_path, monkeypatch, close_desktop_steam=False, shared=True):
    """The modlist sandbox logged in with the account the desktop Steam
    runs (host root under tmp_path); records what runtime.start got."""
    from podstage.core import games, runtime, sandbox, steam
    s, m = _modlist_session(tmp_path)
    if not shared:
        s.cfg.games = [g for g in s.cfg.games if g is not m]
    s._app_config = AppConfig(close_desktop_steam=close_desktop_steam)
    _steam_login(s.home / ".local/share/Steam")
    _steam_login(tmp_path / "host-steam")
    monkeypatch.setattr(steam, "find_steam_root", lambda: tmp_path / "host-steam")
    monkeypatch.setattr(steam, "pgrep_steam", lambda: DESKTOP_STEAM)
    monkeypatch.setattr(games, "host_lock_hits", lambda gs, proc=None: [])
    monkeypatch.setattr(s, "is_bootstrapped", lambda: True)
    monkeypatch.setattr(sandbox, "steam_logged_in", lambda home: True)
    monkeypatch.setattr(s, "sandbox_steam_running", lambda: False)
    monkeypatch.setattr(s, "close_host_steam", lambda timeout=20: None)
    monkeypatch.setattr(sandbox, "prune_duplicate_client_certs", lambda home: [])
    seen: dict = {}
    monkeypatch.setattr(runtime, "start", lambda opts: seen.setdefault("opts", opts))
    return s, seen


WARNING = ("[podstage] Desktop Steam is running with the same account. Desktop "
           "game starts fail until it is restarted after the session.")


def test_start_refuses_same_account_with_shared_prefix(tmp_path, monkeypatch):
    import pytest

    from podstage.core import session
    s, seen = _same_account(tmp_path, monkeypatch)
    assert s.desktop_steam_conflict() is True
    with pytest.raises(session.DesktopSteamError,
                       match="desktop Steam runs with the same account; "
                             "taken-over games would fail on both sides "
                             r"\(close it, or --force to leave them out\)"):
        s.start()
    assert seen == {}


def test_login_refuses_same_account_with_shared_prefix(tmp_path, monkeypatch):
    """No force path: a repeat login would launch the stale taken-over
    shortcuts next to desktop Steam."""
    import pytest

    from podstage.core import session
    s, seen = _same_account(tmp_path, monkeypatch)
    with pytest.raises(session.DesktopSteamError,
                       match=r"taken-over games would fail on both sides "
                             r"\(close it first\)$"):
        s.login()
    assert seen == {}
    s, seen = _same_account(tmp_path / "plain", monkeypatch, shared=False)
    s.login()
    assert "opts" in seen


def test_start_forced_leaves_shared_out(tmp_path, monkeypatch, capsys):
    s, seen = _same_account(tmp_path, monkeypatch)
    s.start(force=True)
    assert [g.id for g in seen["opts"].games] == ["g"]
    out = capsys.readouterr().out
    assert ("[podstage] Example Modlist: left out of this session, desktop "
            "Steam runs with the same account") in out
    assert WARNING in out


def test_start_leave_out_apart_from_force(tmp_path, monkeypatch):
    """The actions force the checked host lock but leave the taken-over
    games out only on their own answer."""
    import pytest

    from podstage.core import session
    s, seen = _same_account(tmp_path, monkeypatch)
    with pytest.raises(session.DesktopSteamError):
        s.start(force=True, leave_out_taken_over=False)
    assert seen == {}
    s.start(leave_out_taken_over=True)
    assert [g.id for g in seen["opts"].games] == ["g"]


def test_start_without_shared_prefix_only_warns(tmp_path, monkeypatch, capsys):
    from podstage.core import steam
    s, seen = _same_account(tmp_path, monkeypatch, shared=False)
    assert s.desktop_steam_conflict() is False
    s.start()
    assert [g.id for g in seen.pop("opts").games] == ["g"]
    assert WARNING in capsys.readouterr().out
    # Another account on the desktop: nothing to warn about.
    _steam_login(tmp_path / "other", STEAMID + 1)
    monkeypatch.setattr(steam, "find_steam_root", lambda: tmp_path / "other")
    s.start()
    assert "opts" in seen
    assert WARNING not in capsys.readouterr().out


def test_conflict_closes_first_when_setting_on(tmp_path, monkeypatch):
    from podstage.core import steam
    s, _ = _same_account(tmp_path, monkeypatch, close_desktop_steam=True)
    closed: list = []

    def close(timeout=20):
        closed.append(timeout)
        monkeypatch.setattr(steam, "pgrep_steam", lambda: "")
        return True

    monkeypatch.setattr(s, "close_desktop_steam", close)
    # Asking only (GUI): start() would close it, so no conflict to show.
    assert s.desktop_steam_conflict(close=False) is False
    assert closed == []
    assert s.desktop_steam_conflict() is False
    assert closed == [20]
    # Closing failed: the conflict stands.
    monkeypatch.setattr(steam, "pgrep_steam", lambda: DESKTOP_STEAM)
    monkeypatch.setattr(s, "close_desktop_steam", lambda timeout=20: False)
    assert s.desktop_steam_conflict() is True


def test_start_refuses_when_close_fails_even_forced(tmp_path, monkeypatch):
    """Setting on, desktop Steam still up after the close: leaving the
    taken-over games out would be silent (the GUI asks nothing then)."""
    import pytest

    from podstage.core import session
    s, seen = _same_account(tmp_path, monkeypatch, close_desktop_steam=True)
    monkeypatch.setattr(s, "close_desktop_steam", lambda timeout=20: False)
    for force in (False, True):
        with pytest.raises(session.DesktopSteamError,
                           match=r"desktop Steam did not close; taken-over "
                                 r"games would fail on both sides \(close it "
                                 r"and start again\)$"):
            s.start(force=force)
    assert seen == {}


def test_close_host_steam_follows_the_setting(tmp_path, monkeypatch):
    s, _ = _modlist_session(tmp_path)
    calls: list = []
    monkeypatch.setattr(s, "close_desktop_steam",
                        lambda timeout=20: calls.append(timeout) or True)
    s._app_config = AppConfig(close_desktop_steam=False)
    s.close_host_steam()
    assert calls == []
    s._app_config = AppConfig()
    s.close_host_steam()
    assert calls == [20]


def test_desktop_warnings(tmp_path, monkeypatch):
    from podstage.core import games
    s, _ = _modlist_session(tmp_path)
    seen: list = []

    def conflicts(sc, *a, **kw):
        seen.append(sc)
        return games.DesktopConflicts(True, ["Example Modlist"])

    monkeypatch.setattr(games, "desktop_conflicts", conflicts)
    assert s.desktop_warnings() == [
        ("Desktop Steam is running with the same account. Desktop game starts "
         "fail until it is restarted after the session."),
        ("Example Modlist runs on the desktop and is available in this "
         "session. Quit one side now.")]
    assert seen == [s.cfg]
    monkeypatch.setattr(games, "desktop_conflicts",
                        lambda sc, *a, **kw: games.DesktopConflicts(False, []))
    assert s.desktop_warnings() == []


def test_refused_start_leaves_desktop_steam_alone(tmp_path, monkeypatch, seat_rule):
    """--force skips the host lock and desktop Steam refusals, never the seat
    rule: the cost would be the desktop receiving the client's keyboard. The
    check comes first, so a refused start or login closes nothing."""
    import pytest

    from podstage.core import runtime, sandbox

    def must_not_run(*a, **kw):
        raise AssertionError("side effect before the seat rule check")

    seat_rule.unlink()
    s = Session(SessionConfig(name="deck", home=str(tmp_path / "deck")))
    monkeypatch.setattr(s, "is_bootstrapped", lambda: True)
    monkeypatch.setattr(sandbox, "steam_logged_in", lambda home: True)
    for name in ("sandbox_steam_running", "desktop_steam_conflict",
                 "close_host_steam", "close_desktop_steam"):
        monkeypatch.setattr(s, name, must_not_run)
    monkeypatch.setattr(runtime, "start", must_not_run)
    with pytest.raises(RuntimeError, match="seat rule .* is not installed"):
        s.start(resolution="1280x800@60", force=True)
    with pytest.raises(RuntimeError, match="seat rule .* is not installed"):
        s.login(resolution="1280x800@60")


def test_moonshine_session_start_skips_the_seat_rule(tmp_path, seat_rule):
    seat_rule.unlink()
    assert Session(SessionConfig(name="d", backend="moonshine")).seat_rule_refusal() is None
    assert Session(SessionConfig(name="d")).seat_rule_refusal()


def test_setup_runs_the_two_halves_around_the_spawn(tmp_path, monkeypatch):
    """The gates, preparation and provisioning are the actions'; the
    blocking spawn is the CLI's own."""
    import subprocess as sp

    from podstage.core import session as session_mod
    from podstage.core.actions import sandboxes as sandbox_actions

    s = Session(SessionConfig(name="deck", home=str(tmp_path)))
    calls: list = []
    monkeypatch.setattr(sandbox_actions, "prepare_host_login",
                        lambda sess: calls.append("prepare") or {
                            "argv": ["steam"], "env": {"HOME": str(sess.home)}})
    monkeypatch.setattr(sandbox_actions, "finish_host_login",
                        lambda sess: calls.append("finish"))

    def fake_run(cmd, env=None, **kwargs):
        calls.append(("spawn", cmd, env["HOME"]))
        return sp.CompletedProcess(cmd, 3)

    monkeypatch.setattr(session_mod.subprocess, "run", fake_run)
    assert s.setup() == 3
    assert calls == ["prepare", ("spawn", ["steam"], str(tmp_path)), "finish"]
