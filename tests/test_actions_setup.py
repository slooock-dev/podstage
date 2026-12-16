"""Setup actions: doctor fixes, settings, images, sandbox location, update
check and uninstall (core.actions.setup)."""

import re
import subprocess
from pathlib import Path

import pytest

from podstage import config
from podstage.core import doctor, elevate, runtime, teardown, udev, update
from podstage.core.actions import ActionError, FieldErrors, NotFound, setup
from podstage.ui.translations import TABLES

CDI_FIX = "sudo nvidia-ctk cdi generate --output=/etc/cdi/nvidia.yaml"


def _checks(monkeypatch, *results):
    monkeypatch.setattr(doctor, "run_all", lambda: list(results))


def _result(name, fix, status=doctor.Status.WARN, group=doctor.GROUP_HOST):
    return doctor.CheckResult(name, status, "detail", fix=fix, group=group)


@pytest.fixture(autouse=True)
def _nothing_runs(monkeypatch, tmp_path):
    """No fix reaches a shell or pkexec unless a test says so; no session.
    Loading the config moves ``SESSIONS_HOME_ROOT``: patched, so it is put
    back afterwards."""
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", tmp_path / "homes")
    def refuse(*_a, **_kw):
        raise AssertionError("must not run")
    monkeypatch.setattr(setup, "_shell", refuse)
    monkeypatch.setattr(elevate, "run_root", refuse)
    monkeypatch.setattr(runtime, "status", lambda: runtime.RuntimeStatus(False))


@pytest.fixture
def staged(monkeypatch, tmp_path):
    files = {k: tmp_path / "staged" / k for k in ("static", "owner", "modules")}
    monkeypatch.setattr(udev, "stage", lambda: files)
    return files


# -- doctor ----------------------------------------------------------------------

def test_doctor_groups_and_marks_root_fixes(monkeypatch):
    _checks(monkeypatch, _result("cdi", CDI_FIX),
            _result("web linger", "loginctl enable-linger", group=doctor.GROUP_WEB),
            _result("uhid", doctor.UDEV_FIX),
            _result("ntsync", "sudo modprobe ntsync && echo ntsync | sudo tee /x",
                    status=doctor.Status.INFO))
    groups = setup.doctor()
    assert [g["group"] for g in groups] == [doctor.GROUP_HOST, doctor.GROUP_WEB]
    roots = {c["name"]: (c["root"], c["status"]) for g in groups for c in g["checks"]}
    assert roots == {"cdi": (True, "WARN"), "uhid": (True, "WARN"),
                     "ntsync": (True, "INFO"), "web linger": (False, "WARN")}


def test_doctor_marks_the_rows_fix_all_handles_from_the_web(monkeypatch):
    _checks(monkeypatch, _result("cdi", CDI_FIX),
            _result("web linger", "loginctl enable-linger", group=doctor.GROUP_WEB),
            _result("web unit", doctor.WEB_ENABLE_FIX, group=doctor.GROUP_WEB),
            _result("desktop entries", doctor.DESKTOP_ENTRIES_FIX),
            _result("image", "podstage runtime build", status=doctor.Status.FAIL),
            _result("mixed", "sudo a | sudo b"),
            _result("fine", CDI_FIX, status=doctor.Status.OK))
    marked = {c["name"]: c["fix_all"] for g in setup.doctor() for c in g["checks"]}
    assert marked == {"cdi": True, "web linger": True, "web unit": False,
                      "desktop entries": False, "image": False, "mixed": False,
                      "fine": False}


def test_root_fix_without_runner_returns_the_commands(monkeypatch):
    _checks(monkeypatch, _result("cdi", CDI_FIX))
    assert setup.run_fix("cdi") == {"commands": [CDI_FIX], "needs_root": True}


def test_root_fix_with_runner_runs_the_shell_once(monkeypatch):
    _checks(monkeypatch, _result("cdi", CDI_FIX))
    seen = []
    out = setup.run_fix("cdi", root_runner=lambda shell: seen.append(shell) or (0, "ok"))
    assert seen == ["nvidia-ctk cdi generate --output=/etc/cdi/nvidia.yaml"]
    assert out == {"done": True, "output": "ok"}


