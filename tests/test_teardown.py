"""Tests for the detection-based uninstall."""

import json
from pathlib import Path

import pytest

from podstage import config
from podstage.core import desktop, doctor, runtime, teardown, udev


def _fake_system(monkeypatch, tmp_path: Path, *, udev_present=True, ports=None,
                 mdns=False, cdi=False, image=False, integration=False):
    # conftest already redirects the desktop paths into tmp_path
    monkeypatch.setattr(desktop, "_refresh_menu", lambda: None)
    if integration:
        desktop.MENU_FILE.parent.mkdir(parents=True)
        desktop.MENU_FILE.write_text("[Desktop Entry]\n")
        desktop.ICON_DEST.parent.mkdir(parents=True)
        desktop.ICON_DEST.write_text("<svg/>")
    monkeypatch.setattr(udev, "STATIC_DEST", tmp_path / "99.rules")
    monkeypatch.setattr(udev, "OWNER_DEST", tmp_path / "71.rules")
    if udev_present:
        (tmp_path / "99.rules").write_text("x")
    cdi_spec = tmp_path / "nvidia.yaml"
    if cdi:
        cdi_spec.write_text("x")
    monkeypatch.setattr(teardown, "CDI_SPEC", cdi_spec)
    monkeypatch.setattr(teardown, "_firewall_kind", lambda: "firewalld")
    monkeypatch.setattr(teardown, "_open_ports", lambda: ports or [])
    monkeypatch.setattr(teardown, "_mdns_allowed", lambda: mdns)
    monkeypatch.setattr(teardown, "_image_present", lambda: image)
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", tmp_path / "homes")
    monkeypatch.setattr(config, "DATA_DIR", tmp_path / "data")
    monkeypatch.setattr(config, "CONFIG_DIR", tmp_path / "cfg")


def test_inventory_detects_and_classifies(monkeypatch, tmp_path):
    _fake_system(monkeypatch, tmp_path, udev_present=True,
                 ports=["47989/tcp"], mdns=True, cdi=True, image=True)
    arts = {a.key: a for a in teardown.inventory()}
    assert arts["udev"].present and arts["udev"].root and not arts["udev"].shared
    assert arts["ports"].present and arts["ports"].detail == "47989/tcp"
    assert arts["mdns"].shared and arts["cdi"].shared  # other software's too
    assert arts["image"].present
    assert not arts["sandboxes"].present  # no homes dir
    assert not arts["data"].present and not arts["config"].present


def test_inventory_names_save_snapshots_in_runtime_data(monkeypatch, tmp_path):
    _fake_system(monkeypatch, tmp_path)
    (tmp_path / "data").mkdir()
    monkeypatch.setattr(config, "SAVES_ROOT", tmp_path / "data/saves")
    assert "save sync" not in {a.key: a for a in teardown.inventory()}["data"].detail
    (tmp_path / "data/saves").mkdir()
    assert "save sync snapshots" in {a.key: a for a in teardown.inventory()}["data"].detail


def test_inventory_mentions_own_copies(monkeypatch, tmp_path):
    _fake_system(monkeypatch, tmp_path)
    (tmp_path / "data").mkdir()
    monkeypatch.setattr(config, "OWN_ROOT", tmp_path / "data/own")
    assert "own copies" not in {a.key: a for a in teardown.inventory()}["data"].detail
    (tmp_path / "data/own").mkdir()
    assert "own copies" in {a.key: a for a in teardown.inventory()}["data"].detail


