from podstage import config
from podstage.core import doctor, runtime


def test_fw_range_covers_port():
    ranges = doctor._fw_open_ranges("1025-65535/tcp 5353/udp")
    assert doctor._fw_covered(47989, "tcp", ranges) is True   # inside the range
    assert doctor._fw_covered(48010, "tcp", ranges) is True
    assert doctor._fw_covered(5353, "udp", ranges) is True    # exact
    assert doctor._fw_covered(47998, "udp", ranges) is False  # udp not opened


def test_fw_exact_ports():
    ranges = doctor._fw_open_ranges("47989/tcp 48010/tcp")
    assert doctor._fw_covered(47989, "tcp", ranges) is True
    assert doctor._fw_covered(48000, "tcp", ranges) is False


def test_fw_empty_covers_nothing():
    ranges = doctor._fw_open_ranges("")
    assert doctor._fw_covered(47989, "tcp", ranges) is False


def test_fw_ignores_malformed_tokens():
    ranges = doctor._fw_open_ranges("garbage 80/tcp x-y/udp")
    assert doctor._fw_covered(80, "tcp", ranges) is True
    assert doctor._fw_covered(1234, "udp", ranges) is False


def test_stream_ports_default_base(tmp_path, monkeypatch):
    from podstage import config

    monkeypatch.setattr(config, "CONFIG_FILE", tmp_path / "missing.toml")
    assert doctor.stream_port_bases() == [47989]
    tcp, udp = doctor.stream_ports()
    assert tcp == [47984, 47989, 48010]
    assert udp == [47998, 47999, 48000, 48100, 48200]


def test_stream_ports_follow_custom_bases(tmp_path, monkeypatch):
    from podstage import config

    cfg = tmp_path / "config.toml"
    cfg.write_text('[[sessions]]\nname = "a"\nsunshine_port_base = 48989\n'
                   '[[sessions]]\nname = "b"\nsunshine_port_base = 47989\n')
    monkeypatch.setattr(config, "CONFIG_FILE", cfg)
    assert doctor.stream_port_bases() == [47989, 48989]
    tcp, udp = doctor.stream_ports()
    assert 48984 in tcp and 49010 in tcp   # shifted https/rtsp
    assert 48998 in udp and 49200 in udp   # shifted video / +2
    assert 47984 in tcp and 47998 in udp   # default base still covered


def test_stream_ports_unreadable_config_falls_back(tmp_path, monkeypatch):
    from podstage import config

    cfg = tmp_path / "config.toml"
    cfg.write_text("not [ valid toml")
    monkeypatch.setattr(config, "CONFIG_FILE", cfg)
    assert doctor.stream_port_bases() == [47989]


def test_stream_firewall_warns_on_closed_custom_ports(tmp_path, monkeypatch):
    """Default-base ports open in firewalld, but the profile uses a custom
    base: the check must warn about the SHIFTED ports and the fix must add
    only those."""
    from podstage import config

    cfg = tmp_path / "config.toml"
    cfg.write_text('[[sessions]]\nname = "a"\nsunshine_port_base = 48989\n')
    monkeypatch.setattr(config, "CONFIG_FILE", cfg)

    def fake_run(cmd, timeout=10):
        if "--state" in cmd:
            return 0, "running"
        if "--list-ports" in cmd:
            return 0, ("47984/tcp 47989/tcp 48010/tcp "
                       "47998/udp 47999/udp 48000/udp 48100/udp 48200/udp")
        return 1, "unexpected"

    monkeypatch.setattr(doctor, "_run", fake_run)
    res = doctor.check_stream_firewall()
    assert res.status is doctor.Status.WARN
    assert "48984/tcp" in res.detail and "49200/udp" in res.detail
    assert "--add-port=48984/tcp" in res.fix
    assert "--add-port=47984/tcp" not in res.fix  # already open


def test_stream_firewall_ok_names_custom_base(tmp_path, monkeypatch):
    from podstage import config

    cfg = tmp_path / "config.toml"
    cfg.write_text('[[sessions]]\nname = "a"\nsunshine_port_base = 48989\n')
    monkeypatch.setattr(config, "CONFIG_FILE", cfg)
    monkeypatch.setattr(doctor, "_run",
                        lambda cmd, timeout=10:
                        (0, "running") if "--state" in cmd
                        else (0, "1025-65535/tcp 1025-65535/udp"))
    res = doctor.check_stream_firewall()
    assert res.status is doctor.Status.OK
    assert "48989" in res.detail


def test_uhid_check_off_and_on(tmp_path, monkeypatch):
    from podstage import config

    # feature off (no config): informational OK
    monkeypatch.setattr(config, "CONFIG_FILE", tmp_path / "missing.toml")
    res = doctor.check_uhid()
    assert res.status is doctor.Status.OK and "not needed" in res.detail
    # feature on, /dev/uhid inaccessible: FAIL with the udev fix
    cfg = tmp_path / "config.toml"
    cfg.write_text("[experimental]\ngamepad_ds5 = true\n")
    monkeypatch.setattr(config, "CONFIG_FILE", cfg)
    monkeypatch.setattr(doctor.os, "access", lambda p, m: False)
    res = doctor.check_uhid()
    if res.status is doctor.Status.FAIL:
        assert "uhid" in res.detail
    else:  # host without /dev/uhid at all also FAILs; OK impossible here
        raise AssertionError(res)


def test_uhid_check_follows_a_pinned_playstation_pad(tmp_path, monkeypatch):
    from podstage import config

    # A profile that pins gamepad = ds4 needs the same uhid path as the
    # experimental ds5 switch; without it the pad silently never appears.
    cfg = tmp_path / "config.toml"
    cfg.write_text('[[sessions]]\nname = "a"\n[sessions.sunshine_extra]\n'
                   'gamepad = "ds4"\n')
    monkeypatch.setattr(config, "CONFIG_FILE", cfg)
    monkeypatch.setattr(doctor.os, "access", lambda p, m: False)

    res = doctor.check_uhid()

    assert res.status is doctor.Status.FAIL
    assert "uhid" in res.detail


def test_ntsync_check_is_informational(tmp_path, monkeypatch):
    node = tmp_path / "ntsync"
    monkeypatch.setattr(runtime, "NTSYNC_DEV", node)
    # kernel without ntsync: a fact, not a problem, and nothing to fix
    monkeypatch.setattr(doctor, "_run", lambda cmd, timeout=10: (1, ""))
    res = doctor.check_ntsync()
    assert res.status is doctor.Status.INFO and not res.fix
    # module shipped but not loaded: the fix is one modprobe
    monkeypatch.setattr(doctor, "_run",
                        lambda cmd, timeout=10: (0, "/lib/modules/x/ntsync.ko\n"))
    res = doctor.check_ntsync()
    assert res.status is doctor.Status.INFO and "modprobe ntsync" in res.fix
    # usable node
    node.write_text("")
    node.chmod(0o666)
    assert doctor.check_ntsync().status is doctor.Status.OK


def test_owner_rule_covers_uhid():
    from podstage.core import udev

    text = udev.owner_rule_text("someone")
    assert 'KERNEL=="uhid"' in text and 'OWNER="someone"' in text


def test_udev_check_fails_without_owner_rule(tmp_path, monkeypatch):
    from podstage.core import udev

    static = tmp_path / "99-podstage-virtual-inputs.rules"
    static.write_text(udev.STATIC_SRC.read_text())
    monkeypatch.setattr(udev, "STATIC_DEST", static)
    monkeypatch.setattr(udev, "OWNER_DEST", tmp_path / "71-missing.rules")
    result = doctor.check_udev_rules()
    assert result.status is doctor.Status.FAIL
    assert "owner" in result.detail.lower() or "71-" in result.detail