def test_failed_root_fix_raises(monkeypatch):
    _checks(monkeypatch, _result("cdi", CDI_FIX))
    with pytest.raises(ActionError) as e:
        setup.run_fix("cdi", root_runner=lambda _s: (126, "authorization dismissed"))
    assert (e.value.code, e.value.detail) == ("fix_failed", "authorization dismissed")


def test_udev_fix_installs_the_staged_rules(monkeypatch, staged):
    _checks(monkeypatch, _result("uhid", doctor.UDEV_FIX))
    assert setup.run_fix("uhid") == {"commands": udev.install_commands(staged),
                                      "needs_root": True}
    seen = []
    setup.run_fix("uhid", root_runner=lambda shell: seen.append(shell) or (0, ""))
    assert seen == [udev.install_shell(staged)]


def test_mixed_pipeline_is_only_shown(monkeypatch):
    fix = "sudo modprobe ntsync && echo ntsync | sudo tee /etc/modules-load.d/ntsync.conf"
    _checks(monkeypatch, _result("ntsync", fix, status=doctor.Status.INFO))
    out = setup.run_fix("ntsync", root_runner=lambda _s: pytest.fail("ran"))
    assert out == {"commands": [fix], "needs_root": True}


def test_user_fix_runs_through_the_shell(monkeypatch):
    _checks(monkeypatch, _result("web linger", "loginctl enable-linger"))
    seen = []
    monkeypatch.setattr(setup, "_shell", lambda line: seen.append(line) or (0, ""))
    assert setup.run_fix("web linger")["done"] is True
    assert seen == ["loginctl enable-linger"]
    monkeypatch.setattr(setup, "_shell", lambda _line: (1, ""))
    with pytest.raises(ActionError) as e:
        setup.run_fix("web linger")
    assert (e.value.code, e.value.detail) == ("fix_failed", "exit code 1")


def test_ufw_fix_that_ran_is_recorded(monkeypatch):
    _checks(monkeypatch, _result("mdns firewall", "sudo ufw allow 5353/udp"))
    monkeypatch.setattr(doctor, "ufw_enabled", lambda: True)
    setup.run_fix("mdns firewall", root_runner=lambda _s: (0, ""))
    assert doctor._ufw_fix_state()["mdns firewall"] is True


def test_fix_refusals(monkeypatch):
    _checks(monkeypatch, _result("podman", "", status=doctor.Status.OK))
    with pytest.raises(NotFound):
        setup.run_fix("cdi")
    with pytest.raises(ActionError) as e:
        setup.run_fix("podman")
    assert (e.value.code, e.value.status) == ("nothing_to_fix", 409)
    with pytest.raises(FieldErrors):
        setup.run_fix("")


def test_image_fix_builds_in_process(monkeypatch):
    _checks(monkeypatch, _result("moonshine image", doctor.MOONSHINE_BUILD_FIX))
    built = []
    monkeypatch.setattr(runtime, "build_image",
                        lambda **kw: built.append(kw["backend"]) or "built")
    assert setup.run_fix("moonshine image") == {"done": True, "output": "built"}
    assert built == ["moonshine"]


def test_mark_applied_records_only_ufw_checks():
    setup.mark_applied("web firewall")
    assert doctor._ufw_fix_state()["web firewall"] == [f"{config.WEB_PORT}/tcp"]
    with pytest.raises(FieldErrors):
        setup.mark_applied("cdi")


def test_setup_plan_replaces_the_udev_fix_with_the_staged_install(monkeypatch, staged):
    _checks(monkeypatch, _result("uhid", doctor.UDEV_FIX), _result("cdi", CDI_FIX),
            _result("mdns firewall", "sudo ufw allow 5353/udp"))
    plan = setup.setup_plan(ensure_web=False)
    assert plan["commands"] == udev.install_commands(staged) + [
        CDI_FIX, "sudo ufw allow 5353/udp"]
    assert plan["ufw_checks"] == ["mdns firewall"] and plan["web"] is None
    assert plan["staged"] == {k: str(v) for k, v in staged.items()}


# -- settings --------------------------------------------------------------------