def test_root_steps_keep_shared_by_default(monkeypatch, tmp_path):
    _fake_system(monkeypatch, tmp_path, udev_present=True,
                 ports=["47989/tcp", "48000/udp"], mdns=True, cdi=True)
    arts = teardown.inventory()
    steps = teardown.root_steps(arts)
    joined = " && ".join(steps)
    assert "rm -f" in steps[0] and "99.rules" in steps[0]
    assert str(udev.MODULES_DEST) in steps[0]
    assert "udevadm control --reload" in steps
    assert udev.TRIGGER_STATIC in steps
    assert "--sysname-match=cuse" in udev.TRIGGER_STATIC
    assert "--remove-port=47989/tcp --remove-port=48000/udp" in joined
    assert joined.count("firewall-cmd --reload") == 1
    # shared artifacts stay
    assert "mdns" not in joined and "nvidia.yaml" not in joined
    # ... unless explicitly included
    all_steps = " && ".join(teardown.root_steps(arts, include_shared=True))
    assert "--remove-service=mdns" in all_steps and "nvidia.yaml" in all_steps


def test_root_steps_empty_when_nothing_installed(monkeypatch, tmp_path):
    _fake_system(monkeypatch, tmp_path, udev_present=False)
    assert teardown.root_steps(teardown.inventory()) == []


def test_remove_user_artifacts(monkeypatch, tmp_path):
    _fake_system(monkeypatch, tmp_path, udev_present=False)
    (tmp_path / "homes/deck/.local").mkdir(parents=True)
    (tmp_path / "data/overlays").mkdir(parents=True)
    (tmp_path / "cfg").mkdir()
    monkeypatch.setattr(teardown.runtime, "stop", lambda: False)

    results = dict(teardown.remove_user_artifacts())

    assert results["sandbox deck"] == "removed"
    assert not (tmp_path / "homes").exists()  # root removed once empty
    assert not (tmp_path / "data").exists()
    assert not (tmp_path / "cfg").exists()
    assert not teardown.leftovers()


def test_remove_keeps_sandboxes_on_request(monkeypatch, tmp_path):
    _fake_system(monkeypatch, tmp_path, udev_present=False)
    box = tmp_path / "homes/deck"
    box.mkdir(parents=True)
    monkeypatch.setattr(teardown.runtime, "stop", lambda: False)

    teardown.remove_user_artifacts(keep_sandboxes=True)

    assert box.exists()
    left = teardown.leftovers()
    assert [a.key for a in left] == ["sandboxes"]


def _data_dir_with_homes(monkeypatch, tmp_path) -> tuple[Path, Path, Path]:
    """The non-checkout layout: homes/ and the overlays inside DATA_DIR,
    next to other runtime state. Returns (data, box, overlay upper)."""
    _fake_system(monkeypatch, tmp_path, udev_present=False)
    data = tmp_path / "data"
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", data / "homes")
    monkeypatch.setattr(teardown.runtime, "stop", lambda: False)
    box = data / "homes/deck"
    (box / ".local/share/Steam").mkdir(parents=True)
    (box / ".local/share/Steam/config.vdf").write_text("login")
    upper, _ = config.overlay_dirs(box, Path("/srv/library/steamapps"))
    upper.mkdir(parents=True)
    (upper / "patched.bin").write_text("x")
    orphan = data / "overlays/0123456789ab/lib-x/upper"
    orphan.mkdir(parents=True)
    for d in ("saves/deck/g1", "own/deck/g1", "art/deck", "runtime"):
        (data / d).mkdir(parents=True)
        (data / d / "f").write_text("x")
    (data / "ufw-fix.json").write_text("{}")
    return data, box, upper


def test_keep_sandboxes_survive_inside_data_dir(monkeypatch, tmp_path):
    data, box, upper = _data_dir_with_homes(monkeypatch, tmp_path)
    assert {a.key: a for a in teardown.inventory()}["data"].present

    results = dict(teardown.remove_user_artifacts(keep_sandboxes=True))

    assert (box / ".local/share/Steam/config.vdf").read_text() == "login"
    assert (upper / "patched.bin").exists()
    assert sorted(p.name for p in data.iterdir()) == ["homes", "overlays"]
    assert [p.name for p in (data / "overlays").iterdir()] == [
        config.overlay_root(box).name]  # an orphaned overlay goes
    assert results["runtime data"].startswith("removed; kept the sandboxes in ")
    assert str(data / "homes") in results["runtime data"]
    assert [a.key for a in teardown.leftovers()] == ["sandboxes"]