def test_udev_check_ok_with_both_rules(tmp_path, monkeypatch):
    import getpass

    from podstage.core import udev

    static = tmp_path / "99-podstage-virtual-inputs.rules"
    static.write_text(udev.STATIC_SRC.read_text())
    owner = tmp_path / "71-podstage-input-owner.rules"
    owner.write_text(udev.owner_rule_text(getpass.getuser()))
    monkeypatch.setattr(udev, "STATIC_DEST", static)
    monkeypatch.setattr(udev, "OWNER_DEST", owner)
    # The modules-load file belongs to the same install; without it cuse is
    # never loaded and the rule's /dev/cuse line has nothing to apply to.
    assert doctor.check_udev_rules().status is doctor.Status.WARN
    udev.MODULES_DEST.write_text(udev.MODULES_TEXT)
    assert doctor.check_udev_rules().status is doctor.Status.OK


def test_udev_check_flags_an_outdated_owner_rule(tmp_path, monkeypatch):
    """An owner rule from an older podstage still grants the user, so the
    OWNER check alone stays green while a device added since (/dev/cuse) is
    missing. The Setup page offers the install only on this row."""
    import getpass

    from podstage.core import udev

    static = tmp_path / "99-podstage-virtual-inputs.rules"
    static.write_text(udev.STATIC_SRC.read_text())
    owner = tmp_path / "71-podstage-input-owner.rules"
    current = udev.owner_rule_text(getpass.getuser())
    owner.write_text("\n".join(ln for ln in current.splitlines()
                                if "cuse" not in ln) + "\n")
    monkeypatch.setattr(udev, "STATIC_DEST", static)
    monkeypatch.setattr(udev, "OWNER_DEST", owner)
    udev.MODULES_DEST.write_text(udev.MODULES_TEXT)
    res = doctor.check_udev_rules()
    assert res.status is doctor.Status.WARN
    assert "outdated" in res.detail and res.fix == doctor.UDEV_FIX



def _installed_rules(tmp_path, monkeypatch, drop: str):
    """Shipped static rule and current owner rule, each without the rule
    lines containing ``drop``."""
    import getpass

    from podstage.core import udev

    def without(text):
        return "".join(ln + "\n" for ln in text.splitlines() if drop not in ln)

    static = tmp_path / "99-podstage-virtual-inputs.rules"
    static.write_text(without(udev.STATIC_SRC.read_text()))
    owner = tmp_path / "71-podstage-input-owner.rules"
    owner.write_text(without(udev.owner_rule_text(getpass.getuser())))
    monkeypatch.setattr(udev, "STATIC_DEST", static)
    monkeypatch.setattr(udev, "OWNER_DEST", owner)
    udev.MODULES_DEST.write_text(udev.MODULES_TEXT)
    return static, owner


def test_udev_check_fails_on_a_seat_rule_without_libvirtualhid(tmp_path, monkeypatch):
    """sunshine's libvirtualhid devices outside seat9 drive the desktop with
    the client's input. A rule from before the match must not pass."""
    _installed_rules(tmp_path, monkeypatch, drop="libvirtualhid")
    res = doctor.check_udev_rules()
    assert res.status is doctor.Status.FAIL
    assert "seat rule is outdated" in res.detail
    assert "libvirtualhid*" in res.detail
    assert res.fix == doctor.UDEV_FIX


def test_udev_check_fails_on_an_owner_rule_without_libvirtualhid(tmp_path, monkeypatch):
    from podstage.core import udev

    static, _ = _installed_rules(tmp_path, monkeypatch, drop="libvirtualhid")
    static.write_text(udev.STATIC_SRC.read_text())
    res = doctor.check_udev_rules()
    assert res.status is doctor.Status.FAIL
    assert "owner rule is outdated" in res.detail
    assert "libvirtualhid*" in res.detail
    assert res.fix == doctor.UDEV_FIX

# -- moonshine backend checks ------------------------------------------------
#
# Every backend is checked whether a profile uses it or not, so the answer to
# "can this machine do moonshine at all" is on screen before anyone picks it.
# Use decides SEVERITY only: an unused backend must never turn doctor red.

def _cfg_with(tmp_path, monkeypatch, body):
    cfg = tmp_path / "config.toml"
    cfg.write_text(body)
    monkeypatch.setattr(config, "CONFIG_FILE", cfg)
    return cfg


def test_configured_backends_reads_the_profiles(tmp_path, monkeypatch):
    _cfg_with(tmp_path, monkeypatch,
              '[[sessions]]\nname = "a"\n'
              '[[sessions]]\nname = "b"\nbackend = "moonshine"\n')
    assert doctor.configured_backends() == {"sunshine", "moonshine"}


def test_configured_backends_defaults_without_a_config(tmp_path, monkeypatch):
    monkeypatch.setattr(config, "CONFIG_FILE", tmp_path / "gone.toml")
    assert doctor.configured_backends() == {"sunshine"}


def test_avahi_is_not_required_for_a_moonshine_only_setup(tmp_path, monkeypatch):
    _cfg_with(tmp_path, monkeypatch,
              '[[sessions]]\nname = "b"\nbackend = "moonshine"\n')
    monkeypatch.setattr(doctor.shutil, "which", lambda _n: None)
    res = doctor.check_avahi()
    assert res.status is doctor.Status.OK
    assert "moonshine announces itself" in res.detail
    # With a sunshine profile in the mix the warning comes back.
    _cfg_with(tmp_path, monkeypatch,
              '[[sessions]]\nname = "a"\n'
              '[[sessions]]\nname = "b"\nbackend = "moonshine"\n')
    assert doctor.check_avahi().status is doctor.Status.WARN


# -- grouping ----------------------------------------------------------------

def test_by_group_follows_the_declared_order_and_drops_empties():
    def mk(name, group):
        return doctor.CheckResult(name, doctor.Status.OK, "", group=group)

    results = [mk("c", "moonshine"), mk("a", doctor.GROUP_HOST),
               mk("b", doctor.GROUP_STREAMING)]
    assert [g for g, _ in doctor.by_group(results)] == [
        doctor.GROUP_HOST, doctor.GROUP_STREAMING, "moonshine"]
    assert [r.name for _, rows in doctor.by_group(results) for r in rows] == \
        ["a", "b", "c"]


def test_base_image_row_says_why_it_is_there(tmp_path, monkeypatch):
    _cfg_with(tmp_path, monkeypatch,
              '[[sessions]]\nname = "b"\nbackend = "moonshine"\n')
    monkeypatch.setattr(doctor, "_run", lambda cmd, timeout=10: (0, "abc123"))
    monkeypatch.setattr(doctor.runtime, "image_is_stale",
                        lambda image="", backend=None: False)
    assert "base image for the moonshine backend" in doctor.check_image().detail
    # With a sunshine profile present it is just the streaming image again.
    _cfg_with(tmp_path, monkeypatch, '[[sessions]]\nname = "a"\n')
    assert "base image" not in doctor.check_image().detail


# -- both backends are always reported ---------------------------------------