@pytest.mark.parametrize(("patch", "field"), [
    ({"guide_hold_ms": -1}, "guide_hold_ms"),
    ({"guide_hold_ms": 10001}, "guide_hold_ms"),
    ({"guide_hold_ms": True}, "guide_hold_ms"),
    ({"experimental": {"nope": True}}, "experimental.nope"),
    ({"experimental": {"hdr": "yes"}}, "experimental.hdr"),
    ({"web": {"port": 80}}, "web.port"),
    ({"web": {"bind": "0.0.0.0"}}, "web.bind"),
    ({"language": "fr"}, "language"),
    ({"perf_metrics": 1}, "perf_metrics"),
    ({"game_dirs": ["relative"]}, "game_dirs"),
    ({"sessions": []}, "sessions"),
])
def test_bad_settings_raise_and_write_nothing(patch, field):
    with pytest.raises(FieldErrors) as e:
        setup.update_settings(patch)
    assert field in e.value.fields
    assert not config.CONFIG_FILE.exists()


def test_valid_patch_is_written():
    out = setup.update_settings({"guide_hold_ms": 0, "mouse_keyboard": True,
                                 "experimental": {"hdr": True}, "language": "de",
                                 "game_dirs": ["/opt/games", "/opt/games"],
                                 "web": {"bind": "127.0.0.1", "port": 47801}})
    cfg = config.AppConfig.load(config.CONFIG_FILE)
    assert (cfg.guide_hold_ms, cfg.mouse_keyboard, cfg.language) == (0, True, "de")
    assert cfg.experimental == {"hdr": True} and cfg.game_dirs == ["/opt/games"]
    assert (cfg.web.bind, cfg.web.port) == ("127.0.0.1", 47801)
    assert out["restart"] == ["web.bind", "web.port"]
    assert out["experimental"] == {k: k == "hdr" for k in config.EXPERIMENTAL_FEATURES}


def test_unchanged_web_settings_need_no_restart():
    assert setup.update_settings({"web": {"port": config.WEB_PORT}})["restart"] == []


def test_web_port_in_a_sandbox_port_block_is_refused():
    config.update(lambda c: c.upsert(config.SessionConfig(name="deck", sunshine_port_base=47989)))
    with pytest.raises(FieldErrors) as e:
        setup.update_settings({"web": {"port": 47989}})
    assert "deck" in e.value.fields["web.port"]


def test_web_enabled_switches_the_unit(monkeypatch):
    from podstage.web import service
    calls = []
    monkeypatch.setattr(service, "disable", lambda: calls.append("disable"))
    setup.update_settings({"web": {"enabled": False}})
    assert calls == ["disable"]


def test_switching_access_requests_off_denies_the_pending_ones(monkeypatch):
    from podstage.web import auth
    req = auth.request_access("steamdeck", "192.0.2.20")
    setup.update_settings({"web": {"access_requests": True}})
    assert auth.poll_access(req["id"], req["poll"]) == {"state": "pending"}
    setup.update_settings({"web": {"access_requests": False}})
    assert auth.poll_access(req["id"], req["poll"]) == {"state": "denied"}


def test_settings_carry_the_retired_port_bases():
    """The web profile editor warns before it saves a retired base, like
    the desktop editor; the list is read-only here."""
    assert setup.settings()["retired_port_bases"] == []
    config.update(lambda c: setattr(c, "retired_port_bases", [48089, 48389]))
    assert setup.settings()["retired_port_bases"] == [48089, 48389]
    with pytest.raises(FieldErrors) as e:
        setup.update_settings({"retired_port_bases": []})
    assert "retired_port_bases" in e.value.fields


def test_settings_carry_web_access_requests(monkeypatch):
    from podstage.web import service
    monkeypatch.setattr(service, "enable", lambda: pytest.fail("no unit change"))
    monkeypatch.setattr(service, "disable", lambda: pytest.fail("no unit change"))
    assert setup.settings()["web"]["access_requests"] is True
    out = setup.update_settings({"web": {"access_requests": False}})
    assert out["web"]["access_requests"] is False and out["restart"] == []
    assert config.AppConfig.load(config.CONFIG_FILE).web.access_requests is False
    with pytest.raises(FieldErrors) as e:
        setup.update_settings({"web": {"access_requests": "no"}})
    assert "web.access_requests" in e.value.fields


def test_languages_follow_the_catalogs():
    assert set(setup.LANGUAGES) == {"auto", "en", *TABLES}


# -- images ------------------------------------------------------------------------