def test_keep_sandboxes_survive_a_symlinked_data_path(monkeypatch, tmp_path):
    data, box, _ = _data_dir_with_homes(monkeypatch, tmp_path)
    link = tmp_path / "link"
    link.symlink_to(tmp_path)
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", link / "data/homes")

    teardown.remove_user_artifacts(keep_sandboxes=True)

    assert (box / ".local/share/Steam/config.vdf").exists()
    assert not (data / "saves").exists()


def test_uninstall_without_keep_still_removes_the_data_dir(monkeypatch, tmp_path):
    data, _, _ = _data_dir_with_homes(monkeypatch, tmp_path)

    results = dict(teardown.remove_user_artifacts())

    assert results["sandbox deck"] == "removed"
    assert results["runtime data"] == "removed"
    assert not data.exists()


def test_undeletable_data_is_reported(monkeypatch, tmp_path):
    data, box, _ = _data_dir_with_homes(monkeypatch, tmp_path)
    tries = []

    def run(cmd, timeout=15):
        tries.append(cmd[-1])
        return 1, ""
    monkeypatch.setattr(teardown, "_run", run)
    real_rmtree = teardown.shutil.rmtree

    def rmtree(path, ignore_errors=False):
        if Path(path).name != "saves":  # stands in for sub-UID owned files
            real_rmtree(path, ignore_errors=ignore_errors)
    monkeypatch.setattr(teardown.shutil, "rmtree", rmtree)

    results = dict(teardown.remove_user_artifacts(keep_sandboxes=True))

    assert tries == [str(data / "saves")]  # the user namespace was tried first
    assert results["runtime data"].startswith(f"could not delete {data / 'saves'}")
    assert box.exists()
    assert "data" in {a.key for a in teardown.leftovers()}


def test_homes_root_holding_the_data_dir_keeps_it(monkeypatch, tmp_path):
    _fake_system(monkeypatch, tmp_path, udev_present=False)
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", tmp_path)
    monkeypatch.setattr(teardown.runtime, "stop", lambda: False)
    (tmp_path / "data/x").mkdir(parents=True)

    results = dict(teardown.remove_user_artifacts(keep_sandboxes=True))

    assert (tmp_path / "data/x").exists()
    assert results["runtime data"] == f"kept the sandboxes in {tmp_path}"


def test_desktop_integration_is_detected_and_removed(monkeypatch, tmp_path):
    _fake_system(monkeypatch, tmp_path, udev_present=False, integration=True)
    monkeypatch.setattr(teardown.runtime, "stop", lambda: False)
    art = {a.key: a for a in teardown.inventory()}["desktop"]
    assert art.present and not art.root and not art.shared
    assert "podstage.desktop" in art.detail

    results = dict(teardown.remove_user_artifacts())

    assert results["desktop integration"] == "removed menu entry, icon"
    assert not desktop.MENU_FILE.exists() and not desktop.ICON_DEST.exists()
    assert not teardown.leftovers()


def test_leftovers_exclude_shared_by_default(monkeypatch, tmp_path):
    _fake_system(monkeypatch, tmp_path, udev_present=False, mdns=True, cdi=True)
    assert teardown.leftovers() == []
    assert {a.key for a in teardown.leftovers(include_shared=True)} == {"mdns", "cdi"}


def test_root_steps_remove_ufw_rules(monkeypatch, tmp_path):
    _fake_system(monkeypatch, tmp_path, udev_present=False,
                 ports=["47989/tcp", "48000/udp"], mdns=True)
    monkeypatch.setattr(teardown, "_firewall_kind", lambda: "ufw")
    arts = teardown.inventory()

    joined = " && ".join(teardown.root_steps(arts, include_shared=True))

    assert "ufw delete allow 47989/tcp" in joined
    assert "ufw delete allow 48000/udp" in joined
    assert "ufw delete allow 5353/udp" in joined
    assert "firewall-cmd" not in joined  # never mix the two