def test_every_backend_group_is_reported_whatever_the_profiles_use(
        tmp_path, monkeypatch):
    _cfg_with(tmp_path, monkeypatch, '[[sessions]]\nname = "a"\n')
    monkeypatch.setattr(doctor, "_run", lambda cmd, timeout=10: (0, "x"))
    groups = {r.group for r in doctor.run_all()}
    assert groups == {doctor.GROUP_HOST, doctor.GROUP_STREAMING,
                      "sunshine", "moonshine", doctor.GROUP_WEB}


def test_an_unused_backend_never_produces_a_blocker(tmp_path, monkeypatch):
    """Otherwise `podstage doctor` would exit 1 on every install that simply
    does not use moonshine."""
    _cfg_with(tmp_path, monkeypatch, '[[sessions]]\nname = "a"\n')
    # Nothing built, no Vulkan encode reported: the worst case.
    monkeypatch.setattr(doctor, "_run",
                        lambda cmd, timeout=10:
                        (1, "") if "moonshine" in " ".join(cmd) else (0, ""))
    for res in (doctor.check_moonshine_image(), doctor.check_moonshine_gpu()):
        # Neutral, not green: "cannot run here" must not read as an all-clear.
        assert res.status is doctor.Status.INFO, res
        assert not res.fix
    assert "no profile uses it" in doctor.check_moonshine_image().detail


def test_the_same_gaps_block_once_a_profile_uses_the_backend(tmp_path, monkeypatch):
    _cfg_with(tmp_path, monkeypatch,
              '[[sessions]]\nname = "b"\nbackend = "moonshine"\n')
    monkeypatch.setattr(doctor, "_run",
                        lambda cmd, timeout=10:
                        (1, "") if "moonshine" in " ".join(cmd) else (0, ""))
    res = doctor.check_moonshine_image()
    assert res.status is doctor.Status.FAIL
    assert res.fix == doctor.MOONSHINE_BUILD_FIX


# -- the GPU gate ------------------------------------------------------------

_VULKANINFO = """
	VK_KHR_video_encode_av1                       : extension revision 1
	VK_KHR_video_encode_h264                      : extension revision 14
	VK_KHR_video_encode_h265                      : extension revision 14
		queueFlags = QUEUE_TRANSFER_BIT | QUEUE_VIDEO_ENCODE_BIT_KHR
"""


def test_vulkaninfo_probe_gets_no_display_access_nvidia(monkeypatch):
    # vulkaninfo's VK_KHR_display pass wakes disabled monitors through a real
    # /dev/nvidia-modeset; a /dev/null stand-in keeps the ICD from segfaulting
    # while enumerating zero displays.
    monkeypatch.setattr(doctor.runtime, "gpu_vendor", lambda: "nvidia")
    joined = " ".join(doctor._vulkaninfo_argv())
    assert "--device /dev/null:/dev/nvidia-modeset" in joined
    assert "--device /dev/nvidia-modeset" not in joined
    # CDI specs with major/minor override the --device stand-in, so the probe
    # masks the node from inside the container as well.
    assert "mount --bind /dev/null /dev/nvidia-modeset && exec /usr/sbin/vulkaninfo" in joined
    assert "--cap-add SYS_ADMIN" in joined


def test_vulkaninfo_probe_gets_no_display_access_mesa(monkeypatch):
    # Render nodes only: a card node would let VK_KHR_display probe the DRM
    # connectors, which wakes disabled monitors.
    monkeypatch.setattr(doctor.runtime, "gpu_vendor", lambda: "amd")
    monkeypatch.setattr(doctor.glob, "glob",
                        lambda p: ["/dev/dri/renderD128", "/dev/dri/renderD129"])
    joined = " ".join(doctor._vulkaninfo_argv())
    assert "--device /dev/dri/renderD128" in joined
    assert "--device /dev/dri/renderD129" in joined
    assert "--device /dev/dri " not in joined


def test_parse_video_encode_reads_queue_and_codecs():
    has_queue, codecs = doctor.parse_video_encode(_VULKANINFO)
    assert has_queue is True
    assert set(codecs) == {"H.264", "HEVC", "AV1"}


def test_parse_video_encode_on_a_gpu_without_an_encode_queue():
    # Decode-only extensions must not be mistaken for encode support.
    has_queue, codecs = doctor.parse_video_encode(
        "VK_KHR_video_decode_h264\nqueueFlags = QUEUE_GRAPHICS_BIT\n")
    assert has_queue is False and codecs == []


def test_gpu_gate_reports_the_codecs_it_found(tmp_path, monkeypatch):
    _cfg_with(tmp_path, monkeypatch,
              '[[sessions]]\nname = "b"\nbackend = "moonshine"\n')
    monkeypatch.setattr(doctor, "_run",
                        lambda cmd, timeout=10: (0, _VULKANINFO)
                        if "run" in cmd else (0, ""))
    res = doctor.check_moonshine_gpu()
    assert res.status is doctor.Status.OK
    assert "H.264" in res.detail and "AV1" in res.detail


def test_gpu_gate_is_a_hardware_fact_with_no_fix(tmp_path, monkeypatch):
    _cfg_with(tmp_path, monkeypatch,
              '[[sessions]]\nname = "b"\nbackend = "moonshine"\n')
    monkeypatch.setattr(doctor, "_run",
                        lambda cmd, timeout=10: (0, "no video here")
                        if "run" in cmd else (0, ""))
    res = doctor.check_moonshine_gpu()
    assert res.status is doctor.Status.FAIL
    assert not res.fix
    assert "sunshine backend is unaffected" in res.detail


def test_gpu_gate_needs_the_runtime_image_first(tmp_path, monkeypatch):
    _cfg_with(tmp_path, monkeypatch,
              '[[sessions]]\nname = "b"\nbackend = "moonshine"\n')
    monkeypatch.setattr(doctor, "_run", lambda cmd, timeout=10: (1, ""))
    res = doctor.check_moonshine_gpu()
    assert res.status is doctor.Status.OK
    assert "needs the runtime image" in res.detail


# -- what a config change can change -----------------------------------------

def test_config_signature_tracks_only_what_the_checks_read():
    from podstage.config import AppConfig, SessionConfig

    base = AppConfig(sessions=[SessionConfig(name="a")])
    same = AppConfig(sessions=[SessionConfig(name="a")], language="de",
                     preview_keep_last=False, mouse_keyboard=True)
    assert doctor.config_signature(base) == doctor.config_signature(same)

    for changed in (
        AppConfig(sessions=[SessionConfig(name="a", backend="moonshine")]),
        AppConfig(sessions=[SessionConfig(name="a", sunshine_port_base=48989)]),
        AppConfig(sessions=[SessionConfig(name="a"), SessionConfig(name="b")]),
        AppConfig(sessions=[SessionConfig(name="a")],
                  experimental={"gamepad_ds5": True}),
    ):
        assert doctor.config_signature(base) != doctor.config_signature(changed)


def test_info_rows_never_count_as_blockers_or_warnings(tmp_path, monkeypatch):
    """The CLI summary and the Setup headline both count FAIL and WARN; an
    unused backend must land outside both."""
    _cfg_with(tmp_path, monkeypatch, '[[sessions]]\nname = "a"\n')
    monkeypatch.setattr(doctor, "_run",
                        lambda cmd, timeout=10:
                        (1, "") if "moonshine" in " ".join(cmd) else (0, ""))
    results = doctor.run_all()
    info = [r for r in results if r.status is doctor.Status.INFO]
    assert info, "expected the unused backend to report neutrally"
    assert all(r.status is not doctor.Status.FAIL for r in info)
    assert all(r.status is not doctor.Status.WARN for r in info)