def test_build_image_hands_on_each_step(monkeypatch):
    step = runtime.BuildStep("img", 2, 9, "RUN make", False, 0.25)

    def build(**kw):
        kw["on_progress"](step)
        return "img built"

    monkeypatch.setattr(runtime, "build_image", build)
    seen = []
    assert setup.build_image("sunshine", seen.append) == "img built"
    assert seen == [{"image": "img", "index": 2, "total": 9, "text": "RUN make",
                     "cached": False, "fraction": 0.25}]


def test_build_image_refusals(monkeypatch):
    with pytest.raises(FieldErrors):
        setup.build_image("nope")

    def fail(**_kw):
        raise RuntimeError("podman build failed")

    monkeypatch.setattr(runtime, "build_image", fail)
    with pytest.raises(ActionError) as e:
        setup.build_image("sunshine")
    assert (e.value.code, e.value.detail) == ("build_failed", "podman build failed")


def test_prune_refuses_while_a_session_runs(monkeypatch):
    monkeypatch.setattr(runtime, "prune_stale_images", lambda: pytest.fail("pruned"))
    monkeypatch.setattr(runtime, "status", lambda: runtime.RuntimeStatus(True, client="deck"))
    with pytest.raises(ActionError) as e:
        setup.prune_images()
    assert e.value.code == "session_running"


# -- sandbox location ----------------------------------------------------------------

def test_move_home_root_refused_while_a_session_runs(monkeypatch, tmp_path):
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", tmp_path / "homes")
    monkeypatch.setattr(runtime, "status", lambda: runtime.RuntimeStatus(True, client="deck"))
    with pytest.raises(ActionError) as e:
        setup.move_home_root(str(tmp_path / "elsewhere"))
    assert (e.value.code, e.value.status) == ("session_running", 409)
    assert not (tmp_path / "elsewhere").exists()


def test_move_home_root_moves_the_sandboxes(monkeypatch, tmp_path):
    old = tmp_path / "homes"
    (old / "deck").mkdir(parents=True)
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", old)
    config.update(lambda c: setattr(c, "sessions_home_root", str(old)))
    new = tmp_path / "big" / "homes"
    assert setup.move_home_root(str(new)) == str(new)
    assert (new / "deck").is_dir()
    assert config.AppConfig.load(config.CONFIG_FILE).sessions_home_root == str(new)


def test_move_home_root_needs_an_absolute_path():
    with pytest.raises(FieldErrors):
        setup.move_home_root("homes")


# -- update ------------------------------------------------------------------------

def test_check_update(monkeypatch):
    info = update.UpdateInfo("0.8.0", "0.9.0", True, "https://github.com/x", False)
    monkeypatch.setattr(update, "check_latest", lambda: info)
    assert setup.check_update()["latest"] == "0.9.0"

    def offline():
        raise RuntimeError("update check failed: offline")

    monkeypatch.setattr(update, "check_latest", offline)
    with pytest.raises(ActionError) as e:
        setup.check_update()
    assert (e.value.code, e.value.status) == ("update_failed", 502)


# -- uninstall ---------------------------------------------------------------------

UDEV = teardown.Artifact("udev", "udev rules", True, "rules", root=True)


@pytest.fixture
def teardown_stub(monkeypatch):
    """An install with udev rules and an image; nothing is removed for
    real and no firewall is asked."""
    arts = [UDEV,
            teardown.Artifact("ports", "firewall stream and web ports", False, root=True),
            teardown.Artifact("mdns", "firewall mDNS service", False, root=True, shared=True),
            teardown.Artifact("cdi", "NVIDIA CDI spec", False, root=True, shared=True),
            teardown.Artifact("image", "runtime image", True)]
    calls = {}
    monkeypatch.setattr(teardown, "inventory", lambda: arts)
    monkeypatch.setattr(teardown, "_firewall_kind", lambda: None)
    monkeypatch.setattr(teardown, "leftovers", lambda include_shared=False: [UDEV])

    def remove(keep_sandboxes=False, *, root_ok=True):
        calls["remove"] = (keep_sandboxes, root_ok)
        return [("image", "removed")]

    monkeypatch.setattr(teardown, "remove_user_artifacts", remove)
    monkeypatch.setattr(elevate, "available", lambda: pytest.fail("asked for pkexec"))
    return calls


