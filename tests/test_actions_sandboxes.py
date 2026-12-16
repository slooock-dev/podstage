"""Sandbox profiles: create, edit, rename, delete, list and measure
(core.actions.sandboxes)."""

import argparse

import pytest

from podstage import cli, config
from podstage.config import AppConfig, SessionConfig
from podstage.core import backends, locks, monitor, provisioner, runtime, sandbox, udev
from podstage.core.actions import ActionError, Blocked, FieldErrors, NotFound, sandboxes


@pytest.fixture(autouse=True)
def _tmp_homes(tmp_path, monkeypatch):
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", tmp_path / "homes")
    # Overlay storage derives from DATA_DIR: deleting a sandbox clears it.
    monkeypatch.setattr(config, "DATA_DIR", tmp_path / "data")
    config.update(lambda c: setattr(c, "sessions_home_root", str(tmp_path / "homes")))


@pytest.fixture(autouse=True)
def _stopped(monkeypatch):
    """No session runs; a test that needs one sets ``runtime.status``. The
    guard asks podman otherwise, where the developer's session may run."""
    monkeypatch.setattr(runtime, "status", lambda: runtime.RuntimeStatus(False))


@pytest.fixture(autouse=True)
def unshare_calls(monkeypatch) -> list:
    """``podman unshare rm`` is recorded, never run."""
    calls: list = []
    monkeypatch.setattr(sandbox, "_unshare_rm", calls.append)
    return calls


def _running(client):
    return lambda: runtime.RuntimeStatus(True, client=client)


def _fields(data, original=None) -> dict:
    with pytest.raises(FieldErrors) as exc:
        sandboxes.save_sandbox(data, original)
    return exc.value.fields


def _on_disk() -> AppConfig:
    return AppConfig.load(config.CONFIG_FILE)


def test_create_writes_the_profile_and_returns_it():
    out = sandboxes.save_sandbox({"name": "deck", "resolution": "1280x800@60"})
    assert out["name"] == "deck" and out["sunshine_port_base"] == 47989
    sc = _on_disk().get("deck")
    assert sc is not None and sc.resolution == "1280x800@60"


def test_duplicate_name():
    sandboxes.save_sandbox({"name": "deck"})
    assert "name" in _fields({"name": "deck"})


@pytest.mark.parametrize("name", ["bad name", "../x", "-x", "", "a" * 65, 5, "tv\n"])
def test_invalid_name(name):
    assert "name" in _fields({"name": name})


def test_bad_resolution():
    assert "resolution" in _fields({"name": "deck", "resolution": "12x"})
    assert "resolution" in _fields({"name": "deck", "resolution": "0x0@60"})


def test_ask_and_presets_are_resolutions():
    assert sandboxes.save_sandbox({"name": "deck", "resolution": "ask"})["resolution"] == "ask"
    assert sandboxes.save_sandbox({"name": "tv", "resolution": "4k60"})["resolution"] == "4k60"


def test_ask_turns_dynamic_resolution_off():
    out = sandboxes.save_sandbox({"name": "deck", "resolution": "ask",
                                  "dynamic_resolution": True})
    assert out["dynamic_resolution"] is False


def test_unknown_backend():
    assert "backend" in _fields({"name": "deck", "backend": "gstreamer"})


def test_port_block_clash_between_two_sandboxes():
    sandboxes.save_sandbox({"name": "deck", "sunshine_port_base": 47989})
    fields = _fields({"name": "tv", "sunshine_port_base": 47990})
    assert "deck" in fields["sunshine_port_base"]


def test_udp_extras_are_part_of_the_block():
    # 48089's audio port 48100 is 47989's +111.
    sandboxes.save_sandbox({"name": "deck", "sunshine_port_base": 47989})
    assert "deck" in _fields({"name": "tv", "sunshine_port_base": 48089})["sunshine_port_base"]


@pytest.mark.parametrize("base", [47805, 47689, 47589])
def test_port_block_may_not_hold_the_web_service_port(base):
    # 47689 + 111 and 47589 + 211 are 47800 too.
    assert "47800" in _fields({"name": "deck", "sunshine_port_base": base})["sunshine_port_base"]


@pytest.mark.parametrize("base", [80, 1023, 64001, True, "47989"])
def test_port_base_range_is_the_desktop_dialogs(base):
    assert "sunshine_port_base" in _fields({"name": "deck", "sunshine_port_base": base})


def test_port_base_range_bounds_are_accepted():
    assert sandboxes.save_sandbox({"name": "deck", "sunshine_port_base": 1024})
    assert sandboxes.save_sandbox({"name": "tv", "sunshine_port_base": 64000})


def test_bad_mount():
    assert "extra_mounts" in _fields({"name": "deck", "extra_mounts": ["relative/path"]})
    assert "extra_mounts" in _fields({"name": "deck", "extra_mounts": ["/opt/games\n"]})
    assert "extra_mounts" in _fields({"name": "deck", "extra_mounts": "/opt/games"})


def test_second_sandbox_without_a_base_gets_the_next_block():
    # Step 300: the stream set spans 217 ports (-5 .. +211).
    assert sandboxes.PORT_BASE_STEP == 300
    sandboxes.save_sandbox({"name": "deck"})
    assert sandboxes.save_sandbox({"name": "tv"})["sunshine_port_base"] == 48289


def test_free_base_fills_the_gap_below_a_hand_set_block():
    sandboxes.save_sandbox({"name": "deck", "sunshine_port_base": 48289})
    assert sandboxes.save_sandbox({"name": "tv"})["sunshine_port_base"] == 47989
    assert sandboxes.save_sandbox({"name": "guest"})["sunshine_port_base"] == 48589