def _ufw_host(monkeypatch, tmp_path: Path, *, rules_text, state=None):
    """A ufw host with a throwaway ownership record and rule file.

    ``rules_text=None`` models the root-only rule file an unprivileged
    uninstall cannot read; ``state=None`` models an install that never ran a
    ufw fix.
    """
    state_file = tmp_path / "ufw-fix.json"
    if state is not None:
        state_file.write_text(json.dumps(state))
    monkeypatch.setattr(doctor, "UFW_FIX_STATE", state_file)
    rules = tmp_path / "user.rules"
    if rules_text is not None:
        rules.write_text(rules_text)
    monkeypatch.setattr(doctor, "UFW_USER_RULES", rules)
    cfg = tmp_path / "config.toml"
    cfg.write_text('[[sessions]]\nname = "a"\n')
    monkeypatch.setattr(config, "CONFIG_FILE", cfg)
    monkeypatch.setattr(teardown, "_firewall_kind", lambda: "ufw")
    monkeypatch.setattr(udev, "STATIC_DEST", tmp_path / "99.rules")
    monkeypatch.setattr(udev, "OWNER_DEST", tmp_path / "71.rules")
    monkeypatch.setattr(teardown, "CDI_SPEC", tmp_path / "nvidia.yaml")
    monkeypatch.setattr(teardown, "_image_present", lambda: False)
    monkeypatch.setattr(desktop, "installed_paths", list)
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", tmp_path / "homes")
    monkeypatch.setattr(config, "DATA_DIR", tmp_path / "data")
    monkeypatch.setattr(config, "CONFIG_DIR", tmp_path / "cfg")


def _ufw_steps(monkeypatch, tmp_path, *, rules_text, state=None) -> str:
    _ufw_host(monkeypatch, tmp_path, rules_text=rules_text, state=state)
    return " && ".join(
        teardown.root_steps(teardown.inventory(), include_shared=True))


def test_ufw_artifacts_come_from_the_record(monkeypatch, tmp_path):
    # Ownership comes from the record, so the recorded ports are what uninstall
    # may delete; the rule file only says whether they are still there.
    _ufw_host(monkeypatch, tmp_path,
              rules_text=(
                  "-A ufw-user-input -p tcp -m tcp --dport 47989 -j ACCEPT\n"
                  "-A ufw-user-input -p udp -m udp --dport 47998:48000 -j ACCEPT\n"
                  "-A ufw-user-input -p udp -m udp --dport 5353 -j ACCEPT\n"),
              state={"stream firewall": ["47989/tcp"], "mdns firewall": True})

    arts = {a.key: a for a in teardown.inventory()}

    # only the exact single-port rule counts as still present
    assert arts["ports"].detail == "47989/tcp"
    assert arts["mdns"].present


def test_ufw_root_only_rules_use_the_record(monkeypatch, tmp_path):
    # /etc/ufw/user.rules is 0640 root:root on Arch, Debian and Ubuntu, so an
    # unprivileged uninstall cannot see a single rule. The record podstage
    # keeps is what decides ownership; the delete lines come from it.
    joined = _ufw_steps(monkeypatch, tmp_path, rules_text=None,
                        state={"stream firewall": ["47989/tcp", "48000/udp"],
                               "mdns firewall": True})

    assert "ufw delete allow 47989/tcp" in joined
    assert "ufw delete allow 48000/udp" in joined
    assert "ufw delete allow 5353/udp" in joined


def test_ufw_uninstall_keeps_rules_podstage_never_applied(monkeypatch, tmp_path):
    # No record at all: podstage applied nothing, so a stream-port allow in the
    # rule file (if it could even be read) is not podstage's to delete.
    joined = _ufw_steps(monkeypatch, tmp_path, rules_text=None, state={})

    assert "ufw delete allow" not in joined