def test_uninstall_without_runner_returns_the_root_commands(teardown_stub):
    out = setup.uninstall(sandboxes=True, shared=False)
    assert out["commands"] == teardown.root_steps([UDEV, *teardown.inventory()[1:]])
    assert out["needs_root"] is True and out["leftovers"] == []
    assert out["results"] == [{"label": "image", "outcome": "removed"}]
    assert teardown_stub["remove"] == (False, False)


def test_uninstall_runs_the_root_steps_first(teardown_stub):
    seen = []
    out = setup.uninstall(sandboxes=False, shared=False,
                          root_runner=lambda shell: seen.append(shell) or (0, ""))
    assert seen == [" && ".join(teardown.root_steps(teardown.inventory()))]
    assert out["commands"] == [] and out["leftovers"] == ["udev rules"]
    assert teardown_stub["remove"] == (True, True)


def test_failed_root_steps_delete_nothing(teardown_stub):
    with pytest.raises(ActionError) as e:
        setup.uninstall(sandboxes=True, shared=False, root_runner=lambda _s: (126, ""))
    assert e.value.code == "root_failed" and "remove" not in teardown_stub


def test_check_order_is_group_order():
    """The CLI prints :func:`setup.doctor` flattened: that is ``run_all``'s
    order only while ``ALL_CHECKS`` lists its groups in ``GROUP_ORDER``."""
    ranks = [doctor.GROUP_ORDER.index(group) for _check, group in doctor.ALL_CHECKS]
    assert ranks == sorted(ranks)


def test_game_dirs_in_the_home_spelling_are_kept():
    """The desktop scan dialog stores folders in the home as ``~/...``; a
    settings patch resending the list must not refuse them."""
    setup.update_settings({"game_dirs": ["~/Games", "/opt/games"]})
    assert config.AppConfig.load(config.CONFIG_FILE).game_dirs == ["~/Games", "/opt/games"]


def test_a_new_hidden_game_dir_is_refused(tmp_path, monkeypatch):
    """A dot folder is no listable root; one the desktop already stored
    stays when the web resends the list."""
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    for patch in (["~/.hidden"], ["~/.hidden/Games"], [str(tmp_path / ".x/Games")]):
        with pytest.raises(FieldErrors) as e:
            setup.update_settings({"game_dirs": patch})
        assert "game_dirs" in e.value.fields
    config.update(lambda c: setattr(c, "game_dirs", ["~/.hidden"]))
    setup.update_settings({"game_dirs": ["~/.hidden", "~/Games"]})
    assert config.AppConfig.load(config.CONFIG_FILE).game_dirs == ["~/.hidden", "~/Games"]


def test_desktop_entries_fix_refreshes_in_process(monkeypatch):
    from podstage.core import desktop
    _checks(monkeypatch, _result("desktop entries", doctor.DESKTOP_ENTRIES_FIX))
    called = []
    monkeypatch.setattr(desktop, "refresh_entries", lambda: called.append(1) or [])
    assert setup.run_fix("desktop entries") == {"done": True, "output": ""}
    assert called == [1]


# -- fix all ---------------------------------------------------------------------

MODPROBE_FIX = "sudo modprobe ntsync"


def _nonce(script):
    return re.search(r"@@podstage-fix-(\w+) 0 ", script).group(1)


def _markers(script, *codes, outputs=()):
    """A runner answer with one marker per root item, in order."""
    nonce = _nonce(script)
    lines = []
    for i, rc in enumerate(codes):
        if i < len(outputs):
            lines.append(outputs[i])
        lines.append(f"@@podstage-fix-{nonce} {i} {rc}")
    return 0, "\n".join(lines)


def test_fix_all_one_root_run_with_markers(monkeypatch):
    _checks(monkeypatch, _result("cdi", CDI_FIX), _result("ntsync", MODPROBE_FIX))
    seen = []
    out = setup.fix_all(lambda shell: seen.append(shell) or _markers(shell, 0, 0))
    assert len(seen) == 1
    nonce = _nonce(seen[0])
    assert seen[0].splitlines() == [
        ('( nvidia-ctk cdi generate --output=/etc/cdi/nvidia.yaml ) 2>&1; '
         f"printf '\\n@@podstage-fix-{nonce} 0 %d\\n' \"$?\""),
        f"( modprobe ntsync ) 2>&1; printf '\\n@@podstage-fix-{nonce} 1 %d\\n' \"$?\""]
    assert out == {"done": ["cdi", "ntsync"], "failed": {}, "skipped": {}}