def test_one_crashing_check_does_not_take_the_report_down(monkeypatch):
    """The Setup page renders whatever run_all returns; an exception used to
    leave it with no rows at all and every other verdict hidden."""
    def boom():
        raise RuntimeError("podman went missing")

    monkeypatch.setattr(doctor, "ALL_CHECKS",
                        [(boom, doctor.GROUP_HOST),
                         (lambda: doctor.CheckResult("fine", doctor.Status.OK, ""),
                          doctor.GROUP_HOST)])
    results = doctor.run_all()
    assert [r.name for r in results] == ["boom", "fine"]
    assert results[0].status is doctor.Status.FAIL
    assert "podman went missing" in results[0].detail


# -- superseded podstage images --------------------------------------------
#
# doctor only classifies; the podman query and its parsing live in
# core/runtime.py and are tested there.


def test_stale_images_ok_when_none(monkeypatch):
    monkeypatch.setattr(runtime, "stale_images", list)
    r = doctor.check_stale_images()
    assert r.status is doctor.Status.OK
    assert r.fix == ""


def test_stale_images_warns_with_count_and_size(monkeypatch):
    monkeypatch.setattr(runtime, "stale_images",
                        lambda: [("88d7e7d3b25f", 4991143519),
                                 ("9fff1b96c6c0", 2671639042)])
    r = doctor.check_stale_images()
    assert r.status is doctor.Status.WARN
    assert "2" in r.detail
    assert "7.7 GB" in r.detail


def test_stale_images_fix_goes_through_the_guarded_cli(monkeypatch):
    """A raw `podman image rm` fails on images pinned by leftover buildah
    working containers, and a raw `-f` would kill a running session. The CLI
    command carries the guard."""
    monkeypatch.setattr(runtime, "stale_images",
                        lambda: [("88d7e7d3b25f", 4991143519)])
    assert doctor.check_stale_images().fix == "podstage runtime prune-images"


def test_stale_images_is_a_host_check(monkeypatch):
    monkeypatch.setattr(runtime, "stale_images", list)
    results = {r.name: r for r in doctor.run_all()}
    assert "stale images" in results
    assert results["stale images"].group == doctor.GROUP_HOST


def _ufw_machine(monkeypatch, tmp_path, rules_text, *, enabled=True,
                 conf_enabled="ENABLED=yes\n"):
    """Point doctor at a fake ufw with no firewalld in sight."""
    monkeypatch.setattr(doctor, "_run", lambda cmd, timeout=10:
                        (127, "firewall-cmd: not found"))
    monkeypatch.setattr(doctor.shutil, "which",
                        lambda name, path=None: None if name == "firewall-cmd"
                        else f"/usr/bin/{name}")
    conf = tmp_path / "ufw.conf"
    conf.write_text(conf_enabled)
    monkeypatch.setattr(doctor, "UFW_CONF", conf)
    rules = tmp_path / "user.rules"
    if rules_text is not None:
        rules.write_text(rules_text)
    monkeypatch.setattr(doctor, "UFW_USER_RULES", rules)
    assert doctor.ufw_enabled() is enabled


def test_stream_firewall_ufw_reports_missing_ports(monkeypatch, tmp_path):
    from podstage import config

    cfg = tmp_path / "config.toml"
    cfg.write_text('[[sessions]]\nname = "a"\n')
    monkeypatch.setattr(config, "CONFIG_FILE", cfg)
    _ufw_machine(monkeypatch, tmp_path,
                 "### RULES ###\n### END RULES ###\n")

    res = doctor.check_stream_firewall()

    assert res.status is doctor.Status.WARN
    assert "47984/tcp" in res.detail and "48200/udp" in res.detail
    assert "ufw allow 47984/tcp" in res.fix
    assert "firewall-cmd" not in res.fix


def test_stream_firewall_ufw_open_ports_are_ok(monkeypatch, tmp_path):
    from podstage import config

    cfg = tmp_path / "config.toml"
    cfg.write_text('[[sessions]]\nname = "a"\n')
    monkeypatch.setattr(config, "CONFIG_FILE", cfg)
    lines = []
    for port in (47984, 47989, 48010):
        lines.append(f"-A ufw-user-input -p tcp -m tcp --dport {port} -j ACCEPT")
    for port in (47998, 47999, 48000, 48100, 48200):
        lines.append(f"-A ufw-user-input -p udp -m udp --dport {port} -j ACCEPT")
    _ufw_machine(monkeypatch, tmp_path, "\n".join(lines) + "\n")

    res = doctor.check_stream_firewall()

    assert res.status is doctor.Status.OK
    assert "Moonlight stream ports open" in res.detail


def test_stream_firewall_ufw_takes_a_range_as_open(monkeypatch, tmp_path):
    from podstage import config

    cfg = tmp_path / "config.toml"
    cfg.write_text('[[sessions]]\nname = "a"\n')
    monkeypatch.setattr(config, "CONFIG_FILE", cfg)
    _ufw_machine(
        monkeypatch, tmp_path,
        "-A ufw-user-input -p tcp -m multiport --dports 47984,47989,48010 -j ACCEPT\n"
        "-A ufw-user-input -p udp -m udp --dport 47998:48200 -j ACCEPT\n")

    assert doctor.check_stream_firewall().status is doctor.Status.OK


def test_stream_firewall_ufw_unreadable_rules_warns(monkeypatch, tmp_path):
    _ufw_machine(monkeypatch, tmp_path, None)  # rule file never created

    res = doctor.check_stream_firewall()

    assert res.status is doctor.Status.WARN
    assert "not readable" in res.detail
    assert "ufw allow" in res.fix


def test_ufw_root_only_rules_report_the_fix_as_applied(monkeypatch, tmp_path):
    _ufw_machine(monkeypatch, tmp_path, None)  # rule file is root-only
    monkeypatch.setattr(config, "CONFIG_FILE", tmp_path / "config.toml")

    assert doctor.check_mdns().status is doctor.Status.WARN
    assert doctor.check_stream_firewall().status is doctor.Status.WARN

    doctor.record_ufw_fix("mdns firewall")
    doctor.record_ufw_fix("stream firewall")

    mdns = doctor.check_mdns()
    stream = doctor.check_stream_firewall()
    assert mdns.status is doctor.Status.OK
    assert "not verifiable without root" in mdns.detail
    assert stream.status is doctor.Status.OK
    assert "not verifiable without root" in stream.detail


def test_ufw_fix_record_covers_only_the_ports_it_opened(monkeypatch, tmp_path):
    _ufw_machine(monkeypatch, tmp_path, None)
    monkeypatch.setattr(config, "CONFIG_FILE", tmp_path / "config.toml")
    doctor.record_ufw_fix("stream firewall")
    tcp, udp = doctor.stream_ports()
    opened = [f"{p}/tcp" for p in tcp] + [f"{p}/udp" for p in udp]

    assert doctor._ufw_fix_recorded("stream firewall", opened)
    # a base port configured after the fix is a real gap, not a recorded one
    assert not doctor._ufw_fix_recorded("stream firewall",
                                        [*opened, "49000/tcp"])


def test_mdns_ufw_blocked_then_allowed(monkeypatch, tmp_path):
    _ufw_machine(monkeypatch, tmp_path, "### RULES ###\n### END RULES ###\n")
    res = doctor.check_mdns()
    assert res.status is doctor.Status.WARN
    assert res.fix == "sudo ufw allow 5353/udp"

    _ufw_machine(monkeypatch, tmp_path,
                 "-A ufw-user-input -p udp -m udp --dport 5353 -j ACCEPT\n")
    res = doctor.check_mdns()
    assert res.status is doctor.Status.OK


