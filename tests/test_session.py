from podstage.config import AppConfig, SessionConfig
from podstage.core.session import Session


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
    assert opts.provision is False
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
    from podstage.core import session as session_mod

    s = Session(SessionConfig(name="deck"))
    container = ("4242 /home/player/.local/share/Steam/ubuntu12_32/"
                 "steamwebhelper -nocrashdialog")
    desktop = "4243 /home/someone/.local/share/Steam/ubuntu12_32/steamwebhelper"
    own = f"4244 {s.home}/.local/share/Steam/ubuntu12_32/steamwebhelper"

    monkeypatch.setattr(session_mod, "_pgrep_steam", lambda: container)
    assert s._host_steam_running() is False  # container Steam is not the desktop's

    monkeypatch.setattr(session_mod, "_pgrep_steam",
                        lambda: f"{container}\n{desktop}")
    assert s._host_steam_running() is True

    monkeypatch.setattr(session_mod, "_pgrep_steam", lambda: own)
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


def test_stop_without_saves_runs_no_reconcile(monkeypatch):
    from podstage.core import runtime
    calls = []
    monkeypatch.setattr(runtime, "status",
                        lambda: runtime.RuntimeStatus(True, client="deck"))
    monkeypatch.setattr(runtime, "_run", lambda cmd, timeout=15: calls.append(cmd))
    monkeypatch.setattr(runtime, "stop", lambda: True)
    assert Session(SessionConfig(name="deck")).stop() is True
    assert calls == []