def test_ufw_uninstall_deletes_only_the_recorded_ports(monkeypatch, tmp_path):
    joined = _ufw_steps(monkeypatch, tmp_path, rules_text=None,
                        state={"stream firewall": ["47989/tcp", "48000/udp"]})

    deletes = sorted(part.split("ufw delete allow ")[1]
                     for part in joined.split(" && ")
                     if "ufw delete allow" in part)
    assert deletes == ["47989/tcp", "48000/udp"]


def test_ufw_uninstall_never_deletes_the_users_own_allow(monkeypatch, tmp_path):
    # The user opened another stream port themselves; it matches a stream port
    # and the rule file is readable, but the record does not own it.
    joined = _ufw_steps(
        monkeypatch, tmp_path,
        rules_text=(
            "-A ufw-user-input -p tcp -m tcp --dport 47989 -j ACCEPT\n"
            "-A ufw-user-input -p udp -m udp --dport 48100 -j ACCEPT\n"),
        state={"stream firewall": ["47989/tcp"]})

    assert "ufw delete allow 47989/tcp" in joined
    assert "48100/udp" not in joined


def test_uninstall_plans_the_root_steps_before_deleting_the_record(
        monkeypatch, tmp_path):
    # The ufw fix record lives in DATA_DIR and the port bases in CONFIG_DIR, so
    # a plan taken after their removal cannot name a single rule: deleting first
    # leaves the firewall rules behind while claiming there were none.
    data = tmp_path / "data"
    data.mkdir()
    _ufw_host(monkeypatch, tmp_path, rules_text=None, state=None)
    monkeypatch.setattr(doctor, "UFW_FIX_STATE", data / "ufw-fix.json")
    (data / "ufw-fix.json").write_text(
        json.dumps({"stream firewall": ["47989/tcp"]}))
    monkeypatch.setattr(runtime, "stop", lambda *a, **k: False)
    monkeypatch.setattr(desktop, "remove_all", list)

    steps, _ = teardown.uninstall()

    assert "ufw delete allow 47989/tcp" in " && ".join(steps)
    assert not data.exists()  # the record is gone, the plan is not


def test_uninstall_deletes_nothing_when_the_guard_refuses(monkeypatch, tmp_path):
    # A removal that cannot be finished must not start: the GUI refuses to
    # uninstall without pkexec, and an abort after the user-level removal would
    # already have destroyed the data and config the root steps clean up.
    data = tmp_path / "data"
    data.mkdir()
    _ufw_host(monkeypatch, tmp_path, rules_text=None, state=None)
    monkeypatch.setattr(doctor, "UFW_FIX_STATE", data / "ufw-fix.json")
    (data / "ufw-fix.json").write_text(
        json.dumps({"stream firewall": ["47989/tcp"]}))
    monkeypatch.setattr(runtime, "stop", lambda *a, **k: False)
    monkeypatch.setattr(desktop, "remove_all", list)

    def refuse(steps: list[str]) -> None:
        raise RuntimeError("pkexec is missing")

    with pytest.raises(RuntimeError):
        teardown.uninstall(guard=refuse)

    assert data.exists() and (data / "ufw-fix.json").exists()


def test_ufw_uninstall_mdns_is_only_deleted_when_recorded(monkeypatch, tmp_path):
    rules = "-A ufw-user-input -p udp -m udp --dport 5353 -j ACCEPT\n"
    # The user's own mDNS allow, nothing recorded: keep it.
    assert "5353/udp" not in _ufw_steps(monkeypatch, tmp_path,
                                        rules_text=rules, state={})
    # podstage recorded it and the rule is still there: delete it.
    recorded = _ufw_steps(monkeypatch, tmp_path, rules_text=rules,
                          state={"mdns firewall": True})
    assert "ufw delete allow 5353/udp" in recorded
    # Recorded fix, root-only rule file: the record is all we have to go on.
    unreadable = _ufw_steps(monkeypatch, tmp_path, rules_text=None,
                            state={"mdns firewall": True})
    assert "ufw delete allow 5353/udp" in unreadable