def test_firewalls_ok_with_no_host_firewall(monkeypatch, tmp_path):
    _ufw_machine(monkeypatch, tmp_path, "### RULES ###\n", enabled=False,
                 conf_enabled="ENABLED=no\n")
    assert doctor.check_mdns().status is doctor.Status.OK
    assert doctor.check_stream_firewall().status is doctor.Status.OK


def test_ufw_is_found_outside_the_user_path(monkeypatch, tmp_path):
    """Debian keeps ufw in /usr/sbin, which a login session does not have on
    PATH: without it the checks report no host firewall at all."""
    sbin = tmp_path / "usr-sbin"
    sbin.mkdir()
    binary = sbin / "ufw"
    binary.write_text("#!/bin/sh\n")
    binary.chmod(0o755)
    conf = tmp_path / "ufw.conf"
    conf.write_text("ENABLED=yes\n")
    monkeypatch.setattr(doctor, "UFW_CONF", conf)
    monkeypatch.setattr(doctor, "UFW_PATH_DIRS", (str(sbin),))
    monkeypatch.setenv("PATH", str(tmp_path / "nowhere"))

    assert doctor.ufw_enabled() is True


def test_stream_fix_lists_only_the_missing_ports(monkeypatch, tmp_path):
    cfg = tmp_path / "config.toml"
    cfg.write_text('[[sessions]]\nname = "a"\n')
    monkeypatch.setattr(config, "CONFIG_FILE", cfg)
    _ufw_machine(monkeypatch, tmp_path,
                 "-A ufw-user-input -p tcp -m tcp --dport 47984 -j ACCEPT\n")

    res = doctor.check_stream_firewall()

    assert "ufw allow 47984/tcp" not in res.fix   # already open
    assert "ufw allow 47989/tcp" in res.fix


# -- what a ufw rule actually proves -----------------------------------------
#
# A rule narrowed by source/interface/limit, or one that a blocking rule above
# it shadows, is no evidence that the port is reachable: ufw is first-match.

def _all_ports_rules(*, tcp_extra="", udp_extra="", restrict=""):
    """An ufw rule file allowing every default-base stream port."""
    lines = [f"-A ufw-user-input {restrict}-p tcp -m tcp --dport {port} -j ACCEPT"
             for port in (47984, 47989, 48010)]
    lines += [f"-A ufw-user-input {restrict}-p udp -m udp --dport {port} -j ACCEPT"
              for port in (47998, 47999, 48000, 48100, 48200)]
    return "\n".join(lines) + "\n" + tcp_extra + udp_extra


def test_stream_firewall_ufw_ignores_source_restricted_allows(monkeypatch,
                                                              tmp_path):
    _cfg_with(tmp_path, monkeypatch, '[[sessions]]\nname = "a"\n')
    _ufw_machine(monkeypatch, tmp_path,
                 _all_ports_rules(restrict="-s 192.168.1.0/24 "))

    res = doctor.check_stream_firewall()

    assert res.status is doctor.Status.WARN
    assert "47984/tcp" in res.detail and "48200/udp" in res.detail
    assert "ufw allow 47984/tcp" in res.fix


def test_stream_firewall_ufw_drop_before_accept_leaves_the_port_closed(
        monkeypatch, tmp_path):
    _cfg_with(tmp_path, monkeypatch, '[[sessions]]\nname = "a"\n')
    rules = ("-A ufw-user-input -p udp -m udp --dport 47998 -j DROP\n"
             + _all_ports_rules())
    _ufw_machine(monkeypatch, tmp_path, rules)

    res = doctor.check_stream_firewall()

    assert res.status is doctor.Status.WARN
    assert "47998/udp" in res.detail
    assert "47999/udp" not in res.detail   # the rest is still open
    assert "ufw allow 47998/udp" in res.fix


def test_stream_firewall_ufw_drop_after_accept_is_a_dead_rule(monkeypatch,
                                                             tmp_path):
    _cfg_with(tmp_path, monkeypatch, '[[sessions]]\nname = "a"\n')
    rules = (_all_ports_rules()
             + "-A ufw-user-input -p udp -m udp --dport 47998 -j DROP\n"
             + "-A ufw-user-input -p tcp -m tcp --dport 47989 -j REJECT\n")
    _ufw_machine(monkeypatch, tmp_path, rules)

    res = doctor.check_stream_firewall()

    assert res.status is doctor.Status.OK
    assert "Moonlight stream ports open" in res.detail


def test_stream_firewall_ufw_unrestricted_allows_are_open(monkeypatch, tmp_path):
    _cfg_with(tmp_path, monkeypatch, '[[sessions]]\nname = "a"\n')
    # The bare shape ufw itself writes for `ufw allow <port>`: no restriction,
    # so every stream port is covered.
    _ufw_machine(monkeypatch, tmp_path, _all_ports_rules())

    res = doctor.check_stream_firewall()

    assert res.status is doctor.Status.OK
    assert "Moonlight stream ports open" in res.detail


def test_firewalld_closed_ports_keep_the_historical_wording(monkeypatch,
                                                            tmp_path):
    """The firewalld detail string is pre-existing output: scripts and issue
    reports quote it, so it must not grow into "closed in firewalld"."""
    _cfg_with(tmp_path, monkeypatch, '[[sessions]]\nname = "a"\n')
    monkeypatch.setattr(doctor, "_run",
                        lambda cmd, timeout=10:
                        (0, "running") if "--state" in cmd
                        else (0, "47984/tcp"))

    res = doctor.check_stream_firewall()

    assert res.status is doctor.Status.WARN
    assert res.detail == (
        "closed: 47989/tcp, 48010/tcp, 47998/udp, 47999/udp, 48000/udp, "
        "48100/udp, 48200/udp. Moonlight may fail to pair/stream")


def test_ufw_closed_ports_say_which_firewall(monkeypatch, tmp_path):
    _cfg_with(tmp_path, monkeypatch, '[[sessions]]\nname = "a"\n')
    _ufw_machine(monkeypatch, tmp_path, "### RULES ###\n")

    res = doctor.check_stream_firewall()

    assert res.detail.startswith("closed in ufw: ")


def test_moonshine_sandbox_probe_runs_with_the_session_flags(tmp_path, monkeypatch):
    """moonshine refuses to start unless bwrap nests in the container, so the
    probe is only worth something under the flags a session gets."""
    monkeypatch.setattr(doctor, "configured_backends", lambda: {"moonshine"})
    monkeypatch.setattr(runtime, "gpu_vendor", lambda: "nvidia")
    profile = tmp_path / "seccomp.json"
    monkeypatch.setattr(runtime, "ensure_seccomp_profile", lambda: profile)
    spec_dir = tmp_path / "cdi"
    monkeypatch.setattr(runtime, "ensure_cdi_spec", lambda: spec_dir)
    seen: list[list[str]] = []

    def fake_run(cmd, timeout=10):
        seen.append(cmd)
        if cmd[:3] == ["podman", "image", "exists"]:
            return 0, ""
        return 0, "nested-ok\n"

    monkeypatch.setattr(doctor, "_run", fake_run)
    assert doctor.check_moonshine_sandbox().status is doctor.Status.OK
    probe = " ".join(seen[-1])
    assert "--security-opt unmask=/proc/*" in probe
    assert f"--security-opt seccomp={profile}" in probe
    assert "--userns=keep-id" in probe
    # NVIDIA's system spec mounts over /proc and alone fails the probe.
    assert probe.startswith(f"podman --cdi-spec-dir {spec_dir} run ")
    assert "--device nvidia.com/gpu=all" in probe

    monkeypatch.setattr(runtime, "ensure_cdi_spec", lambda: None)
    res = doctor.check_moonshine_sandbox()
    assert res.status is doctor.Status.FAIL
    assert runtime.CDI_DROPPED_HOOK in res.detail
    monkeypatch.setattr(runtime, "ensure_cdi_spec", lambda: spec_dir)

    monkeypatch.setattr(doctor, "_run", lambda cmd, timeout=10: (
        (0, "") if cmd[:3] == ["podman", "image", "exists"]
        else (1, "bwrap: Can't mount proc on /proc: Operation not permitted")))
    res = doctor.check_moonshine_sandbox()
    assert res.status is doctor.Status.FAIL
    assert "proc" in res.detail