def test_fix_all_attributes_a_failed_root_item(monkeypatch):
    _checks(monkeypatch, _result("cdi", CDI_FIX), _result("ntsync", MODPROBE_FIX))
    out = setup.fix_all(lambda s: _markers(s, 0, 1, outputs=("", "no such module")))
    assert out["done"] == ["cdi"]
    assert out["failed"] == {"ntsync": "no such module"}


def test_fix_all_dismissed_marks_root_failed(monkeypatch):
    _checks(monkeypatch, _result("mdns firewall", "sudo ufw allow 5353/udp"),
            _result("ntsync", MODPROBE_FIX))
    monkeypatch.setattr(doctor, "ufw_enabled", lambda: True)
    monkeypatch.setattr(doctor, "record_ufw_fix",
                        lambda c: pytest.fail("recorded " + c))
    out = setup.fix_all(lambda _s: (126, "authorization dismissed"))
    assert out["done"] == []
    assert out["failed"] == {"mdns firewall": "authorization dismissed",
                             "ntsync": "authorization dismissed"}


def test_fix_all_runs_user_fixes_first_without_runner(monkeypatch):
    _checks(monkeypatch, _result("cdi", CDI_FIX),
            _result("web linger", "loginctl enable-linger", group=doctor.GROUP_WEB),
            _result("web service", doctor.WEB_ENABLE_FIX, group=doctor.GROUP_WEB),
            _result("desktop entries", doctor.DESKTOP_ENTRIES_FIX))
    from podstage.core import desktop
    from podstage.web import service
    order = []
    monkeypatch.setattr(service, "enable", lambda: order.append("web"))
    monkeypatch.setattr(desktop, "refresh_entries",
                        lambda: order.append("desktop") or [])

    def shell(line):
        order.append("shell " + line)
        return 0, ""

    def runner(line):
        order.append("root")
        return _markers(line, 0)

    out = setup.fix_all(runner, shell)
    assert order == ["shell loginctl enable-linger", "web", "desktop", "root"]
    assert sorted(out["done"]) == ["cdi", "desktop entries", "web linger", "web service"]
    assert out["failed"] == {}


def test_fix_all_skips_image_and_stale(monkeypatch):
    _checks(monkeypatch, _result("image", "podstage runtime build", status=doctor.Status.FAIL),
            _result("stale images", doctor.STALE_IMAGE_FIX),
            _result("ntsync", "sudo modprobe ntsync && echo ntsync | sudo tee /x"),
            _result("fine", "podstage runtime build", status=doctor.Status.OK))
    out = setup.fix_all(lambda _s: pytest.fail("ran"), lambda _s: pytest.fail("ran"))
    assert out["done"] == [] and out["failed"] == {}
    assert set(out["skipped"]) == {"image", "stale images", "ntsync"}


def test_fix_all_records_ufw_only_on_success(monkeypatch):
    _checks(monkeypatch, _result("mdns firewall", "sudo ufw allow 5353/udp"),
            _result("web firewall", "sudo ufw allow 47800/tcp"))
    monkeypatch.setattr(doctor, "ufw_enabled", lambda: True)
    recorded = []
    monkeypatch.setattr(doctor, "record_ufw_fix", recorded.append)
    setup.fix_all(lambda s: _markers(s, 0, 1))
    assert recorded == ["mdns firewall"]


def test_fix_all_udev_staged_once(monkeypatch, staged):
    _checks(monkeypatch, _result("uhid", doctor.UDEV_FIX),
            _result("udev rules", doctor.UDEV_FIX), _result("cdi", CDI_FIX))
    seen = []
    out = setup.fix_all(lambda shell: seen.append(shell) or _markers(shell, 0, 0))
    lines = seen[0].splitlines()
    assert len(lines) == 2
    assert udev.install_shell(staged) in lines[0]
    assert out["done"] == ["uhid", "udev rules", "cdi"]


def test_fix_all_without_runner_returns_the_root_shells(monkeypatch):
    _checks(monkeypatch, _result("cdi", CDI_FIX))
    out = setup.fix_all(None)
    assert out["done"] == []
    assert out["root_names"] == ["cdi"]
    assert out["root_shells"] == ["nvidia-ctk cdi generate --output=/etc/cdi/nvidia.yaml"]