def test_one_entry_per_bad_field():
    fields = _fields({"name": "bad name", "resolution": "12x", "backend": "x",
                      "extra_mounts": ["rel"], "library_rw": "yes", "app_ids": ["7"],
                      "color": "red"})
    assert set(fields) == {"name", "resolution", "backend", "extra_mounts",
                           "library_rw", "app_ids", "color"}


def test_nothing_is_written_on_a_refusal():
    sandboxes.save_sandbox({"name": "deck"})
    before = config.CONFIG_FILE.read_text()
    _fields({"name": "tv", "sunshine_port_base": 47990})
    assert config.CONFIG_FILE.read_text() == before


def test_edit_keeps_the_other_fields():
    sandboxes.save_sandbox({"name": "deck", "resolution": "1280x800@60",
                            "extra_mounts": ["/opt/games"]})
    config.update(lambda c: c.get("deck").sunshine_extra.update({"nvenc_preset": "1"}))
    out = sandboxes.save_sandbox({"backend": "moonshine"}, original="deck")
    assert out["backend"] == "moonshine" and out["resolution"] == "1280x800@60"
    sc = _on_disk().get("deck")
    assert sc is not None and sc.sunshine_extra == {"nvenc_preset": "1"}
    assert sc.extra_mounts == ["/opt/games"]


def test_edit_does_not_clash_with_itself():
    sandboxes.save_sandbox({"name": "deck"})
    assert sandboxes.save_sandbox({"name": "deck", "sunshine_port_base": 47990},
                                  original="deck")["sunshine_port_base"] == 47990


def test_edit_of_an_unknown_sandbox_is_refused():
    with pytest.raises(NotFound):
        sandboxes.save_sandbox({"backend": "moonshine"}, original="deck")


def test_keyboard_fields_are_saved_and_checked():
    sandboxes.save_sandbox({"name": "deck", "backend": "moonshine",
                            "moonshine_keyboard_layout": "de",
                            "moonshine_keyboard_variant": "nodeadkeys"})
    sc = _on_disk().get("deck")
    assert sc is not None and (sc.moonshine_keyboard_layout, sc.moonshine_keyboard_variant) == (
        "de", "nodeadkeys")
    assert "moonshine_keyboard_layout" in _fields({"moonshine_keyboard_layout": "d e"},
                                                  original="deck")


# -- rename --------------------------------------------------------------------

def test_rename_keeps_the_directory_the_position_and_the_vault(tmp_path):
    for name in ("deck", "tv"):
        sandboxes.save_sandbox({"name": name})
    vault = config.SAVES_ROOT / "deck" / "hades"
    vault.mkdir(parents=True)
    out = sandboxes.save_sandbox({"name": "sofa", "resolution": "4k60"}, original="deck")
    assert out["name"] == "sofa" and out["home"] == "deck" and out["resolution"] == "4k60"
    cfg = _on_disk()
    assert [s.name for s in cfg.sessions] == ["sofa", "tv"]
    sofa = cfg.get("sofa")
    assert sofa is not None and sofa.home_dir() == tmp_path / "homes" / "deck"
    assert sofa.sunshine_port_base == 47989
    assert (config.SAVES_ROOT / "sofa" / "hades").is_dir()
    assert not (config.SAVES_ROOT / "deck").exists()


def test_rename_keeps_an_explicit_home():
    sandboxes.save_sandbox({"name": "deck"})
    config.update(lambda c: setattr(c.get("deck"), "home", "/opt/sandboxes/deck"))
    assert sandboxes.save_sandbox({"name": "sofa"}, original="deck")["home"] == "/opt/sandboxes/deck"