def test_moonshine_cuse_check(tmp_path, monkeypatch):
    """Without /dev/cuse the stream still starts, only Steam Input loses its
    virtual controllers, so a gap is a warning and only for moonshine users."""
    node = tmp_path / "cuse"
    monkeypatch.setattr(doctor, "CUSE_DEV", node)
    sysdev = tmp_path / "sys-cuse"
    monkeypatch.setattr(doctor, "CUSE_SYS", sysdev)
    monkeypatch.setattr(doctor, "configured_backends", lambda: {"moonshine"})
    assert "modprobe cuse" in doctor.check_moonshine_cuse().fix
    node.write_text("")
    monkeypatch.setattr(doctor.os, "access", lambda p, m: False)
    # Module not loaded: the static node stays root-only whatever the rule says.
    res = doctor.check_moonshine_cuse()
    assert res.status is doctor.Status.WARN and res.fix == doctor.UDEV_FIX
    assert "module not loaded" in res.detail
    sysdev.mkdir()
    res = doctor.check_moonshine_cuse()
    assert res.status is doctor.Status.WARN and res.fix == doctor.UDEV_FIX
    assert "module" not in res.detail
    monkeypatch.setattr(doctor, "configured_backends", lambda: {"sunshine"})
    assert doctor.check_moonshine_cuse().status is doctor.Status.INFO
    monkeypatch.setattr(doctor.os, "access", lambda p, m: True)
    assert doctor.check_moonshine_cuse().status is doctor.Status.OK


# -- web service ---------------------------------------------------------------

_WEB_CHECKS = ("check_web_port", "check_web_firewall", "check_web_unit",
               "check_web_linger", "check_client_package")


def _web_on(tmp_path, monkeypatch, extra=""):
    _cfg_with(tmp_path, monkeypatch,
              '[[sessions]]\nname = "deck"\n' + extra + "[web]\nenabled = true\n")


def test_web_checks_are_info_while_the_service_is_off(tmp_path, monkeypatch):
    for body in ('[[sessions]]\nname = "deck"\n',
                 '[[sessions]]\nname = "deck"\n[web]\nenabled = false\n'):
        _cfg_with(tmp_path, monkeypatch, body)
        for name in _WEB_CHECKS:
            res = getattr(doctor, name)()
            assert res.status is doctor.Status.INFO, (name, res)
            assert res.detail == "web service off"
            assert not res.fix


def test_web_checks_run_in_their_own_group_last(tmp_path, monkeypatch):
    _cfg_with(tmp_path, monkeypatch, '[[sessions]]\nname = "a"\n')
    monkeypatch.setattr(doctor, "_run", lambda cmd, timeout=10: (0, "x"))
    results = doctor.run_all()
    assert doctor.GROUP_ORDER[-1] == doctor.GROUP_WEB == "web"
    assert {r.name for r in results if r.group == doctor.GROUP_WEB} == {
        "web port", "web firewall", "web unit", "web linger", "client package"}


def test_web_port_fails_inside_a_sandbox_port_block(tmp_path, monkeypatch):
    # base 47779: its rtsp port (+21) is 47800, the web service port
    _cfg_with(tmp_path, monkeypatch,
              '[[sessions]]\nname = "deck"\nsunshine_port_base = 47779\n'
              "[web]\nenabled = true\n")
    monkeypatch.setattr(doctor, "_port_free", lambda bind, port: True)
    res = doctor.check_web_port()
    assert res.status is doctor.Status.FAIL
    assert "deck" in res.detail and "47800" in res.detail


def test_web_port_free_or_held_by_our_unit(tmp_path, monkeypatch, web_service_calls):
    from podstage.web import service
    _web_on(tmp_path, monkeypatch)
    monkeypatch.setattr(doctor, "_port_free", lambda bind, port: True)
    assert doctor.check_web_port().status is doctor.Status.OK
    monkeypatch.setattr(doctor, "_port_free", lambda bind, port: False)
    # In use, no unit of ours: another program holds it.
    assert doctor.check_web_port().status is doctor.Status.WARN
    service.UNIT_FILE.parent.mkdir(parents=True)
    service.UNIT_FILE.write_text("[Service]\n")
    res = doctor.check_web_port()   # is-active answers 0: our unit runs
    assert res.status is doctor.Status.OK and service.UNIT_NAME in res.detail


def test_web_firewall_firewalld(tmp_path, monkeypatch):
    _web_on(tmp_path, monkeypatch)
    listed = {"ports": "47989/tcp"}
    monkeypatch.setattr(doctor, "_run", lambda cmd, timeout=10:
                        (0, "running") if "--state" in cmd else (0, listed["ports"]))
    res = doctor.check_web_firewall()
    assert res.status is doctor.Status.WARN and "47800/tcp" in res.detail
    assert res.fix == ("sudo firewall-cmd --permanent --add-port=47800/tcp"
                       " && sudo firewall-cmd --reload")
    listed["ports"] = "1025-65535/tcp"
    assert doctor.check_web_firewall().status is doctor.Status.OK


def test_web_firewall_ufw_and_loopback(tmp_path, monkeypatch):
    _web_on(tmp_path, monkeypatch)
    _ufw_machine(monkeypatch, tmp_path, "### RULES ###\n")
    res = doctor.check_web_firewall()
    assert res.status is doctor.Status.WARN and res.fix == "sudo ufw allow 47800/tcp"
    _ufw_machine(monkeypatch, tmp_path,
                 "-A ufw-user-input -p tcp -m tcp --dport 47800 -j ACCEPT\n")
    assert doctor.check_web_firewall().status is doctor.Status.OK
    # Root-only rule file: the record of podstage's own fix decides.
    (tmp_path / "user.rules").unlink()
    _ufw_machine(monkeypatch, tmp_path, None)
    assert doctor.check_web_firewall().status is doctor.Status.WARN
    doctor.record_ufw_fix("web firewall")
    assert doctor.check_web_firewall().status is doctor.Status.OK
    _cfg_with(tmp_path, monkeypatch,
              '[[sessions]]\nname = "deck"\n[web]\nenabled = true\nbind = "127.0.0.1"\n')
    res = doctor.check_web_firewall()
    assert res.status is doctor.Status.OK and "loopback" in res.detail