def test_fix_all_without_runner_lists_the_root_commands(monkeypatch, staged):
    _checks(monkeypatch, _result("uhid", doctor.UDEV_FIX),
            _result("udev rules", doctor.UDEV_FIX), _result("cdi", CDI_FIX))
    out = setup.fix_all(None)
    assert out["root"] == [
        {"checks": ["uhid", "udev rules"], "commands": udev.install_commands(staged)},
        {"checks": ["cdi"], "commands": [CDI_FIX]}]


def test_fix_all_remote_skips_the_host_only_fixes(monkeypatch):
    _checks(monkeypatch, _result("web unit", doctor.WEB_ENABLE_FIX, group=doctor.GROUP_WEB),
            _result("desktop entries", doctor.DESKTOP_ENTRIES_FIX),
            _result("web linger", "loginctl enable-linger", group=doctor.GROUP_WEB))
    from podstage.core import desktop
    from podstage.web import service
    monkeypatch.setattr(service, "enable", lambda: pytest.fail("enable"))
    monkeypatch.setattr(desktop, "refresh_entries", lambda: pytest.fail("refresh"))
    ran = []
    out = setup.fix_all(None, lambda line: ran.append(line) or (0, ""), remote=True)
    assert ran == ["loginctl enable-linger"]
    assert out["done"] == ["web linger"]
    assert out["skipped"] == {"web unit": "run it on the host",
                              "desktop entries": "run it on the host"}


def test_fix_all_script_keeps_a_failed_items_stderr(monkeypatch, tmp_path):
    """The built script through a real sh with stub commands: the runner
    returns stdout then stderr, so an item's stderr must be merged before
    its marker."""
    bad = tmp_path / "bad"
    bad.write_text("#!/bin/sh\necho 'modprobe: FATAL' >&2\nexit 1\n")
    good = tmp_path / "good"
    good.write_text("#!/bin/sh\necho fine\n")
    for f in (bad, good):
        f.chmod(0o755)
    _checks(monkeypatch, _result("a", f"sudo {good}"), _result("b", f"sudo {bad}"))

    def runner(script):
        p = subprocess.run(["/bin/sh", "-c", script], check=False,
                           capture_output=True, text=True)
        return p.returncode, (p.stdout + p.stderr).strip()

    out = setup.fix_all(runner)
    assert out["done"] == ["a"]
    assert out["failed"] == {"b": "modprobe: FATAL"}


def test_fix_all_marker_survives_output_without_newline(monkeypatch, tmp_path):
    """A fix whose last output line has no newline: the marker still starts
    a line of its own, so the item counts as done with its exit code."""
    bare = tmp_path / "bare"
    bare.write_text("#!/bin/sh\nprintf 'loaded'\n")
    bare.chmod(0o755)
    _checks(monkeypatch, _result("a", f"sudo {bare}"), _result("b", f"sudo {bare}"))

    def runner(script):
        p = subprocess.run(["/bin/sh", "-c", script], check=False,
                           capture_output=True, text=True)
        return p.returncode, (p.stdout + p.stderr).strip()

    out = setup.fix_all(runner)
    assert out["done"] == ["a", "b"] and out["failed"] == {}


def test_fix_all_ignores_a_fix_printing_a_marker(monkeypatch):
    _checks(monkeypatch, _result("a", CDI_FIX))
    out = setup.fix_all(lambda _s: (0, "@@podstage-fix-0000 0 0"))
    assert out["done"] == [] and "a" in out["failed"]


def test_fix_all_rows_splits_like_fix_all(monkeypatch):
    rows = [_result("cdi", CDI_FIX), _result("linger", "loginctl enable-linger"),
            _result("image", "podstage runtime build", status=doctor.Status.FAIL),
            _result("ok", CDI_FIX, status=doctor.Status.OK),
            _result("mixed", "sudo a | sudo b"), _result("info", CDI_FIX,
                                                         status=doctor.Status.INFO)]
    user, root, skipped = setup.fix_all_rows(rows)
    assert [r.name for r in user] == ["linger"]
    assert [r.name for r in root] == ["cdi"]
    assert set(skipped) == {"image", "mixed"}