def test_rename_while_that_sandbox_runs_is_refused(monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    monkeypatch.setattr(runtime, "status", _running("deck"))
    assert "stop it first" in _fields({"name": "sofa"}, original="deck")["name"]
    assert _on_disk().get("deck") is not None


def test_rename_while_another_sandbox_runs_works(monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    monkeypatch.setattr(runtime, "status", _running("tv"))
    assert sandboxes.save_sandbox({"name": "sofa"}, original="deck")["name"] == "sofa"


def test_rename_during_a_start_is_busy():
    # runtime.start holds the session lock from its status check through
    # podman run; the container is not running yet in that window.
    sandboxes.save_sandbox({"name": "deck"})
    with locks.session_lock(), pytest.raises(ActionError) as exc:
        sandboxes.save_sandbox({"name": "sofa"}, original="deck")
    assert exc.value.code == "busy" and exc.value.status == 409
    assert [s.name for s in _on_disk().sessions] == ["deck"]


def test_backend_switch_while_that_sandbox_runs_is_refused(monkeypatch):
    """The running server and its pairings stay the old backend's."""
    sandboxes.save_sandbox({"name": "deck"})
    monkeypatch.setattr(runtime, "status", _running("deck"))
    fields = _fields({"backend": "moonshine", "resolution": "1080p60"}, original="deck")
    assert set(fields) == {"backend"} and "stop it first" in fields["backend"]
    sc = _on_disk().get("deck")
    assert sc is not None and (sc.backend, sc.resolution) == ("sunshine", "deck")


def test_other_edits_while_that_sandbox_runs_keep_working(monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    monkeypatch.setattr(runtime, "status", _running("deck"))
    out = sandboxes.save_sandbox({"backend": "sunshine", "resolution": "1080p60"}, original="deck")
    assert (out["backend"], out["resolution"]) == ("sunshine", "1080p60")


def test_backend_switch_while_another_sandbox_runs_works(monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    monkeypatch.setattr(runtime, "status", _running("tv"))
    assert sandboxes.save_sandbox({"backend": "moonshine"}, original="deck")["backend"] == "moonshine"


def test_backend_switch_during_a_start_is_busy():
    sandboxes.save_sandbox({"name": "deck"})
    with locks.session_lock(), pytest.raises(ActionError) as exc:
        sandboxes.save_sandbox({"backend": "moonshine"}, original="deck")
    assert exc.value.code == "busy" and exc.value.status == 409


def test_failed_vault_move_renames_the_profile_back(monkeypatch):
    sandboxes.save_sandbox({"name": "deck", "resolution": "4k60"})
    (config.SAVES_ROOT / "deck").mkdir(parents=True)

    def fail(old, new):
        raise OSError("read-only")

    monkeypatch.setattr(sandboxes, "_move_vault", fail)
    assert "save vault" in _fields({"name": "sofa", "resolution": "1080p60"},
                                   original="deck")["name"]
    sc = _on_disk().get("deck")
    assert sc is not None and sc.home == "" and sc.resolution == "4k60"
    assert _on_disk().get("sofa") is None and (config.SAVES_ROOT / "deck").is_dir()


def test_rename_onto_a_taken_name_or_vault_is_refused():
    for name in ("deck", "tv"):
        sandboxes.save_sandbox({"name": name})
    assert "exists" in _fields({"name": "tv"}, original="deck")["name"]
    (config.SAVES_ROOT / "sofa").mkdir(parents=True)
    assert "save vault" in _fields({"name": "sofa", "resolution": "1080p60"},
                                   original="deck")["name"]


def test_new_profile_cannot_take_a_renamed_profiles_directory():
    sandboxes.save_sandbox({"name": "deck"})
    sandboxes.save_sandbox({"name": "sofa"}, original="deck")
    assert "sofa" in _fields({"name": "deck"})["name"]


# -- delete and overlay ----------------------------------------------------------

def _home(tmp_path, name):
    home = tmp_path / "homes" / name
    home.mkdir(parents=True)
    (home / "steam.cfg").write_text("x")
    return home


def test_delete_refuses_the_running_sandbox_and_removes_another(tmp_path, monkeypatch):
    for name in ("deck", "tv"):
        sandboxes.save_sandbox({"name": name})
    monkeypatch.setattr(runtime, "status", _running("deck"))
    with pytest.raises(ActionError) as exc:
        sandboxes.delete_sandbox("deck")
    assert exc.value.code == "session_running" and exc.value.status == 409
    assert "stop it first" in exc.value.detail
    out = sandboxes.delete_sandbox("tv")
    assert out == {"name": "tv", "home": str(tmp_path / "homes" / "tv"), "data_deleted": False}
    assert [s.name for s in _on_disk().sessions] == ["deck"]


def test_delete_and_clear_refuse_while_a_session_of_unknown_owner_runs(monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    monkeypatch.setattr(runtime, "status", _running(None))
    for call in (lambda: sandboxes.delete_sandbox("deck"),
                 lambda: sandboxes.clear_overlay("deck")):
        with pytest.raises(ActionError) as exc:
            call()
        assert exc.value.code == "session_running" and "unknown" in exc.value.detail
    assert _on_disk().get("deck") is not None


def test_delete_without_data_leaves_the_directory(tmp_path):
    sandboxes.save_sandbox({"name": "deck"})
    home = _home(tmp_path, "deck")
    sandboxes.delete_sandbox("deck")
    assert _on_disk().get("deck") is None and (home / "steam.cfg").exists()


def test_delete_with_data_removes_the_directory(tmp_path):
    sandboxes.save_sandbox({"name": "deck"})
    home = _home(tmp_path, "deck")
    assert sandboxes.delete_sandbox("deck", True)["data_deleted"] is True
    assert _on_disk().get("deck") is None and not home.exists()


def _deny_rmtree(monkeypatch):
    """Plain rmtree stops at a sub-UID file; the overlay clear's
    ignore_errors call still passes."""
    real = sandbox.shutil.rmtree

    def rmtree(path, **kw):
        if kw.get("ignore_errors"):
            return
        raise PermissionError(13, "denied", str(path))

    monkeypatch.setattr(sandbox.shutil, "rmtree", rmtree)
    return real


def test_delete_without_root_tries_unshare_then_names_the_command(tmp_path, monkeypatch,
                                                                  unshare_calls):
    sandboxes.save_sandbox({"name": "deck"})
    home = _home(tmp_path, "deck")
    _deny_rmtree(monkeypatch)
    with pytest.raises(ActionError) as exc:
        sandboxes.delete_sandbox("deck", True, root_ok=False)
    assert exc.value.code == "delete_failed"
    assert "run as root: rm -rf -- " in exc.value.detail and str(home) in exc.value.detail
    assert unshare_calls == [home.resolve()]
    # A failed data deletion keeps the profile: the directory stays listed.
    assert _on_disk().get("deck") is not None


def test_delete_without_root_succeeds_through_unshare(tmp_path, monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    home = _home(tmp_path, "deck")
    real = _deny_rmtree(monkeypatch)
    monkeypatch.setattr(sandbox, "_unshare_rm", lambda path: real(path))
    assert sandboxes.delete_sandbox("deck", True, root_ok=False)["data_deleted"] is True
    assert not home.exists() and _on_disk().get("deck") is None


def test_delete_removes_the_data_before_the_profile(tmp_path, monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    _home(tmp_path, "deck")
    seen = []
    monkeypatch.setattr(sandbox, "delete", lambda home, root_ok=True: seen.append(
        _on_disk().get("deck") is not None))
    sandboxes.delete_sandbox("deck", True)
    assert seen == [True] and _on_disk().get("deck") is None


def test_delete_with_data_refuses_an_absolute_home_and_keeps_the_profile(tmp_path):
    sandboxes.save_sandbox({"name": "deck"})
    outside = tmp_path / "elsewhere" / "deck"
    outside.mkdir(parents=True)
    config.update(lambda c: setattr(c.get("deck"), "home", str(outside)))
    assert "refusing to delete" in _delete_fields("deck")["delete_data"]
    assert _on_disk().get("deck") is not None and outside.is_dir()


def test_delete_with_data_of_a_missing_directory_still_clears_its_overlays(monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    cleared = []
    monkeypatch.setattr(sandbox, "clear_overlays", cleared.append)
    assert sandboxes.delete_sandbox("deck", True)["data_deleted"] is True
    assert len(cleared) == 1 and _on_disk().get("deck") is None


def test_delete_with_data_refuses_a_directory_another_profile_uses(tmp_path):
    for name in ("deck", "tv"):
        sandboxes.save_sandbox({"name": name})
    config.update(lambda c: setattr(c.get("tv"), "home", "deck"))
    _home(tmp_path, "deck")
    assert "tv" in _delete_fields("deck")["delete_data"]
    assert _on_disk().get("deck") is not None and (tmp_path / "homes" / "deck").exists()


def _delete_fields(name, delete_data=True) -> dict:
    with pytest.raises(FieldErrors) as exc:
        sandboxes.delete_sandbox(name, delete_data)
    return exc.value.fields


def test_delete_checks_its_arguments():
    sandboxes.save_sandbox({"name": "deck"})
    assert "delete_data" in _delete_fields("deck", "yes")
    with pytest.raises(NotFound):
        sandboxes.delete_sandbox("tv")


def test_delete_and_clear_refuse_while_the_session_lock_is_held():
    sandboxes.save_sandbox({"name": "deck"})
    with locks.session_lock():
        for call in (lambda: sandboxes.delete_sandbox("deck"),
                     lambda: sandboxes.clear_overlay("deck")):
            with pytest.raises(ActionError) as exc:
                call()
            assert exc.value.code == "busy" and exc.value.status == 409
    assert _on_disk().get("deck") is not None


def test_clear_overlay_refuses_the_running_sandbox_and_clears_another(tmp_path, monkeypatch):
    for name in ("deck", "tv"):
        sandboxes.save_sandbox({"name": name})
    cleared = []
    monkeypatch.setattr(sandbox, "clear_overlays", cleared.append)
    monkeypatch.setattr(runtime, "status", _running("deck"))
    with pytest.raises(ActionError) as exc:
        sandboxes.clear_overlay("deck")
    assert exc.value.code == "session_running"
    sandboxes.clear_overlay("tv")
    assert cleared == [tmp_path / "homes" / "tv"]


# -- sizes and library -------------------------------------------------------------

def test_sizes_measure_the_directory_and_the_overlay(tmp_path):
    sandboxes.save_sandbox({"name": "deck"})
    assert sandboxes.sizes("deck") == {"home": None, "overlay": None}
    _home(tmp_path, "deck")
    out = sandboxes.sizes("deck")
    assert set(out) == {"home", "overlay"}
    assert isinstance(out["home"], int) and out["home"] > 0 and out["overlay"] == 0
    with pytest.raises(NotFound):
        sandboxes.sizes("tv")


def test_steam_library_lists_the_installed_games(monkeypatch):
    monkeypatch.setattr(provisioner, "installed_games", lambda: [(570, "Dota 2"), (620, "Portal 2")])
    assert sandboxes.steam_library() == [{"appid": 570, "name": "Dota 2"},
                                         {"appid": 620, "name": "Portal 2"}]

    def unreadable():
        raise OSError("no steam")

    monkeypatch.setattr(provisioner, "installed_games", unreadable)
    assert sandboxes.steam_library() == []


def test_list_reports_login_pairing_and_running(tmp_path, monkeypatch):
    for name in ("deck", "tv", "guest"):
        sandboxes.save_sandbox({"name": name})
    homes = tmp_path / "homes"
    monkeypatch.setattr(sandbox, "steam_logged_in", lambda home: home == homes / "deck")
    monkeypatch.setattr(sandbox, "is_bootstrapped", lambda home: home != homes / "guest")
    monkeypatch.setattr(sandbox, "paired_clients",
                        lambda home, backend: ["phone"] if home == homes / "deck" else [])
    out = sandboxes.list_sandboxes(snap=monitor.Snapshot(True, client_profile="tv"))
    by = {s["name"]: s for s in out}
    assert [by[n]["login"] for n in ("deck", "tv", "guest")] == ["logged_in", "bootstrapped", "none"]
    assert by["deck"]["paired"] == ["phone"] and by["tv"]["paired"] == []
    assert [by[n]["running"] for n in ("deck", "tv", "guest")] == [False, True, False]
    assert by["deck"]["sunshine_port_base"] == 47989 and by["deck"]["games"] == []
    assert by["deck"]["home_dir"] == str(homes / "deck")


def test_list_without_a_snapshot_asks_the_runtime(monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    monkeypatch.setattr(runtime, "status", lambda: runtime.RuntimeStatus(True, client="deck"))
    assert sandboxes.list_sandboxes()[0]["running"] is True


# -- CLI -----------------------------------------------------------------------

def _add_args(name: str, **kw) -> argparse.Namespace:
    base = {"name": name, "resolution": "1080p60", "port": None,
            "backend": backends.DEFAULT, "apps": None, "fixed_resolution": False,
            "mount": None, "library_rw": False}
    return argparse.Namespace(**{**base, **kw})


def test_cli_add_goes_through_save_sandbox(capsys):
    assert cli.cmd_sandbox_add(_add_args("deck", apps="10,20", mount=["/opt/games"])) == 0
    cfg = _on_disk()
    # The CLI seeds the bring-up profile first; it holds 47989.
    deck = cfg.get("deck")
    assert deck is not None and deck.sunshine_port_base == 48289
    assert deck.app_ids == [10, 20] and deck.extra_mounts == ["/opt/games"]
    assert "port=48289" in capsys.readouterr().out


@pytest.mark.parametrize("exists", [True, False])
def test_cli_add_names_the_image_build_only_while_the_image_is_missing(monkeypatch, capsys,
                                                                       exists):
    seen = []
    monkeypatch.setattr(runtime, "image_exists", lambda image: seen.append(image) or exists)
    assert cli.cmd_sandbox_add(_add_args("deck", backend="moonshine")) == 0
    assert seen == [backends.get("moonshine").image]
    assert ("podstage runtime build --backend moonshine" in capsys.readouterr().out) is not exists


def test_cli_add_prints_each_refusal(capsys):
    assert cli.cmd_sandbox_add(_add_args("deck", port=47990, mount=["rel"])) == 1
    err = capsys.readouterr().err
    assert "sunshine_port_base" in err and "extra_mounts" in err
    assert _on_disk().get("deck") is None


def test_cli_add_keeps_the_fixed_resolution_flag():
    assert cli.cmd_sandbox_add(_add_args("deck", fixed_resolution=True)) == 0
    sc = _on_disk().get("deck")
    assert sc is not None and sc.dynamic_resolution is False


def test_written_fields_read_back():
    sandboxes.save_sandbox({"name": "deck", "backend": "moonshine", "library_rw": True,
                            "app_ids": [570]})
    sc = _on_disk().get("deck")
    assert isinstance(sc, SessionConfig) and sc.backend == "moonshine"
    assert sc.library_rw is True and sc.app_ids == [570]


def _remove_args(name: str, **kw) -> argparse.Namespace:
    return argparse.Namespace(**{"name": name, "data": False, "yes": False, **kw})


def test_cli_remove_refuses_while_a_session_may_use_it(monkeypatch, capsys):
    sandboxes.save_sandbox({"name": "deck"})
    monkeypatch.setattr(runtime, "status", _running(None))
    monkeypatch.setattr("builtins.input", lambda _prompt: pytest.fail("asked before the guard"))
    assert cli.cmd_sandbox_remove(_remove_args("deck", data=True)) == 1
    assert "a session is running (client: unknown); stop it first" in capsys.readouterr().err
    assert _on_disk().get("deck") is not None


def test_cli_remove_with_data(tmp_path, capsys):
    sandboxes.save_sandbox({"name": "deck"})
    home = _home(tmp_path, "deck")
    assert cli.cmd_sandbox_remove(_remove_args("deck", data=True, yes=True)) == 0
    assert "(including data)" in capsys.readouterr().out
    assert _on_disk().get("deck") is None and not home.exists()


def test_cli_remove_asks_for_the_name(tmp_path, monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    home = _home(tmp_path, "deck")
    monkeypatch.setattr("builtins.input", lambda _prompt: "tv")
    assert cli.cmd_sandbox_remove(_remove_args("deck", data=True)) == 1
    assert _on_disk().get("deck") is not None and home.exists()


def test_cli_remove_with_a_failed_data_deletion_keeps_the_profile(tmp_path, monkeypatch,
                                                                    capsys):
    sandboxes.save_sandbox({"name": "deck"})
    home = _home(tmp_path, "deck")

    def fail(target, root_ok=True):
        raise RuntimeError("deletion needs root, but pkexec is missing")

    monkeypatch.setattr(sandbox, "delete", fail)
    assert cli.cmd_sandbox_remove(_remove_args("deck", data=True, yes=True)) == 1
    err = capsys.readouterr().err
    assert "pkexec is missing" in err and f"sandbox 'deck' kept, its data is at {home}" in err
    assert _on_disk().get("deck") is not None


def test_cli_remove_refuses_an_absolute_home_before_asking(tmp_path, monkeypatch, capsys):
    sandboxes.save_sandbox({"name": "deck"})
    config.update(lambda c: setattr(c.get("deck"), "home", str(tmp_path / "elsewhere")))
    monkeypatch.setattr("builtins.input", lambda _prompt: pytest.fail("asked before the guard"))
    assert cli.cmd_sandbox_remove(_remove_args("deck", data=True)) == 1
    assert "refusing to delete" in capsys.readouterr().err
    assert _on_disk().get("deck") is not None


def test_cli_clear_overlay(tmp_path, monkeypatch, capsys):
    sandboxes.save_sandbox({"name": "deck"})
    cleared = []
    monkeypatch.setattr(sandbox, "clear_overlays", cleared.append)
    assert cli.cmd_sandbox_clear_overlay(argparse.Namespace(name="deck")) == 0
    assert cleared == [tmp_path / "homes" / "deck"]
    monkeypatch.setattr(runtime, "status", _running("deck"))
    assert cli.cmd_sandbox_clear_overlay(argparse.Namespace(name="deck")) == 1
    assert "stop it first" in capsys.readouterr().err
    assert cli.cmd_sandbox_clear_overlay(argparse.Namespace(name="tv")) == 1


def test_free_port_base_is_what_a_new_profile_gets():
    sandboxes.save_sandbox({"name": "deck"})
    want = sandboxes.free_port_base(_on_disk(), backends.DEFAULT)
    assert want == 48289 and sandboxes.save_sandbox({"name": "tv"})["sunshine_port_base"] == want


# -- retired port blocks -----------------------------------------------------------

def _retired() -> list[int]:
    return _on_disk().retired_port_bases


def test_removing_a_sandbox_retires_its_block_and_new_profiles_skip_it(tmp_path):
    for name in ("deck", "tv"):
        sandboxes.save_sandbox({"name": name})
    _home(tmp_path, "tv")
    sandboxes.delete_sandbox("tv")
    assert _retired() == [48289]
    assert sandboxes.free_port_base(_on_disk(), backends.DEFAULT) == 48589
    assert sandboxes.save_sandbox({"name": "guest"})["sunshine_port_base"] == 48589
    assert sandboxes.port_base_retired(_on_disk(), 48289)
    assert not sandboxes.port_base_retired(_on_disk(), 48589)


def test_removing_with_data_retires_the_block(tmp_path):
    sandboxes.save_sandbox({"name": "deck"})
    _home(tmp_path, "deck")
    sandboxes.delete_sandbox("deck", True)
    assert _retired() == [47989]


def test_a_sandbox_that_never_had_a_directory_retires_nothing():
    """No directory: no server of it ever ran, Moonlight cannot know it."""
    sandboxes.save_sandbox({"name": "deck"})
    sandboxes.delete_sandbox("deck")
    assert _retired() == []
    assert sandboxes.save_sandbox({"name": "tv"})["sunshine_port_base"] == 47989


def test_without_a_never_used_block_the_oldest_retired_one_is_reused(tmp_path, monkeypatch):
    monkeypatch.setattr(sandboxes, "PORT_BASE_MAX", 49189)    # five blocks
    for name in ("a", "b", "c", "d", "e"):
        sandboxes.save_sandbox({"name": name})
    for name in ("d", "c"):
        _home(tmp_path, name)
        sandboxes.delete_sandbox(name)
    assert _retired() == [48889, 48589]
    assert sandboxes.save_sandbox({"name": "f"})["sunshine_port_base"] == 48889
    assert _retired() == [48589]
    assert sandboxes.save_sandbox({"name": "g"})["sunshine_port_base"] == 48589
    assert _retired() == []
    assert "no free port block" in _fields({"name": "h"})["sunshine_port_base"]


def test_an_explicit_retired_base_is_allowed_and_leaves_the_list(tmp_path):
    sandboxes.save_sandbox({"name": "deck"})
    _home(tmp_path, "deck")
    sandboxes.delete_sandbox("deck")
    out = sandboxes.save_sandbox({"name": "tv", "sunshine_port_base": 47989})
    assert out["sunshine_port_base"] == 47989 and _retired() == []


def test_a_block_left_again_goes_to_the_end_of_the_list(tmp_path):
    for name in ("deck", "tv"):
        sandboxes.save_sandbox({"name": name})
        _home(tmp_path, name)
    sandboxes.delete_sandbox("deck")
    sandboxes.delete_sandbox("tv")
    sandboxes.save_sandbox({"name": "guest", "sunshine_port_base": 47989})
    _home(tmp_path, "guest")
    sandboxes.delete_sandbox("guest")
    assert _retired() == [48289, 47989]


def test_moving_a_profile_to_another_base_retires_the_old_one(tmp_path):
    sandboxes.save_sandbox({"name": "deck"})
    _home(tmp_path, "deck")
    sandboxes.save_sandbox({"sunshine_port_base": 48589}, original="deck")
    assert _retired() == [47989]


def test_rename_and_backend_switch_keep_the_block_and_retire_nothing(tmp_path):
    sandboxes.save_sandbox({"name": "deck"})
    _home(tmp_path, "deck")
    assert sandboxes.save_sandbox({"name": "sofa"}, original="deck")["sunshine_port_base"] == 47989
    out = sandboxes.save_sandbox({"backend": "moonshine"}, original="sofa")
    assert out["sunshine_port_base"] == 47989 and _retired() == []


def test_cli_add_on_a_retired_base_warns_and_creates(tmp_path, capsys):
    cli.cmd_sandbox_add(_add_args("deck"))
    _home(tmp_path, "deck")
    sandboxes.delete_sandbox("deck")
    capsys.readouterr()
    assert cli.cmd_sandbox_add(_add_args("tv", port=48289)) == 0
    io = capsys.readouterr()
    assert "Moonlight may still know" in io.err and "port=48289" in io.out
    assert cli.cmd_sandbox_add(_add_args("guest", port=48889)) == 0
    assert "Moonlight may still know" not in capsys.readouterr().err


# -- visible host login ------------------------------------------------------------

# A game that runs in the desktop's prefix (games.takes_over).
TAKEN = config.GameEntry(id="example", name="Example Game",
                         target="/opt/games/example/game.exe",
                         shared_prefix="/opt/games/prefixes/example")


def _login_cfg(backend: str = "sunshine", close: bool = True,
               taken: bool = False) -> AppConfig:
    return AppConfig(sessions=[SessionConfig(name="deck", backend=backend,
                                             games=[TAKEN] if taken else [])],
                     close_desktop_steam=close)


@pytest.fixture
def host(monkeypatch) -> dict:
    """The host's probes for a host login, every one stubbed: ``steam``
    (desktop Steam runs), ``same_account``, ``closes`` (a close works),
    ``sandbox_steam`` (the sandbox's own Steam is open). ``calls`` records
    closes and provisioning in order. No seat rule is installed."""
    from podstage.core.session import Session
    world = {"steam": False, "same_account": False, "closes": True,
             "sandbox_steam": False, "calls": []}
    monkeypatch.setattr(Session, "sandbox_steam_running",
                        lambda self: world["sandbox_steam"])

    def close(self, timeout=20):
        if not world["steam"]:
            return True
        world["calls"].append("close")
        if world["closes"]:
            world["steam"] = False
        return world["closes"]

    monkeypatch.setattr(Session, "_host_steam_running", lambda self: world["steam"])
    monkeypatch.setattr(Session, "_desktop_same_account",
                        lambda self: world["steam"] and world["same_account"])
    monkeypatch.setattr(Session, "close_desktop_steam", close)
    monkeypatch.setattr(Session, "provision_apps",
                        lambda self: world["calls"].append("provision"))
    return world


def _home_of(cfg: AppConfig):
    return cfg.get("deck").home_dir()


def _blockers(exc) -> list[tuple[str, bool]]:
    return [(b.code, b.overridable) for b in exc.value.blockers]


def test_host_login_prepare_returns_the_sandbox_steam(host):
    cfg = _login_cfg()
    launch = sandboxes.host_login_prepare("deck", cfg=cfg)
    home = _home_of(cfg)
    assert launch["argv"] == ["steam"]
    assert launch["env"]["HOME"] == str(home)
    assert launch["env"]["XDG_DATA_HOME"] == str(home / ".local/share")
    assert home.is_dir() and host["calls"] == []


def test_host_login_prepare_refuses_while_a_session_runs(monkeypatch, host):
    monkeypatch.setattr(runtime, "status", _running("tv"))
    cfg = _login_cfg()
    with pytest.raises(ActionError) as exc:
        sandboxes.host_login_prepare("deck", cfg=cfg)
    assert (exc.value.code, exc.value.status) == ("session_running", 409)
    assert not _home_of(cfg).exists()


def test_host_login_provisions_under_the_session_lock(monkeypatch, host):
    """A start meanwhile is refused as busy instead of provisioning the
    same HOME; a session that started after the gates refuses the login."""
    from podstage.core import locks
    from podstage.core.session import Session
    cfg = _login_cfg()
    monkeypatch.setattr(Session, "is_bootstrapped", lambda self: True)
    monkeypatch.setattr(Session, "provision_apps",
                        lambda self: host["calls"].append(locks.session_busy()))
    sandboxes.host_login_prepare("deck", cfg=cfg)
    assert host["calls"] == [True]

    answers = iter([False, True])           # idle at the gates, running at the lock
    monkeypatch.setattr(runtime, "is_running", lambda: next(answers))
    host["calls"].clear()
    with pytest.raises(ActionError) as exc:
        sandboxes.host_login_prepare("deck", cfg=cfg)
    assert exc.value.code == "session_running" and host["calls"] == []



    with pytest.raises(NotFound):
        sandboxes.host_login_prepare("tv", cfg=_login_cfg())
    with pytest.raises(NotFound):
        sandboxes.host_login_check("tv", cfg=_login_cfg())


def test_host_login_has_no_seat_rule_gate(host):
    """Steam opens on the host's display; no client input device exists."""
    assert not udev.STATIC_DEST.exists()
    for backend in ("sunshine", "moonshine"):
        cfg = _login_cfg(backend=backend)
        assert sandboxes.host_login_check("deck", cfg=cfg) == []
        sandboxes.host_login_prepare("deck", cfg=cfg)


def test_host_login_refuses_while_the_sandbox_steam_is_open(host):
    """Before every side effect: no close, no provisioning under it."""
    host["sandbox_steam"] = True
    host["steam"] = True
    cfg = _login_cfg()
    provisioner.stream_steamapps(_home_of(cfg)).mkdir(parents=True)
    with pytest.raises(Blocked) as exc:
        sandboxes.host_login_prepare("deck", cfg=cfg)
    assert _blockers(exc) == [("sandbox_steam_open", False)]
    assert host["calls"] == []


def test_delete_and_clear_overlay_refuse_while_the_sandbox_steam_is_open(host, tmp_path):
    sandboxes.save_sandbox({"name": "deck"})
    host["sandbox_steam"] = True
    for call in (lambda: sandboxes.check_delete("deck", True),
                 lambda: sandboxes.delete_sandbox("deck"),
                 lambda: sandboxes.clear_overlay("deck")):
        with pytest.raises(ActionError) as exc:
            call()
        assert (exc.value.code, exc.value.status) == ("sandbox_steam_open", 409)
    assert _on_disk().get("deck") is not None


def test_host_login_asks_a_remote_caller_before_closing_desktop_steam(host):
    host["steam"] = True
    cfg = _login_cfg()
    assert [(b.code, b.overridable) for b in sandboxes.host_login_check(
        "deck", remote=True, cfg=cfg)] == [("desktop_steam", True)]
    with pytest.raises(Blocked) as exc:
        sandboxes.host_login_prepare("deck", remote=True, cfg=cfg)
    assert _blockers(exc) == [("desktop_steam", True)] and host["calls"] == []
    assert sandboxes.host_login_check("deck", remote=True, confirm_desktop_steam=True,
                                      cfg=cfg) == []
    sandboxes.host_login_prepare("deck", remote=True, confirm_desktop_steam=True, cfg=cfg)
    assert host["calls"] == ["close"]


def test_host_login_takes_the_remote_close_setting_as_the_answer(host):
    host["steam"] = True
    cfg = _login_cfg()
    cfg.close_desktop_steam_remote = True
    assert sandboxes.host_login_check("deck", remote=True, cfg=cfg) == []
    sandboxes.host_login_prepare("deck", remote=True, cfg=cfg)
    assert host["calls"] == ["close"]


def test_host_login_always_close_answers_and_persists(host):
    host["steam"] = True
    _login_cfg().save(config.CONFIG_FILE)
    assert sandboxes.host_login_check("deck", remote=True,
                                      always_close_desktop_steam=True) == []
    sandboxes.host_login_prepare("deck", remote=True, always_close_desktop_steam=True)
    assert host["calls"] == ["close"]
    assert config.AppConfig.load(config.CONFIG_FILE).close_desktop_steam_remote is True


def test_host_login_remote_close_keeps_the_account_question(host):
    host["steam"] = True
    host["same_account"] = True
    cfg = _login_cfg(close=False, taken=True)
    cfg.close_desktop_steam_remote = True
    assert [(b.code, b.overridable) for b in sandboxes.host_login_check(
        "deck", remote=True, always_close_desktop_steam=True, cfg=cfg)] == [
        ("desktop_steam_account", False)]


def test_host_login_at_the_host_closes_desktop_steam_per_setting(host):
    host["steam"] = True
    sandboxes.host_login_prepare("deck", cfg=_login_cfg())
    assert host["calls"] == ["close"]
    host["calls"].clear()
    host["steam"] = True
    sandboxes.host_login_prepare("deck", remote=True, cfg=_login_cfg(close=False))
    assert host["calls"] == []


def test_host_login_desktop_steam_account_has_no_answer(host):
    host["steam"] = True
    host["same_account"] = True
    cfg = _login_cfg(close=False, taken=True)
    with pytest.raises(Blocked) as exc:
        sandboxes.host_login_prepare("deck", remote=True, confirm_desktop_steam=True, cfg=cfg)
    assert _blockers(exc) == [("desktop_steam_account", False)]
    assert exc.value.blockers[0].detail.endswith("(close it first)")
    assert host["calls"] == [] and not _home_of(cfg).exists()


def test_host_login_failed_desktop_steam_close_refuses(host):
    """Setting on: the close runs and the account check follows it."""
    host["steam"] = True
    host["same_account"] = True
    host["closes"] = False
    cfg = _login_cfg(taken=True)
    with pytest.raises(ActionError) as exc:
        sandboxes.host_login_prepare("deck", cfg=cfg)
    assert (exc.value.code, exc.value.status) == ("desktop_steam_close_failed", 409)
    assert "provision" not in host["calls"]


def test_host_login_is_busy_while_a_start_holds_the_session_lock(host):
    cfg = _login_cfg()
    with locks.session_lock(), pytest.raises(Blocked) as exc:
        sandboxes.host_login_prepare("deck", cfg=cfg)
    assert _blockers(exc) == [("busy", False)]


def test_host_login_provisions_before_and_after_once_bootstrapped(host):
    cfg = _login_cfg()
    sandboxes.host_login_prepare("deck", cfg=cfg)
    sandboxes.host_login_finish("deck", cfg=cfg)
    assert host["calls"] == []
    provisioner.stream_steamapps(_home_of(cfg)).mkdir(parents=True)
    sandboxes.host_login_prepare("deck", cfg=cfg)
    sandboxes.host_login_finish("deck", cfg=cfg)
    assert host["calls"] == ["provision", "provision"]


def test_host_display_needs_a_reachable_x_display(monkeypatch, _tmp_x11_sockets):
    monkeypatch.delenv("DISPLAY", raising=False)
    monkeypatch.setenv("WAYLAND_DISPLAY", "wayland-0")
    assert sandboxes.host_display() is False      # Steam is an X11 client
    monkeypatch.setenv("DISPLAY", ":0")
    assert sandboxes.host_display() is False      # socket gone (logged out)
    _tmp_x11_sockets.mkdir(exist_ok=True)
    (_tmp_x11_sockets / "X0").touch()
    assert sandboxes.host_display() is True
    monkeypatch.setenv("DISPLAY", ":0.0")
    assert sandboxes.host_display() is True
    monkeypatch.setenv("DISPLAY", ":1")
    assert sandboxes.host_display() is False
    monkeypatch.setenv("DISPLAY", "living-room-pc:0")
    assert sandboxes.host_display() is True
    monkeypatch.setenv("DISPLAY", "nonsense")
    assert sandboxes.host_display() is False


def test_cli_setup_prints_a_refusal(monkeypatch, capsys, host):
    sandboxes.save_sandbox({"name": "deck"})
    monkeypatch.setattr(runtime, "status", _running("tv"))
    assert cli.cmd_sandbox_setup(argparse.Namespace(name="deck")) == 1
    assert "setup failed: a streaming session is running" in capsys.readouterr().err