def test_web_unit_is_inventoried_and_removed(monkeypatch, tmp_path, web_service_calls):
    from podstage.web import service
    _fake_system(monkeypatch, tmp_path, udev_present=False)
    monkeypatch.setattr(teardown.runtime, "stop", lambda: False)
    assert not {a.key: a for a in teardown.inventory()}["web"].present
    service.UNIT_FILE.parent.mkdir(parents=True)
    service.UNIT_FILE.write_text("[Service]\n")
    art = {a.key: a for a in teardown.inventory()}["web"]
    assert art.present and not art.root and not art.shared
    assert service.UNIT_NAME in art.detail

    results = dict(teardown.remove_user_artifacts())

    assert results["web service unit"] == "removed"
    assert ["systemctl", "--user", "disable", "--now", service.UNIT_NAME] \
        in web_service_calls.calls
    assert not service.UNIT_FILE.exists()
    assert not teardown.leftovers()


def test_web_unit_removal_failure_is_reported(monkeypatch, tmp_path, web_service_calls):
    from podstage.web import service
    _fake_system(monkeypatch, tmp_path, udev_present=False)
    monkeypatch.setattr(teardown.runtime, "stop", lambda: False)
    service.UNIT_FILE.parent.mkdir(parents=True)
    service.UNIT_FILE.write_text("[Service]\n")
    web_service_calls.reply = lambda argv: (1, "Failed to connect to bus")

    results = dict(teardown.remove_user_artifacts())

    assert "Failed to connect to bus" in results["web service unit"]


def test_firewalld_uninstall_closes_the_web_port(monkeypatch, tmp_path):
    """The web firewall fix opens it like the stream ports; uninstall closes
    it the same way, from the exact token."""
    real_open_ports = teardown._open_ports
    _fake_system(monkeypatch, tmp_path, udev_present=False)
    monkeypatch.setattr(teardown, "_open_ports", real_open_ports)
    cfg = tmp_path / "config.toml"
    cfg.write_text('[[sessions]]\nname = "a"\n[web]\nenabled = true\nport = 47801\n')
    monkeypatch.setattr(config, "CONFIG_FILE", cfg)
    monkeypatch.setattr(teardown, "_run", lambda cmd, timeout=15:
                        (0, "47989/tcp 47801/tcp 47800/tcp"))

    arts = {a.key: a for a in teardown.inventory()}
    assert arts["ports"].detail.split() == ["47989/tcp", "47801/tcp"]
    assert "--remove-port=47801/tcp" in " ".join(teardown.root_steps(list(arts.values())))


def test_ufw_uninstall_closes_the_recorded_web_port(monkeypatch, tmp_path):
    joined = _ufw_steps(monkeypatch, tmp_path, rules_text=None,
                        state={"stream firewall": ["47989/tcp"],
                               "web firewall": ["47800/tcp"]})
    assert "ufw delete allow 47800/tcp" in joined and "ufw delete allow 47989/tcp" in joined
    # Readable rule file: deleted only while the exact rule is still there.
    readable = _ufw_steps(monkeypatch, tmp_path,
                          rules_text="-A ufw-user-input -p tcp -m tcp --dport 47800 -j ACCEPT\n",
                          state={"web firewall": ["47800/tcp"]})
    assert "ufw delete allow 47800/tcp" in readable
    # Never recorded: the user's own allow stays.
    assert "47800" not in _ufw_steps(
        monkeypatch, tmp_path,
        rules_text="-A ufw-user-input -p tcp -m tcp --dport 47800 -j ACCEPT\n", state={})