def test_web_unit_missing_stale_or_stopped(tmp_path, monkeypatch, web_service_calls):
    from podstage.web import service
    _web_on(tmp_path, monkeypatch)
    monkeypatch.setenv("APPIMAGE", "/opt/apps/podstage.AppImage")
    res = doctor.check_web_unit()
    assert res.status is doctor.Status.WARN and res.fix == "podstage web enable"
    service.enable()
    assert doctor.check_web_unit().status is doctor.Status.OK
    web_service_calls.reply = lambda argv: (3, "") if "is-active" in argv else (0, "")
    res = doctor.check_web_unit()
    assert res.status is doctor.Status.WARN and res.fix == "podstage web enable"
    web_service_calls.reply = lambda argv: (0, "")
    monkeypatch.setenv("APPIMAGE", "/opt/apps/podstage-new.AppImage")
    res = doctor.check_web_unit()
    assert res.status is doctor.Status.WARN and "another" in res.detail


def test_web_linger_warns_for_an_enabled_unit(tmp_path, monkeypatch, web_service_calls):
    from podstage.web import service
    _web_on(tmp_path, monkeypatch)
    web_service_calls.reply = lambda argv: (0, "Linger=no")
    # No unit yet: the unit check reports that, linger has nothing to keep.
    assert doctor.check_web_linger().status is doctor.Status.OK
    service.UNIT_FILE.parent.mkdir(parents=True)
    service.UNIT_FILE.write_text("[Service]\n")
    res = doctor.check_web_linger()
    assert res.status is doctor.Status.WARN and res.fix == "loginctl enable-linger"
    web_service_calls.reply = lambda argv: (0, "Linger=yes")
    assert doctor.check_web_linger().status is doctor.Status.OK


def test_client_package(tmp_path, monkeypatch):
    from podstage import __version__, resources
    from podstage.web import clientpkg
    _web_on(tmp_path, monkeypatch)
    for checkout, fix in ((True, "tools/build_appimage.sh"), (False, "podstage web fetch-client")):
        monkeypatch.setattr(resources, "IS_CHECKOUT", checkout)
        res = doctor.check_client_package()
        assert res.status is doctor.Status.WARN and res.fix == fix
        assert res.detail == "no client package: clients cannot install or update from this host"
    clientpkg.FETCH_DIR.mkdir(parents=True)
    (clientpkg.FETCH_DIR / clientpkg.asset_name(__version__)).write_bytes(b"pkg")
    res = doctor.check_client_package()
    assert res.status is doctor.Status.OK and not res.fix
    assert res.detail == f"{__version__} (fetched release)"


def test_config_signature_tracks_the_web_settings():
    from podstage.config import AppConfig, WebConfig
    base = AppConfig()
    for web in (WebConfig(enabled=True), WebConfig(bind="127.0.0.1"), WebConfig(port=47801)):
        assert doctor.config_signature(base) != doctor.config_signature(AppConfig(web=web))


# -- taken-over games ---------------------------------------------------------

import os

import test_hostshortcuts
from test_hostshortcuts import APPID, _config_vdf, _record, _write

from podstage.core import games, hostshortcuts, steam, takeover

fake_host = test_hostshortcuts.fake_host   # the fixture, under its name


def _taken(host, tmp_path, monkeypatch, **sc_kw):
    """A sandbox holding the entry takeover.build makes for the fixture's
    shortcut. Nothing reaches the real host: root passed explicitly, hit
    scan and pgrep stubbed."""
    monkeypatch.setattr(runtime, "image_label", lambda image, label: "x")
    monkeypatch.setattr(games, "host_lock_hits", lambda gs, *a: [])
    _write(host, _record(host))
    [sh] = hostshortcuts.read_host_shortcuts(host.steam).items
    sc = config.SessionConfig(name="deck", home=str(tmp_path / "sandboxes/deck"),
                              library_rw=True, **sc_kw)
    (sc.home_dir() / ".local/share/Steam/compatibilitytools.d"
     / "GE-Proton-Example").mkdir(parents=True)
    t = takeover.build(sc, sh)
    assert t.entry is not None
    sc.games.append(t.entry)
    return sc, t.entry


def _problems(sc, host, **kw):
    kw.setdefault("app", config.AppConfig())
    return doctor.game_problems(sc, steam_root=host.steam, **kw)


def test_doctor_taken_over_game_is_clean(fake_host, tmp_path, monkeypatch):
    sc, _g = _taken(fake_host, tmp_path, monkeypatch)
    assert _problems(sc, fake_host) == []
    assert doctor.game_notes(sc, steam_root=fake_host.steam) == []


def test_doctor_shared_prefix_missing(fake_host, tmp_path, monkeypatch):
    sc, g = _taken(fake_host, tmp_path, monkeypatch)
    data = fake_host.steam / f"steamapps/compatdata/{APPID}"
    (data / "pfx").rmdir()
    assert _problems(sc, fake_host) == [
        f"{g.id}: shared prefix {data} is missing or has no pfx/"]
    # A prefix folder gone altogether is the existing "folder missing" line only.
    data.rmdir()
    assert _problems(sc, fake_host) == [f"{g.id}: folder missing ({data})"]


def test_doctor_shared_prefix_no_host_lock(fake_host, tmp_path, monkeypatch):
    sc, g = _taken(fake_host, tmp_path, monkeypatch)
    g.host_lock = ""
    assert _problems(sc, fake_host) == [
        (f"{g.id}: shared prefix without host_lock, only the prefix check "
        "guards it")]


def test_doctor_host_tool_missing(fake_host, tmp_path, monkeypatch):
    sc, g = _taken(fake_host, tmp_path, monkeypatch)
    (fake_host.steam / "compatibilitytools.d/GE-Proton-Example").rmdir()
    assert (f"{g.id}: compat tool GE-Proton-Example is not on the host"
            in _problems(sc, fake_host))


def test_doctor_shortcut_gone_and_tool_drift(fake_host, tmp_path, monkeypatch):
    sc, g = _taken(fake_host, tmp_path, monkeypatch)
    (fake_host.steam / "compatibilitytools.d/GE-Proton-Other").mkdir()
    (fake_host.steam / "config/config.vdf").write_text(
        _config_vdf({"0": "proton_experimental", str(APPID): "GE-Proton-Other"}))
    assert _problems(sc, fake_host) == [
        (f"{g.id}: the desktop runs it with GE-Proton-Other, the entry with "
        "GE-Proton-Example; Proton converts the prefix at every side switch")]
    _write(fake_host)
    assert _problems(sc, fake_host) == []
    assert doctor.game_notes(sc, steam_root=fake_host.steam) == [
        f"{g.id}: desktop shortcut {APPID} is gone"]


def test_doctor_official_tool_overlay(fake_host, tmp_path, monkeypatch):
    sc, g = _taken(fake_host, tmp_path, monkeypatch)
    g.compat_tool = "proton_experimental"
    assert _problems(sc, fake_host) == [
        (f"{g.id}: the desktop runs it with GE-Proton-Example, the entry with "
        "proton_experimental; Proton converts the prefix at every side switch")]
    sc.library_rw = False
    assert (f"{g.id}: official Proton in an overlay sandbox, switch the "
            "sandbox to library_rw" in _problems(sc, fake_host))


def test_doctor_own_file_states(fake_host, tmp_path, monkeypatch):
    sc, g = _taken(fake_host, tmp_path, monkeypatch)
    ini = fake_host.real / "mods/ExampleList/profiles/Default/gameprefs.ini"
    g.own_files = [str(ini)]
    assert _problems(sc, fake_host) == [
        f"{g.id}: own file {ini} is missing on the desktop"]
    ini.parent.mkdir(parents=True)
    ini.write_text("")
    assert _problems(sc, fake_host) == []
    assert doctor.game_notes(sc, steam_root=fake_host.steam) == [
        f"{g.id}: own copy of {ini} is made at the next session start"]
    ini.unlink()
    ini.mkdir()
    assert _problems(sc, fake_host) == [
        (f"{g.id}: own file {ini} is a link or a folder on the desktop, the "
         "session uses the desktop's")]
    g.own_files = [str(tmp_path / "elsewhere.ini")]
    assert any("not in a folder the session shares live" in p
               for p in _problems(sc, fake_host))


def test_doctor_home_link_clash(fake_host, tmp_path, monkeypatch):
    sc, g = _taken(fake_host, tmp_path, monkeypatch)
    monkeypatch.setattr(games, "home_link_problem", lambda: "clash")
    assert _problems(sc, fake_host) == ["clash"]
    sc.games[:] = [x for x in sc.games if x is not g]
    sc.games.append(config.GameEntry(id="plain", name="P", kind="native",
                                     target=str(tmp_path)))
    assert "clash" not in _problems(sc, fake_host)


def _same_account(host, tmp_path, monkeypatch):
    sc, g = _taken(host, tmp_path, monkeypatch)
    state = sc.home_dir() / ".local/share/Steam"
    (state / "config").mkdir(parents=True)
    (state / "userdata/1").mkdir(parents=True)
    test_hostshortcuts._login(state, (test_hostshortcuts.STEAMID, True))
    return sc, g


def test_doctor_same_account_setting(fake_host, tmp_path, monkeypatch):
    sc, _g = _same_account(fake_host, tmp_path, monkeypatch)
    assert _problems(sc, fake_host) == []
    off = config.AppConfig(close_desktop_steam=False)
    assert _problems(sc, fake_host, app=off) == [
        ("close_desktop_steam is off and host and sandbox use the same Steam "
        "account; taken-over games are refused at session start")]
    # Running: the setting line is the one report of this fact.
    monkeypatch.setattr(steam, "pgrep_steam", lambda: "1 /desktop/steamwebhelper")
    assert len(_problems(sc, fake_host, app=off, running=True)) == 1


def test_doctor_live_conflicts(fake_host, tmp_path, monkeypatch):
    sc, g = _same_account(fake_host, tmp_path, monkeypatch)
    monkeypatch.setattr(steam, "pgrep_steam", lambda: "1 /desktop/steamwebhelper")
    assert _problems(sc, fake_host) == []
    assert _problems(sc, fake_host, running=True) == [
        ("desktop Steam runs with the sandbox's account; desktop game starts "
        "die until it restarts")]
    # A prefix hit stays the "running on the desktop" line, once.
    hit = games.LockHit(g, 42, "x", "prefix")
    monkeypatch.setattr(games, "host_lock_hits", lambda gs, *a: [hit])
    out = _problems(sc, fake_host, running=True)
    assert [p for p in out if "running on the desktop" in p] == [
        f"{g.id}: running on the desktop (pid 42)"]
    assert len(out) == 2


def test_doctor_check_games_passes_running_state(fake_host, tmp_path, monkeypatch):
    sc, _g = _same_account(fake_host, tmp_path, monkeypatch)
    seen = []
    monkeypatch.setattr(config.AppConfig, "load",
                        classmethod(lambda cls, p: config.AppConfig(sessions=[sc])))
    monkeypatch.setattr(runtime, "status",
                        lambda: runtime.RuntimeStatus(True, client="deck"))
    monkeypatch.setattr(doctor, "game_problems",
                        lambda s, **kw: seen.append(kw["running"]) or [])
    assert doctor.check_games().status != doctor.Status.WARN
    assert seen == [True]


def test_doctor_sandbox_own_prefix(fake_host, tmp_path, monkeypatch):
    sc, g = _taken(fake_host, tmp_path, monkeypatch)
    appid = games.shortcut_appid(g)
    games.stamp_own_prefixes(sc.home_dir(), sc.games)  # session start
    (sc.home_dir() / f".local/share/Steam/steamapps/compatdata/{appid}/pfx"
     ).mkdir(parents=True)
    assert _problems(sc, fake_host) == [
        (f"{g.id}: the sandbox ran its own prefix (compatdata/{appid}/pfx) "
         "after the takeover, Steam did not use the shared prefix")]


def test_doctor_own_prefix_from_before_the_takeover(fake_host, tmp_path,
                                                    monkeypatch):
    # A refilled entry that ran before keeps its prefix: a note, no problem.
    sc, g = _taken(fake_host, tmp_path, monkeypatch)
    appid = games.shortcut_appid(g)
    pfx = sc.home_dir() / f".local/share/Steam/steamapps/compatdata/{appid}/pfx"
    pfx.mkdir(parents=True)
    (pfx / "user.reg").write_text("earlier runs")
    os.utime(pfx / "user.reg", (1_000_000_000, 1_000_000_000))
    note = (f"{g.id}: compatdata/{appid}/pfx is left from before the "
            "takeover and unused; it holds the sandbox's earlier saves")
    for _start in range(2):
        assert _problems(sc, fake_host) == []
        assert doctor.game_notes(sc, steam_root=fake_host.steam) == [note]
        games.stamp_own_prefixes(sc.home_dir(), sc.games)
    (pfx / "user.reg").write_text("ran again")
    assert _problems(sc, fake_host) == [
        (f"{g.id}: the sandbox ran its own prefix (compatdata/{appid}/pfx) "
         "after the takeover, Steam did not use the shared prefix")]


# -- desktop entries -------------------------------------------------------

def _entries(tmp_path, monkeypatch, autostart=None, menu=None, current=None):
    from podstage.core import desktop
    auto, men = tmp_path / "autostart.desktop", tmp_path / "menu.desktop"
    for path, target in ((auto, autostart), (men, menu)):
        if target is not None:
            path.write_text(f'[Desktop Entry]\nExec="{target}"\n')
    monkeypatch.setattr(desktop, "AUTOSTART_FILE", auto)
    monkeypatch.setattr(desktop, "MENU_FILE", men)
    monkeypatch.setattr(desktop, "_launcher", lambda: current)


def test_desktop_entries_ok_without_entries(tmp_path, monkeypatch):
    _entries(tmp_path, monkeypatch, current=tmp_path / "now.AppImage")
    assert doctor.check_desktop_entries().status is doctor.Status.OK


def test_desktop_entries_ok_for_this_install(tmp_path, monkeypatch):
    now = tmp_path / "now.AppImage"
    now.write_text("")
    _entries(tmp_path, monkeypatch, autostart=now, menu=now, current=now)
    r = doctor.check_desktop_entries()
    assert r.status is doctor.Status.OK
    assert str(now) in r.detail


def test_desktop_entries_warn_on_missing_file(tmp_path, monkeypatch):
    gone = tmp_path / "gone.AppImage"
    _entries(tmp_path, monkeypatch, autostart=gone, current=tmp_path / "now")
    r = doctor.check_desktop_entries()
    assert r.status is doctor.Status.WARN
    assert f"autostart starts {gone}, which is gone" == r.detail
    assert r.fix == doctor.DESKTOP_ENTRIES_FIX


def test_desktop_entries_info_for_another_install(tmp_path, monkeypatch):
    other = tmp_path / "other.AppImage"
    other.write_text("")
    _entries(tmp_path, monkeypatch, menu=other, current=tmp_path / "now")
    r = doctor.check_desktop_entries()
    assert r.status is doctor.Status.INFO
    assert str(other) in r.detail
    assert r.fix == ""
