"""Tests for the rootless podman-run builder."""

import json
import os
from pathlib import Path

import pytest

from podstage import config, resources
from podstage.core import backends, locks, provisioner, runtime

LIBS = [Path("/tmp/lib-a/steamapps"), Path("/tmp/lib-b/steamapps")]
# Before conftest stubs it for every test: the probe binds real host ports.
REAL_BUSY_PORTS = runtime.busy_ports
REAL_CONTAINER_STATE = runtime._container_state
REAL_CONTAINER_RUNNING = runtime._container_running


def _opts(**kw):
    defaults = {"home_dir": Path("/tmp/home-x"), "client": "deck"}
    defaults.update(kw)
    return runtime.RuntimeOptions(**defaults)


def test_run_args_core_flags():
    args = runtime.podman_run_args(_opts(), library_paths=LIBS)
    joined = " ".join(args)
    # The hard-won flags — each one fixed a real failure mode.
    assert "--shm-size=1g" in args          # CEF renderer crash loop
    assert "/dev/nvidia-modeset" in joined  # CDI gap → vulkan_make_output
    assert "--network host" in joined
    assert "label=disable" in joined
    assert "-v /tmp/home-x:/home/player" in joined
    assert args[-1] == runtime.DEFAULT_IMAGE


def test_run_args_rootless_input_flags():
    joined = " ".join(runtime.podman_run_args(_opts(), library_paths=LIBS))
    assert "--userns=keep-id" in joined            # the whole access model
    assert "--tz local" in joined                  # container clock follows the host
    assert "--device /dev/uinput" in joined        # REAL uinput → Steam Input works
    assert "-v /dev/input:/dev/input" in joined
    assert "-v /run/udev:/run/udev:ro" in joined   # udev DB for enumeration
    # Rootful-era flags must be gone: no devices cgroup, groups don't map.
    assert "sudo" not in joined
    assert "--group-add" not in joined
    assert "device-cgroup-rule" not in joined
    assert "/dev/uhid" not in joined               # DS5/uhid emulation dropped


def test_rootless_hotplug_env():
    env = runtime.container_env(_opts(), LIBS)
    assert env["PS_FAKE_UDEV"] == "1"                 # compositor via seat-shim monitor
    assert env["SDL_JOYSTICK_DISABLE_UDEV"] == "1"    # Steam/SDL inotify fallback


def test_run_args_attach_vs_detach():
    assert "-it" in runtime.podman_run_args(_opts(attach=True), library_paths=LIBS)
    assert "-d" in runtime.podman_run_args(_opts(attach=False), library_paths=LIBS)


def test_container_env_compat_mounts_and_forwards(monkeypatch):
    monkeypatch.setenv("PS_STEAM_FLAGS", "-gamepadui -cef-enable-debugging")
    env = runtime.container_env(_opts(app="123", resolution="1920x1080@60"), LIBS)
    assert env["STEAM_COMPAT_MOUNTS"] == f"{LIBS[0]}:{LIBS[1]}"
    assert env["PS_APP"] == "123"
    assert env["PS_RESOLUTION"] == "1920x1080@60"
    assert env["PS_STEAM_FLAGS"] == "-gamepadui -cef-enable-debugging"
    assert env["PS_MOUSE_INPUT"] == "disabled"  # gamepad-only decision
    assert "PS_SEAT_NAME" not in env  # only forwarded when set


def test_explicit_env_overrides_win():
    env = runtime.container_env(_opts(env={"PS_MOUSE_INPUT": "enabled"}), LIBS)
    assert env["PS_MOUSE_INPUT"] == "enabled"


def test_desktop_mode_flips_pointer_defaults():
    env = runtime.container_env(_opts(mode="desktop"), LIBS)
    assert env["PS_MODE"] == "desktop"
    assert env["PS_MOUSE_INPUT"] == "enabled"   # pointer is the point here
    assert env["PS_SHOW_CURSOR"] == "1"


def test_desktop_mode_respects_explicit_pointer_overrides():
    env = runtime.container_env(
        _opts(mode="desktop", env={"PS_MOUSE_INPUT": "disabled", "PS_SHOW_CURSOR": "0"}), LIBS)
    assert env["PS_MOUSE_INPUT"] == "disabled"
    assert env["PS_SHOW_CURSOR"] == "0"


def test_gamescope_wsi_disabled_by_default():
    # GE/CachyOS-Proton hang on a blocking Zenity box without this.
    assert runtime.container_env(_opts(), LIBS)["DISABLE_GAMESCOPE_WSI"] == "1"


def test_gamescope_wsi_can_be_reenabled():
    env = runtime.container_env(_opts(env={"PS_GAMESCOPE_WSI": "enabled"}), LIBS)
    assert "DISABLE_GAMESCOPE_WSI" not in env


def test_sunshine_extra_env_format():
    assert runtime.sunshine_extra_env(
        {"nvenc_preset": "4", "nvenc_twopass": "full_res"}
    ) == "nvenc_preset = 4;nvenc_twopass = full_res"


def test_sunshine_extra_forwarded_into_container_env():
    opts = _opts(env={"PS_SUNSHINE_EXTRA": "nvenc_preset = 4"})
    env = runtime.container_env(opts, LIBS)
    assert env["PS_SUNSHINE_EXTRA"] == "nvenc_preset = 4"


def test_sunshine_extra_absent_by_default(monkeypatch):
    monkeypatch.delenv("PS_SUNSHINE_EXTRA", raising=False)
    env = runtime.container_env(_opts(), LIBS)
    assert "PS_SUNSHINE_EXTRA" not in env


def test_gpu_vendor_env_override(monkeypatch):
    monkeypatch.setenv("PS_GPU_VENDOR", "amd")
    assert runtime.gpu_vendor() == "amd"
    monkeypatch.setenv("PS_GPU_VENDOR", "nvidia")
    assert runtime.gpu_vendor() == "nvidia"
    monkeypatch.setenv("PS_GPU_VENDOR", "intel")
    assert runtime.gpu_vendor() == "intel"


def test_mesa_flags_use_dri_without_nvidia_bits():
    # AMD and Intel (experimental) share the Mesa path: /dev/dri, no CDI,
    # no host NVIDIA lib mounts.
    for vendor in runtime.MESA_VENDORS:
        flags = " ".join(runtime.container_flags(LIBS, Path("/tmp/home-x"), vendor=vendor))
        assert "--device /dev/dri" in flags
        assert "nvidia" not in flags
        assert "/usr/lib32" not in flags


def test_nvidia_flags_keep_cdi_and_modeset():
    flags = " ".join(runtime.container_flags(LIBS, Path("/tmp/home-x"), vendor="nvidia"))
    assert "nvidia.com/gpu=all" in flags
    assert "/dev/nvidia-modeset" in flags


def test_encoder_env_follows_vendor():
    assert runtime.container_env(_opts(), LIBS, vendor="amd")["PS_ENCODER"] == "vaapi"
    assert runtime.container_env(_opts(), LIBS, vendor="intel")["PS_ENCODER"] == "vaapi"
    assert runtime.container_env(_opts(), LIBS, vendor="nvidia")["PS_ENCODER"] == "nvenc"


def test_web_credentials_default_to_per_install_random(monkeypatch):
    monkeypatch.delenv("PS_WEB_USER", raising=False)
    monkeypatch.delenv("PS_WEB_PASS", raising=False)
    env = runtime.container_env(_opts(), LIBS)
    env2 = runtime.container_env(_opts(), LIBS)
    assert env["PS_WEB_PASS"] != "podstage"       # the old fixed default is gone
    assert env["PS_WEB_PASS"] == env2["PS_WEB_PASS"]  # but stable per install
    assert env["PS_WEB_USER"]


def test_web_credentials_explicit_override_wins():
    env = runtime.container_env(_opts(env={"PS_WEB_USER": "u", "PS_WEB_PASS": "p"}), LIBS)
    assert (env["PS_WEB_USER"], env["PS_WEB_PASS"]) == ("u", "p")


def test_shared_libraries_mounted_as_overlay():
    # :O — host library is a read-only lowerdir; sandbox writes land in a
    # per-sandbox upperdir (rw corrupted host files, :ro blocked updates).
    home = Path("/tmp/home-x")
    flags = runtime.container_flags(LIBS, home, vendor="nvidia")
    for lib in LIBS:
        upper, work = config.overlay_dirs(home, lib)
        assert f"{lib}:{lib}:O,upperdir={upper},workdir={work}" in flags
        # not in the HOME volume — writing a live upper through it is undefined
        assert not str(upper).startswith(str(home))
        assert str(upper).startswith(str(config.DATA_DIR))


def test_extra_mounts_overlay_and_rw():
    home = Path("/tmp/home-x")
    flags = runtime.container_flags(
        LIBS, home, vendor="nvidia",
        extra_mounts=["/srv/gog-games", "/srv/heroic:rw"])
    upper, work = config.overlay_dirs(home, Path("/srv/gog-games"))
    assert f"/srv/gog-games:/srv/gog-games:O,upperdir={upper},workdir={work}" in flags
    assert "/srv/heroic:/srv/heroic" in flags          # plain writable bind
    assert "/srv/heroic:/srv/heroic:O" not in " ".join(flags)


def test_extra_mount_parsing():
    import pytest

    assert config.parse_extra_mount("/srv/games") == (Path("/srv/games"), False)
    assert config.parse_extra_mount("/srv/heroic:rw") == (Path("/srv/heroic"), True)
    with pytest.raises(ValueError, match="absolute"):
        config.parse_extra_mount("games:rw")
    with pytest.raises(ValueError, match="absolute"):
        config.parse_extra_mount("relative/path")


def test_start_rejects_missing_extra_mount(tmp_path, monkeypatch, seat_rule):
    import pytest

    monkeypatch.setattr(runtime, "status",
                        lambda: runtime.RuntimeStatus(running=False))
    monkeypatch.setattr(runtime, "image_exists", lambda image: True)
    monkeypatch.setattr(runtime, "image_is_stale",
                        lambda image=None, backend=None: False)
    monkeypatch.setattr(runtime, "shared_library_paths",
                        lambda home, provision=True, app_ids=None: [])
    opts = runtime.RuntimeOptions(home_dir=tmp_path / "home", provision=False,
                                  extra_mounts=[str(tmp_path / "missing")])
    with pytest.raises(RuntimeError, match="extra mount source missing"):
        runtime.start(opts)


def test_full_dev_mount_for_ds5():
    home = Path("/tmp/home-x")
    flags = runtime.container_flags(LIBS, home, vendor="nvidia")
    assert "/dev/input:/dev/input" in flags and "--device" in flags
    assert "/dev:/dev" not in flags
    ds5 = runtime.container_flags(LIBS, home, vendor="nvidia", full_dev=True)
    assert "/dev:/dev" in ds5
    assert "/dev/input:/dev/input" not in ds5   # covered by the full bind
    assert "/dev/uinput" not in ds5


def test_ntsync_usable_probes_the_node(tmp_path, monkeypatch):
    node = tmp_path / "ntsync"
    monkeypatch.setattr(runtime, "NTSYNC_DEV", node)
    assert runtime.ntsync_usable() is False      # kernel without ntsync
    node.write_text("")
    node.chmod(0o666)
    assert runtime.ntsync_usable() is True
    if os.getuid() != 0:                         # root ignores the mode bits
        node.chmod(0o444)
        assert runtime.ntsync_usable() is False  # root-only node, rootless: no


def test_ntsync_device_passed_only_when_usable(monkeypatch):
    home = Path("/tmp/home-x")
    monkeypatch.setattr(runtime, "ntsync_usable", lambda: True)
    assert "/dev/ntsync" in runtime.container_flags(LIBS, home, vendor="nvidia")
    # the full /dev bind already carries the node
    assert "/dev/ntsync" not in runtime.container_flags(LIBS, home, vendor="nvidia",
                                                       full_dev=True)
    # unusable: no flag. --device on a missing node aborts `podman run`.
    monkeypatch.setattr(runtime, "ntsync_usable", lambda: False)
    assert "/dev/ntsync" not in runtime.container_flags(LIBS, home, vendor="nvidia")


def test_no_ntsync_env_is_invented(monkeypatch):
    # The device is the contract: GE and Proton-CachyOS take ntsync from the
    # node's presence, and no shipped build reads a PROTON_USE_NTSYNC.
    monkeypatch.setattr(runtime, "ntsync_usable", lambda: True)
    env = runtime.container_env(_opts(), LIBS)
    assert not [k for k in env if "NTSYNC" in k.upper()]


def test_only_moonshine_swaps_the_seccomp_profile(monkeypatch):
    """moonshine validates its DMA-BUF import cache with kcmp(2) and only
    falls back to inode numbers without it. CAP_SYS_PTRACE would unblock the
    syscall too but lands in the ambient set, which bubblewrap refuses and
    every Steam start goes through bubblewrap."""
    monkeypatch.setattr(runtime, "gpu_vendor", lambda: "nvidia")
    ms = " ".join(runtime.podman_run_args(_ms(), library_paths=LIBS))
    assert f"--security-opt seccomp={runtime.SECCOMP_PROFILE}" in ms
    assert "--cap-add" not in ms
    assert "seccomp=" not in " ".join(runtime.podman_run_args(_opts(), library_paths=LIBS))


def test_only_moonshine_unmasks_proc(monkeypatch):
    """moonshine starts every application in a bwrap sandbox with its own PID
    namespace and a fresh procfs. The kernel refuses that mount while podman's
    masks cover parts of /proc, and moonshine then refuses to start at all.
    The sunshine image never mounts a procfs, so it keeps the masks."""
    monkeypatch.setattr(runtime, "gpu_vendor", lambda: "nvidia")
    ms = " ".join(runtime.podman_run_args(_ms(), library_paths=LIBS))
    assert "--security-opt unmask=/proc/*" in ms
    assert "unmask=ALL" not in ms
    assert "unmask=" not in " ".join(runtime.podman_run_args(_opts(), library_paths=LIBS))


def test_moonshine_on_nvidia_uses_the_hook_free_cdi_spec(tmp_path, monkeypatch):
    """NVIDIA's system spec mounts a file over /proc/driver/nvidia/params,
    which blocks the fresh procfs of moonshine's sandbox even with every
    podman mask lifted. The flag is global, so it must precede `run`."""
    spec_dir = tmp_path / "cdi"
    spec_dir.mkdir()
    (spec_dir / runtime.CDI_SPEC_NAME).write_text("cdiVersion: 0.7.0\n")
    monkeypatch.setattr(runtime, "CDI_SPEC_DIR", spec_dir)
    monkeypatch.setattr(runtime, "gpu_vendor", lambda: "nvidia")
    ms = runtime.podman_run_args(_ms(), library_paths=LIBS)
    assert ms[:4] == ["--cdi-spec-dir", str(spec_dir), "run", "--rm"]
    assert runtime.podman_run_args(_opts(), library_paths=LIBS)[0] == "run"
    monkeypatch.setattr(runtime, "gpu_vendor", lambda: "amd")
    assert runtime.podman_run_args(_ms(), library_paths=LIBS)[0] == "run"
    # No generated spec: the system one, and moonshine's own check says why.
    monkeypatch.setattr(runtime, "gpu_vendor", lambda: "nvidia")
    (spec_dir / runtime.CDI_SPEC_NAME).unlink()
    assert runtime.podman_run_args(_ms(), library_paths=LIBS)[0] == "run"


def test_ensure_cdi_spec_drops_the_hook_and_never_keeps_a_stale_spec(tmp_path, monkeypatch):
    """The spec names driver-versioned library paths, so a failed regeneration
    must not leave the previous driver's spec in use."""
    spec_dir = tmp_path / "cdi"
    monkeypatch.setattr(runtime, "CDI_SPEC_DIR", spec_dir)
    monkeypatch.setattr(runtime.shutil, "which", lambda name: "/usr/bin/" + name)
    seen = []

    def generate(cmd, timeout=15):
        seen.append(cmd)
        Path(cmd[cmd.index("--output") + 1]).write_text("spec")
        return 0, ""

    monkeypatch.setattr(runtime, "_run", generate)
    assert runtime.ensure_cdi_spec() == spec_dir
    assert ["--disable-hook", runtime.CDI_DROPPED_HOOK] == \
        seen[0][seen[0].index("--disable-hook"):][:2]
    monkeypatch.setattr(runtime, "_run", lambda cmd, timeout=15: (1, "boom"))
    assert runtime.ensure_cdi_spec() is None
    assert not (spec_dir / runtime.CDI_SPEC_NAME).exists()


def test_allow_kcmp_ungates_exactly_one_syscall():
    """The default names kcmp twice, in a capability-gated allow and in an
    EPERM catch-all. Neither may keep it, a rule left without names is
    invalid, and nothing else may move."""
    profile = {"defaultAction": "SCMP_ACT_ERRNO", "syscalls": [
        {"names": ["kcmp", "process_madvise"], "action": "SCMP_ACT_ALLOW",
         "includes": {"caps": ["CAP_SYS_PTRACE"]}},
        {"names": ["kcmp"], "action": "SCMP_ACT_ERRNO"},
        {"names": ["read", "write"], "action": "SCMP_ACT_ALLOW"},
    ]}
    out = runtime.allow_kcmp(profile)
    assert out["defaultAction"] == "SCMP_ACT_ERRNO"
    assert {"names": ["kcmp"], "action": "SCMP_ACT_ALLOW"} in out["syscalls"]
    assert [r for r in out["syscalls"] if "kcmp" in r["names"]] == [
        {"names": ["kcmp"], "action": "SCMP_ACT_ALLOW"}]
    assert {"names": ["process_madvise"], "action": "SCMP_ACT_ALLOW",
            "includes": {"caps": ["CAP_SYS_PTRACE"]}} in out["syscalls"]
    assert {"names": ["read", "write"], "action": "SCMP_ACT_ALLOW"} in out["syscalls"]
    assert profile["syscalls"][1]["names"] == ["kcmp"]   # input untouched


def test_ds5_env_switches_run_args(tmp_path, monkeypatch):
    monkeypatch.setattr(runtime, "gpu_vendor", lambda: "amd")
    opts = runtime.RuntimeOptions(home_dir=tmp_path,
                                  env={"PS_GAMEPAD_DS5": "enabled"})
    args = runtime.podman_run_args(opts, library_paths=[])
    joined = " ".join(args)
    assert "/dev:/dev" in joined
    assert "PS_GAMEPAD_DS5=enabled" in joined


def test_overlay_dirs_distinct_per_library_and_sandbox():
    home = Path("/tmp/home-x")
    uppers = {config.overlay_dirs(home, lib)[0] for lib in LIBS}
    assert len(uppers) == len(LIBS)
    for lib in LIBS:
        upper, work = config.overlay_dirs(home, lib)
        assert upper != work
        assert upper.parent == work.parent
    # Two sandboxes must never share an upper (their library writes differ).
    assert (config.overlay_dirs(Path("/tmp/home-y"), LIBS[0])[0]
            != config.overlay_dirs(home, LIBS[0])[0])


def test_ensure_overlay_dirs_creates_upper_and_work(tmp_path, monkeypatch):
    monkeypatch.setattr(config, "DATA_DIR", tmp_path / "data")
    runtime.ensure_overlay_dirs(tmp_path / "home", LIBS)
    for lib in LIBS:
        upper, work = config.overlay_dirs(tmp_path / "home", lib)
        assert upper.is_dir() and work.is_dir()


# -- image staleness ---------------------------------------------------------

def _fake_src(tmp_path, monkeypatch, content="FROM x\n"):
    src = tmp_path / "containers" / "runtime"
    src.mkdir(parents=True, exist_ok=True)
    (src / "Containerfile").write_text(content)
    monkeypatch.setattr(resources, "ROOT", tmp_path)
    return src


def test_runtime_src_hash_tracks_content(tmp_path, monkeypatch):
    src = _fake_src(tmp_path, monkeypatch)
    h1 = runtime.runtime_src_hash()
    (src / "Containerfile").write_text("FROM y\n")
    h2 = runtime.runtime_src_hash()
    (src / "entrypoint.sh").write_text("#!/bin/sh\n")
    h3 = runtime.runtime_src_hash()
    assert h1 and h2 and h3 and len({h1, h2, h3}) == 3


def test_runtime_src_hash_ignores_documentation(tmp_path, monkeypatch):
    """A README under containers/ is not part of any image. Hashing it made a
    typo fix report both images stale, and the moonshine image is compiled
    from source, so that is an expensive answer to a cheap change."""
    src = _fake_src(tmp_path, monkeypatch)
    before = runtime.runtime_src_hash()
    (src / "README.md").write_text("# how this image works\n")
    assert runtime.runtime_src_hash() == before
    (src / "README.md").write_text("# how this image works, corrected\n")
    assert runtime.runtime_src_hash() == before
    # Anything the build reads still counts, including a comment in it.
    (src / "Containerfile").write_text("FROM x\n# a comment\n")
    assert runtime.runtime_src_hash() != before


def test_runtime_src_hash_ignores_control_container(tmp_path, monkeypatch):
    """containers/control/ is the serve guide's image, not a runtime input:
    editing it must not flag the runtime images stale."""
    src = _fake_src(tmp_path, monkeypatch)
    before = runtime.runtime_src_hash("sunshine")
    control = src.parent / "control"
    control.mkdir()
    (control / "Containerfile").write_text("FROM y\n")
    assert runtime.runtime_src_hash("sunshine") == before
    (control / "Containerfile").write_text("FROM y\nRUN true\n")
    assert runtime.runtime_src_hash("sunshine") == before


def test_runtime_src_hash_none_without_checkout(tmp_path, monkeypatch):
    monkeypatch.setattr(resources, "ROOT", tmp_path / "not-a-checkout")
    assert runtime.runtime_src_hash() is None
    assert runtime.image_is_stale() is None  # nothing to compare against


def test_image_is_stale_compares_the_label(tmp_path, monkeypatch):
    _fake_src(tmp_path, monkeypatch)
    current = runtime.runtime_src_hash()

    def fake_run(cmd, timeout=15, label=current):
        return (0, label) if "inspect" in cmd else (0, "")

    monkeypatch.setattr(runtime, "_run", fake_run)
    assert runtime.image_is_stale() is False
    monkeypatch.setattr(runtime, "_run",
                        lambda cmd, timeout=15: (0, "0" * 64) if "inspect" in cmd
                        else (0, ""))
    assert runtime.image_is_stale() is True
    # An image built without the label (plain podman build) counts as stale.
    monkeypatch.setattr(runtime, "_run",
                        lambda cmd, timeout=15: (0, "<no value>") if "inspect" in cmd
                        else (0, ""))
    assert runtime.image_is_stale() is True


def test_image_is_stale_none_without_image(tmp_path, monkeypatch):
    _fake_src(tmp_path, monkeypatch)
    monkeypatch.setattr(runtime, "_run", lambda cmd, timeout=15: (1, ""))
    assert runtime.image_is_stale() is None


def test_nvidia_wine_dll_dir_and_mount(tmp_path, monkeypatch):
    """DLSS needs the driver's wine NGX DLLs; CDI does not inject them."""
    wine = tmp_path / "lib64" / "nvidia" / "wine"
    wine.mkdir(parents=True)
    monkeypatch.setattr(runtime, "_NV_WINE_DIRS", (tmp_path / "gone", wine))
    assert runtime.nvidia_wine_dll_dir() is None  # dir without nvngx.dll
    (wine / "nvngx.dll").touch()
    assert runtime.nvidia_wine_dll_dir() == wine
    assert f"{wine}:{runtime.NV_WINE_TARGET}:ro" in runtime.nvidia_lib32_mounts()


# Minimal ELF identification headers: 4-byte magic + EI_CLASS (1 = 32-bit,
# 2 = 64-bit). The mount builder only needs the ident, never the rest.
_ELF32_HEADER = b"\x7fELF\x01\x01\x01" + b"\x00" * 9
_ELF64_HEADER = b"\x7fELF\x02\x01\x01" + b"\x00" * 9


def _isolate_nvidia_mounts(monkeypatch, globs, glx=None, wine=None):
    """Pin the NVIDIA 32-bit discovery to synthetic fixtures."""
    monkeypatch.setattr(runtime, "_NV32_GLOBS", globs)
    monkeypatch.setattr(runtime, "_glxserver", lambda: glx)
    monkeypatch.setattr(runtime, "nvidia_wine_dll_dir", lambda: wine)


def test_nvidia_lib32_mounts_select_elf32_sources(tmp_path, monkeypatch):
    """Mount the host's real 32-bit stack, never a 64-bit file of the same
    name: the CDI spec leaves the container's /usr/lib32 without NVIDIA GL, so
    binding an unusable ELF64 object over it breaks 32-bit GLX/EGL entirely."""
    lib32 = tmp_path / "usr-lib32"
    multiarch = tmp_path / "i386-linux-gnu"
    usrlib = tmp_path / "usr-lib"
    for d in (lib32, multiarch, usrlib):
        d.mkdir()
    globs = [
        f"{lib32}/libGLX_nvidia.so.*",
        f"{lib32}/libEGL_nvidia.so.*",
        f"{multiarch}/libEGL_nvidia.so.*",
        f"{usrlib}/libnvidia-glcore.so.*",
        f"{usrlib}/libnvidia-eglcore.so.*",
    ]
    (lib32 / "libGLX_nvidia.so.0").write_bytes(_ELF32_HEADER)
    # A 64-bit copy in the preferred dir: it must be skipped WITHOUT claiming
    # the basename, so the valid 32-bit copy found later still gets mounted.
    (lib32 / "libEGL_nvidia.so.0").write_bytes(_ELF64_HEADER)
    (multiarch / "libEGL_nvidia.so.0").write_bytes(_ELF32_HEADER)
    # /usr/lib on a 64-bit host is the 64-bit directory; the Fedora layout that
    # keeps i686 there is still honoured when the file really is ELF32.
    (usrlib / "libnvidia-glcore.so.0").write_bytes(_ELF64_HEADER)
    (usrlib / "libnvidia-eglcore.so.0").write_bytes(_ELF32_HEADER)
    _isolate_nvidia_mounts(monkeypatch, globs)
    assert runtime.nvidia_lib32_mounts() == [
        "-v", f"{lib32}/libGLX_nvidia.so.0:/usr/lib32/libGLX_nvidia.so.0:ro",
        "-v", f"{multiarch}/libEGL_nvidia.so.0:/usr/lib32/libEGL_nvidia.so.0:ro",
        "-v", f"{usrlib}/libnvidia-eglcore.so.0:/usr/lib32/libnvidia-eglcore.so.0:ro",
    ]


def test_nvidia_lib32_dirs_prefer_usr_lib32():
    """/usr/lib32 is searched before /usr/lib, which is all ELF64 on Arch."""
    assert runtime._NV32_DIRS[0] == "/usr/lib32"
    assert runtime._NV32_DIRS.index("/usr/lib32") < runtime._NV32_DIRS.index("/usr/lib")
    for name in runtime._NV32_LIB_NAMES:
        assert f"/usr/lib32/{name}" in runtime._NV32_GLOBS


def test_nvidia_lib32_mounts_skip_unreadable_and_non_elf(tmp_path, monkeypatch):
    """A truncated file or a directory carrying a lib's name is not a library:
    skip it instead of mounting it over the container's working stack."""
    d = tmp_path / "usr-lib32"
    d.mkdir()
    (d / "libEGL_nvidia.so.0").write_bytes(b"not an elf")
    (d / "libGLX_nvidia.so.0").write_bytes(_ELF32_HEADER[:3])  # truncated ident
    (d / "libnvidia-tls.so.0").mkdir()  # unreadable as a file
    (d / "libnvidia-glsi.so.0").symlink_to(tmp_path / "gone")  # dangling
    _isolate_nvidia_mounts(monkeypatch, [f"{d}/*"])
    assert runtime.nvidia_lib32_mounts() == []


def test_nvidia_lib32_mounts_keep_glx_ngx_and_dedupe(tmp_path, monkeypatch):
    """GLX server and DLSS NGX mounts survive, and one basename is bound once
    even when two valid 32-bit source dirs carry it."""
    first = tmp_path / "usr-lib32"
    second = tmp_path / "i386-linux-gnu"
    first.mkdir()
    second.mkdir()
    (first / "libGLX_nvidia.so.0").write_bytes(_ELF32_HEADER)
    (second / "libGLX_nvidia.so.0").write_bytes(_ELF32_HEADER)
    glx = tmp_path / "libglxserver_nvidia.so"
    glx.write_bytes(_ELF64_HEADER)
    wine = tmp_path / "nvidia" / "wine"
    wine.mkdir(parents=True)
    (wine / "nvngx.dll").write_bytes(b"")
    _isolate_nvidia_mounts(
        monkeypatch,
        [f"{first}/libGLX_nvidia.so.*", f"{second}/libGLX_nvidia.so.*"],
        glx=glx, wine=wine)
    assert runtime.nvidia_lib32_mounts() == [
        "-v", f"{first}/libGLX_nvidia.so.0:/usr/lib32/libGLX_nvidia.so.0:ro",
        "-v", f"{glx}:/usr/lib/xorg/modules/extensions/libglxserver_nvidia.so:ro",
        "-v", f"{wine}:{runtime.NV_WINE_TARGET}:ro",
    ]


def test_nvidia_container_flags_keep_cdi_modeset_and_lib32(tmp_path, monkeypatch):
    """The CDI GPU device, the modeset node and the new 32-bit mounts land in
    the same NVIDIA flag list; the Mesa vendors stay on /dev/dri only."""
    d = tmp_path / "usr-lib32"
    d.mkdir()
    (d / "libGLX_nvidia.so.0").write_bytes(_ELF32_HEADER)
    _isolate_nvidia_mounts(monkeypatch, [f"{d}/libGLX_nvidia.so.*"])
    flags = " ".join(runtime.container_flags([], tmp_path / "home", vendor="nvidia"))
    assert "nvidia.com/gpu=all" in flags
    assert "/dev/nvidia-modeset" in flags
    assert f"{d}/libGLX_nvidia.so.0:/usr/lib32/libGLX_nvidia.so.0:ro" in flags
    for vendor in runtime.MESA_VENDORS:
        mesa = " ".join(runtime.container_flags([], tmp_path / "home", vendor=vendor))
        assert "/usr/lib32" not in mesa
        assert "nvidia.com/gpu" not in mesa


def test_perf_share_dir_is_mounted_from_the_host_tmpfs(tmp_path, monkeypatch):
    """The probe's 1 Hz file belongs on tmpfs, not in the on-disk HOME."""
    monkeypatch.setattr(config, "RUNTIME_SHARE_DIR", tmp_path / "share")
    flags = runtime.container_flags([], tmp_path / "home", vendor="amd")
    assert "-v" in flags and f"{tmp_path / 'share'}:/run/podstage" in flags


def test_kill_pid_checks_process_identity():
    import subprocess

    from podstage.core.runtime import _kill_pid

    victim = subprocess.Popen(["sleep", "30"])
    try:
        # /proc/<pid>/cmdline is empty between fork and exec — wait until the
        # child has actually become `sleep` or the guard (correctly) no-ops.
        import time
        from pathlib import Path
        for _ in range(100):
            if b"sleep" in Path(f"/proc/{victim.pid}/cmdline").read_bytes():
                break
            time.sleep(0.05)
        # Recycled-pid guard: cmdline does not match → must NOT be killed.
        _kill_pid(victim.pid)
        assert victim.poll() is None
        # Matching expectation → killed.
        _kill_pid(victim.pid, expect="sleep")
        victim.wait(timeout=10)
        assert victim.returncode is not None
    finally:
        victim.kill()
        victim.wait(timeout=10)


# -- backend branching -------------------------------------------------------

def _ms(**kw):
    return _opts(backend="moonshine", **kw)


def test_moonshine_run_args_pick_its_own_image_and_bind_all_of_dev(monkeypatch):
    """inputtino creates gamepads through /dev/uhid and Steam Input needs the
    hidraw node appearing with them, which cannot be pre-mounted."""
    monkeypatch.setattr(runtime, "gpu_vendor", lambda: "nvidia")
    args = runtime.podman_run_args(_ms(), library_paths=LIBS)
    joined = " ".join(args)
    assert args[-1] == backends.MOONSHINE.image
    assert "/dev:/dev" in joined
    assert "/dev/input:/dev/input" not in joined
    # The GPU wiring and the sandbox HOME are identical to the sunshine path.
    assert "/dev/nvidia-modeset" in joined
    assert "-v /tmp/home-x:/home/player" in joined


def test_explicit_image_still_overrides_the_backends_default():
    opts = _ms(image="podstage-moonshine:dev")
    assert runtime.podman_run_args(opts, library_paths=[])[-1] == "podstage-moonshine:dev"


def test_moonshine_env_drops_everything_sunshine_specific():
    env = runtime.container_env(_ms(resolution="1280x800@60"), LIBS)
    assert env["PS_MOONSHINE_PORT"] == str(runtime.DEFAULT_STREAM_PORT)
    assert "PS_SUNSHINE_PORT" not in env
    # No web UI, no encoder pick, no faked udev monitor, no seat-shim.
    for key in ("PS_CSRF_ORIGINS", "PS_ENCODER", "PS_FAKE_UDEV", "PS_WEB_USER",
                "PS_WEB_PASS", "PS_MOUSE_INPUT", "PS_SHOW_CURSOR",
                "PS_NATIVE_TOUCH"):
        assert key not in env, key
    # What both backends share: Steam, the nested gamescope, the compat mounts.
    assert env["PS_RESOLUTION"] == "1280x800@60"
    assert env["PS_STEAM_FLAGS"] == "-gamepadui"
    assert env["DISABLE_GAMESCOPE_WSI"] == "1"
    assert env["SDL_JOYSTICK_DISABLE_UDEV"] == "1"
    assert env["STEAM_COMPAT_MOUNTS"] == "/tmp/lib-a/steamapps:/tmp/lib-b/steamapps"


def test_sunshine_env_is_unchanged_by_the_abstraction():
    env = runtime.container_env(_opts(), LIBS, vendor="nvidia")
    assert env["PS_SUNSHINE_PORT"] == str(runtime.DEFAULT_STREAM_PORT)
    assert env["PS_FAKE_UDEV"] == "1"
    assert env["PS_ENCODER"] == "nvenc"
    assert env["PS_CSRF_ORIGINS"]
    assert "PS_MOONSHINE_PORT" not in env


def test_moonshine_forwards_its_own_knobs():
    env = runtime.container_env(
        _ms(env={"PS_MOONSHINE_NAME": "tv", "PS_HDR": "enabled"}), LIBS)
    assert env["PS_MOONSHINE_NAME"] == "tv"
    assert env["PS_HDR"] == "enabled"


def test_backends_share_everything_that_is_not_backend_specific(monkeypatch):
    """Guard against a backend branch quietly dropping a general feature.

    Extra mounts, the shared Steam libraries, the sandbox HOME, the boot-into
    a-game AppID and the preview/dynamic-resolution/perf switches are
    properties of the sandbox, not of the streaming server, so both backends
    must carry them identically. Only the image, the port variable and the
    /dev breadth may differ.

    The switches go through the environment, NOT through RuntimeOptions.env:
    an explicit override lands whatever the forward table says, so passing
    them there would test nothing about the table.
    """
    monkeypatch.setattr(runtime, "gpu_vendor", lambda: "nvidia")
    forwarded = {"PS_THUMBNAIL_INTERVAL": "25", "PS_DYNAMIC_RES": "disabled",
                 "PS_PERF_METRICS": "enabled", "PS_HDR": "enabled",
                 "PS_TOUCH_CLICK_MODE": "4",
                 "PS_GUIDE_HOLD_MS": "1500"}
    for key, val in forwarded.items():
        monkeypatch.setenv(key, val)
    shared = {"app": "620",
              "extra_mounts": ["/srv/gog-games", "/srv/heroic:rw"]}
    for opts in (_opts(**shared), _ms(**shared)):
        joined = " ".join(runtime.podman_run_args(opts, library_paths=LIBS))
        upper, work = config.overlay_dirs(opts.home_dir, Path("/srv/gog-games"))
        assert f"/srv/gog-games:/srv/gog-games:O,upperdir={upper},workdir={work}" in joined
        assert "-v /srv/heroic:/srv/heroic " in joined + " "   # writable bind
        assert "-v /tmp/home-x:/home/player" in joined
        env = runtime.container_env(opts, LIBS)
        assert env["PS_APP"] == "620"
        assert env["STEAM_COMPAT_MOUNTS"] == "/tmp/lib-a/steamapps:/tmp/lib-b/steamapps"
        for key, val in forwarded.items():
            assert env.get(key) == val, (opts.backend, key)


def test_the_advertised_name_carries_the_backend():
    """Both backends are separate servers with separate pairings, so a client
    must be able to tell a profile's two sessions apart. Before this, sunshine
    announced the constant "podstage" for every profile while moonshine
    announced the bare profile name."""
    assert backends.SUNSHINE.advertised_name("deck") == "deck-sunshine"
    assert backends.MOONSHINE.advertised_name("deck") == "deck-moonshine"
    assert backends.SUNSHINE.advertised_name() == "podstage-sunshine"
    for opts, key, want in ((_opts(client="deck"), "PS_SUNSHINE_NAME", "deck-sunshine"),
                            (_ms(client="deck"), "PS_MOONSHINE_NAME", "deck-moonshine")):
        assert runtime.container_env(opts, LIBS, vendor="nvidia")[key] == want


def test_the_advertised_name_never_carries_an_underscore():
    """An underscore in the announced name makes moonlight-qt list no host at
    all. It receives PTR, SRV, TXT and A in one packet within 0.1 s, caches
    them, and then drops the service without a word in any log. Measured A/B/A
    against one running server with the host list emptied per run:
    "podstagelan" listed after 10 s, "podstage_lan" never, "podstagelan2"
    after 10 s. A profile name plausibly carries one ("sandbox_steam"), so the
    separator alone cannot save us."""
    for name in ("deck", "sandbox_steam", "a_b", "Wohnzimmer (TV)"):
        for spec in (backends.SUNSHINE, backends.MOONSHINE):
            announced = spec.advertised_name(name)
            assert "_" not in announced, announced
            assert "(" not in announced and ")" not in announced, announced
            assert " " not in announced, announced
    assert backends.SUNSHINE.advertised_name("sandbox_steam") == "sandbox-steam-sunshine"
    assert backends.MOONSHINE.advertised_name("Wohnzimmer (TV)") == "Wohnzimmer-TV-moonshine"
    # Non-ASCII letters are not punctuation and must survive.
    assert backends.MOONSHINE.advertised_name("Süd") == "Süd-moonshine"
    # A name that is nothing but replaced characters still has to yield one.
    assert backends.safe_name("_ ()") == "podstage"


def test_the_advertised_name_can_still_be_pinned(monkeypatch):
    monkeypatch.setenv("PS_MOONSHINE_NAME", "living room")
    env = runtime.container_env(_ms(client="deck"), LIBS, vendor="nvidia")
    assert env["PS_MOONSHINE_NAME"] == "living room"


def test_web_port_only_exists_for_sunshine():
    assert _opts(stream_port=48989).web_port == 48990
    assert _ms(stream_port=48989).web_port is None


def test_start_skips_the_host_publisher_for_moonshine(tmp_path, monkeypatch, seat_rule):
    """moonshine carries its own mDNS responder; running avahi-publish-service
    next to it would advertise the same service twice."""
    started: list = []
    monkeypatch.setattr(runtime, "status", lambda: runtime.RuntimeStatus(running=False))
    monkeypatch.setattr(runtime, "image_exists", lambda image: True)
    monkeypatch.setattr(runtime, "image_is_stale",
                        lambda image=None, backend=None: False)
    monkeypatch.setattr(runtime, "shared_library_paths",
                        lambda home, provision=True, app_ids=None: [])
    monkeypatch.setattr(runtime, "start_publisher",
                        lambda *a, **kw: started.append((a, kw)) or (4242, 4243))
    monkeypatch.setattr(runtime, "save_state", lambda *a, **kw: None)
    monkeypatch.setattr(runtime, "_run", lambda argv, timeout=15: (0, ""))
    monkeypatch.setattr(config, "RUNTIME_SHARE_DIR", tmp_path / "share")
    # moonshine's start derives its seccomp profile from podman's default.
    # Neither the host's podman nor the user's data dir is part of the test.
    default = tmp_path / "podman-seccomp.json"
    default.write_text(json.dumps({"defaultAction": "SCMP_ACT_ERRNO", "syscalls": [
        {"names": ["kcmp"], "action": "SCMP_ACT_ERRNO"}]}))
    monkeypatch.setattr(runtime, "podman_seccomp_default", lambda: default)
    monkeypatch.setattr(runtime, "SECCOMP_PROFILE", tmp_path / "data" / "seccomp-kcmp.json")
    # On an NVIDIA host the start regenerates the hook-free CDI spec, and a
    # failed run deletes the old one: keep both away from the real data dir.
    monkeypatch.setattr(runtime, "CDI_SPEC_DIR", tmp_path / "data" / "cdi")

    runtime.start(_ms(home_dir=tmp_path / "home", provision=False))
    assert started == []
    assert json.loads(runtime.SECCOMP_PROFILE.read_text())["syscalls"] == [
        {"names": ["kcmp"], "action": "SCMP_ACT_ALLOW"}]
    runtime.start(_opts(home_dir=tmp_path / "home", provision=False,
                        client="deck"))
    # The name a client lists it as carries the backend, so a profile's two
    # backends never show up as the same host (with different pairings).
    assert started == [(("deck-sunshine",),
                        {"port": runtime.DEFAULT_STREAM_PORT})]


def test_publisher_points_the_service_at_its_own_host_name(monkeypatch):
    """avahi would otherwise answer with the machine's own name, which on the
    box running podstage also carries 127.0.0.1 and a scope-less link-local
    IPv6. A moonlight client on that same machine then lists no host at all,
    silently. Measured A/B/A with one running session: machine name only, not
    listed; plus a name carrying only the LAN IPv4, listed after 10 s; machine
    name only again, not listed."""
    calls: list[list[str]] = []

    class _P:
        def __init__(self, argv, **kw):
            calls.append(argv)
            self.pid = 100 + len(calls)

    monkeypatch.delenv("INVOCATION_ID", raising=False)
    monkeypatch.setattr(runtime.shutil, "which", lambda exe: f"/usr/bin/{exe}")
    monkeypatch.setattr(runtime.subprocess, "Popen", _P)
    monkeypatch.setattr(runtime, "lan_ips", lambda: ["192.168.1.5", "10.0.0.9"])

    service_pid, host_pid = runtime.start_publisher("deck-sunshine", port=47989)
    assert (service_pid, host_pid) == (102, 101)
    assert calls[0] == ["avahi-publish-address", "-R",
                        runtime.STREAM_HOSTNAME, "192.168.1.5"]
    assert calls[1] == ["avahi-publish-service", "-H", runtime.STREAM_HOSTNAME,
                        "deck-sunshine", "_nvstream._tcp", "47989"]


def test_publisher_falls_back_without_a_lan_address(monkeypatch):
    """No routable address to announce: publish under the machine's own name
    rather than not at all. Remote clients are unaffected by the difference."""
    calls: list[list[str]] = []

    class _P:
        def __init__(self, argv, **kw):
            calls.append(argv)
            self.pid = 7

    monkeypatch.delenv("INVOCATION_ID", raising=False)
    monkeypatch.setattr(runtime.shutil, "which", lambda exe: f"/usr/bin/{exe}")
    monkeypatch.setattr(runtime.subprocess, "Popen", _P)
    monkeypatch.setattr(runtime, "lan_ips", list)

    assert runtime.start_publisher("deck-sunshine", port=47989) == (7, None)
    assert calls == [["avahi-publish-service", "deck-sunshine",
                      "_nvstream._tcp", "47989"]]


def test_publishers_leave_the_cgroup_of_a_unit(monkeypatch):
    """Started from the web unit, the publishers run in their own scope: a
    restart of the unit must not end the session's announcement."""
    calls: list[list[str]] = []

    class _P:
        def __init__(self, argv, **kw):
            calls.append(argv)
            self.pid = 100 + len(calls)

    monkeypatch.setenv("INVOCATION_ID", "0123456789abcdef")
    monkeypatch.setattr(runtime.shutil, "which", lambda exe: f"/usr/bin/{exe}")
    monkeypatch.setattr(runtime.subprocess, "Popen", _P)
    monkeypatch.setattr(runtime, "lan_ips", lambda: ["192.0.2.10"])

    assert runtime.start_publisher("deck-sunshine", port=47989) == (102, 101)
    scope = ["systemd-run", "--user", "--scope", "--quiet", "--collect", "--"]
    assert calls == [
        [*scope, "avahi-publish-address", "-R", runtime.STREAM_HOSTNAME, "192.0.2.10"],
        [*scope, "avahi-publish-service", "-H", runtime.STREAM_HOSTNAME,
         "deck-sunshine", "_nvstream._tcp", "47989"]]

    calls.clear()
    monkeypatch.setattr(runtime.shutil, "which",
                        lambda exe: None if exe == "systemd-run" else f"/usr/bin/{exe}")
    runtime.start_publisher("deck-sunshine", port=47989)
    assert calls[1][0] == "avahi-publish-service"  # no systemd-run: plain spawn


def test_killing_a_publisher_leaves_no_zombie():
    """The GUI outlives many sessions, and a killed child stays a zombie until
    someone waits for it. Uses a real child, because the whole point is the
    process table: mocking the kill would test nothing.

    Deliberately does NOT touch ``proc`` after the kill, since any poll() or
    wait() would reap it and hide exactly the defect under test.
    """
    import subprocess
    import time as _time

    import pytest

    proc = subprocess.Popen(["sleep", "60"], start_new_session=True)

    def state() -> str:
        with open(f"/proc/{proc.pid}/stat") as fh:
            return fh.read().split(") ", 1)[1][0]

    assert state() in "RS", "child should be alive before the kill"
    # expect="" skips the cmdline guard, which would not match "sleep".
    runtime._kill_pid(proc.pid, expect="")

    deadline = _time.monotonic() + 2
    while _time.monotonic() < deadline:
        try:
            st = state()
        except FileNotFoundError:
            return               # reaped and gone from the table: the goal
        if st == "Z":
            pytest.fail("publisher was killed but left as a zombie")
        _time.sleep(0.02)
    pytest.fail("child never terminated")


def _start_stubs(monkeypatch):
    monkeypatch.setattr(runtime, "status", lambda: runtime.RuntimeStatus(running=False))
    monkeypatch.setattr(runtime, "image_exists", lambda image: True)
    monkeypatch.setattr(runtime, "image_is_stale",
                        lambda image=None, backend=None: False)
    monkeypatch.setattr(runtime, "shared_library_paths",
                        lambda home, provision=True, app_ids=None: [])


def test_sunshine_start_refuses_an_outdated_seat_rule(tmp_path, monkeypatch, seat_rule):
    """sunshine's devices outside seat9 drive the desktop with the client's
    input, silently. Every start path (CLI, GUI, login, run.sh) ends here,
    and none passes a force past it. The missing extra mount is the stopper:
    without the guard the start fails there, before podman, avahi or
    provisioning."""
    import pytest

    from podstage.core import udev

    _start_stubs(monkeypatch)
    opts = _opts(home_dir=tmp_path / "home", provision=False,
                 extra_mounts=[str(tmp_path / "missing")])
    seat_rule.write_text("".join(ln + "\n" for ln in udev.STATIC_SRC.read_text()
                                 .splitlines() if "libvirtualhid" not in ln))
    with pytest.raises(RuntimeError, match="podstage setup") as exc:
        runtime.start(opts)
    assert "does not pin" in str(exc.value)
    assert 'libvirtualhid*' in str(exc.value)
    seat_rule.unlink()
    with pytest.raises(RuntimeError, match="is not installed"):
        runtime.start(opts)


def test_sunshine_start_passes_a_current_seat_rule(tmp_path, monkeypatch, seat_rule):
    """The shipped rule passes; the start then stops at the next check."""
    import pytest

    _start_stubs(monkeypatch)
    with pytest.raises(RuntimeError, match="extra mount source missing"):
        runtime.start(_opts(home_dir=tmp_path / "home", provision=False,
                            extra_mounts=[str(tmp_path / "missing")]))


def test_moonshine_start_ignores_the_seat_rule(tmp_path, monkeypatch):
    """moonshine feeds client mouse and keyboard into its own Wayland seat;
    no installed rule must not block it."""
    import pytest

    from podstage.core import udev

    _start_stubs(monkeypatch)
    monkeypatch.setattr(runtime, "ensure_seccomp_profile", lambda: tmp_path / "s.json")
    assert not udev.STATIC_DEST.exists()
    with pytest.raises(RuntimeError, match="extra mount source missing"):
        runtime.start(_ms(home_dir=tmp_path / "home", provision=False,
                          extra_mounts=[str(tmp_path / "missing")]))


def test_start_refuses_an_unbuilt_backend_image(tmp_path, monkeypatch):
    import pytest

    monkeypatch.setattr(runtime, "status", lambda: runtime.RuntimeStatus(running=False))
    monkeypatch.setattr(runtime, "image_exists", lambda image: False)
    with pytest.raises(RuntimeError, match="runtime build --backend moonshine"):
        runtime.start(_ms(home_dir=tmp_path / "home", provision=False))


def test_src_hash_is_per_backend(tmp_path, monkeypatch):
    """Each image hashes its own containers/<x>/, so touching one does not
    mark the other stale."""
    for sub in ("runtime", "moonshine"):
        d = tmp_path / "containers" / sub
        d.mkdir(parents=True)
        (d / "Containerfile").write_text(f"FROM {sub}\n")
    monkeypatch.setattr(resources, "ROOT", tmp_path)
    sun = runtime.runtime_src_hash("sunshine")
    moon = runtime.runtime_src_hash("moonshine")
    assert sun and moon and sun != moon
    (tmp_path / "containers/moonshine/Containerfile").write_text("FROM changed\n")
    assert runtime.runtime_src_hash("sunshine") == sun
    assert runtime.runtime_src_hash("moonshine") != moon


def test_derived_src_hash_covers_the_base_sources(tmp_path, monkeypatch):
    """A moonshine image layered on changed runtime sources must not keep
    claiming it is current: podman builds FROM whatever the tag points at."""
    for sub in ("runtime", "moonshine"):
        d = tmp_path / "containers" / sub
        d.mkdir(parents=True)
        (d / "Containerfile").write_text(f"FROM {sub}\n")
    monkeypatch.setattr(resources, "ROOT", tmp_path)
    before = runtime.runtime_src_hash("moonshine")
    (tmp_path / "containers/runtime/entrypoint.sh").write_text("#!/bin/sh\n")
    assert runtime.runtime_src_hash("moonshine") != before
    # ...while the base itself is unaffected by its dependant.
    base = runtime.runtime_src_hash("sunshine")
    (tmp_path / "containers/moonshine/app.sh").write_text("#!/bin/sh\n")
    assert runtime.runtime_src_hash("sunshine") == base


def test_build_brings_up_a_stale_base_first(tmp_path, monkeypatch):
    """Building on a stale base would stamp a label the image cannot honour."""
    for sub in ("runtime", "moonshine"):
        d = tmp_path / "containers" / sub
        d.mkdir(parents=True)
        (d / "Containerfile").write_text(f"FROM {sub}\n")
    monkeypatch.setattr(resources, "ROOT", tmp_path)
    monkeypatch.setattr(runtime, "image_exists", lambda image: True)
    monkeypatch.setattr(runtime, "image_is_stale",
                        lambda image="", backend=None: backend == "sunshine")
    built: list[str] = []
    monkeypatch.setattr(runtime.subprocess, "run",
                        lambda cmd, **kw: built.append(cmd[cmd.index("-t") + 1])
                        or _Ok())
    runtime.build_image(backend="moonshine")
    assert built == [backends.SUNSHINE.image, backends.MOONSHINE.image]


class _Ok:
    returncode = 0
    stdout = ""
    stderr = ""


# -- gamepad reconnect ------------------------------------------------------

def test_gamepad_reconnect_execs_the_bounce_helper(monkeypatch):
    calls = []
    monkeypatch.setattr(runtime, "_container_running", lambda: True)

    def fake_run(cmd, timeout=15):
        calls.append((cmd, timeout))
        return 0, "pad-bounce: event5 reconnected"

    monkeypatch.setattr(runtime, "_run", fake_run)
    runtime.gamepad_reconnect(2500)
    cmd, timeout = calls[0]
    assert cmd == ["podman", "exec", runtime.CONTAINER_NAME,
                   "podstage-pad-bounce", "2500"]
    assert timeout > 2.5  # exec blocks for the hold; the timeout must outlive it


def test_gamepad_reconnect_needs_a_running_session(monkeypatch):
    import pytest
    monkeypatch.setattr(runtime, "_container_running", lambda: False)
    with pytest.raises(RuntimeError, match="no streaming session"):
        runtime.gamepad_reconnect()


def test_gamepad_reconnect_surfaces_the_helper_reason(monkeypatch):
    """pad-bounce reports why it could not bounce (mirror inactive, no pad);
    that reason must reach the caller instead of a bare exit code."""
    import pytest
    monkeypatch.setattr(runtime, "_container_running", lambda: True)
    monkeypatch.setattr(runtime, "_run",
                        lambda cmd, timeout=15: (3, "input mirror inactive"))
    with pytest.raises(RuntimeError, match="input mirror inactive"):
        runtime.gamepad_reconnect()


def test_gamepad_reconnect_points_at_a_stale_image(monkeypatch):
    """An image from before the helper fails the exec; the error must say how
    to fix it instead of leaving a bare podman message."""
    import pytest
    monkeypatch.setattr(runtime, "_container_running", lambda: True)
    missing = "exec failed: `podstage-pad-bounce`: executable file not found"
    monkeypatch.setattr(runtime, "_run",
                        lambda cmd, timeout=15: (127, missing))
    with pytest.raises(RuntimeError, match="podstage runtime build"):
        runtime.gamepad_reconnect()


def test_input_mirror_mounts_follow_the_experimental_env(monkeypatch):
    monkeypatch.setattr(runtime, "gpu_vendor", lambda: "nvidia")
    on = " ".join(runtime.podman_run_args(
        _opts(env={"PS_GAMEPAD_RECONNECT": "enabled"}), library_paths=LIBS))
    assert "-v /dev/input:/dev/input-real" in on
    assert "--tmpfs /dev/input:rw,mode=1777" in on
    assert "-v /dev/input:/dev/input " not in on + " "
    off = " ".join(runtime.podman_run_args(_opts(), library_paths=LIBS))
    assert "/dev/input-real" not in off
    assert "--tmpfs /dev/input" not in off


def test_input_mirror_combines_with_full_dev(monkeypatch):
    """ds5 + reconnect: the full /dev bind stays, /dev/input-real and the
    tmpfs shadow /dev/input on top."""
    monkeypatch.setattr(runtime, "gpu_vendor", lambda: "nvidia")
    args = " ".join(runtime.podman_run_args(
        _opts(env={"PS_GAMEPAD_DS5": "enabled",
                   "PS_GAMEPAD_RECONNECT": "enabled"}), library_paths=LIBS))
    assert "-v /dev:/dev" in args
    assert "-v /dev/input:/dev/input-real" in args
    assert "--tmpfs /dev/input:rw,mode=1777" in args


# -- library_rw -------------------------------------------------------------

def test_library_rw_mounts_plain_instead_of_overlay():
    home = Path("/tmp/home-x")
    joined = " ".join(runtime.container_flags(LIBS, home, vendor="nvidia",
                                              library_rw=True))
    for p in LIBS:
        assert f"{p}:{p} " in joined + " "
        assert f"{p}:{p}:O" not in joined
    # extra_mounts keep their own overlay default independently
    with_extra = " ".join(runtime.container_flags(
        LIBS, home, vendor="nvidia", library_rw=True,
        extra_mounts=["/tmp/extra"]))
    assert "/tmp/extra:/tmp/extra:O,upperdir=" in with_extra


def test_library_rw_flows_from_options(monkeypatch):
    monkeypatch.setattr(runtime, "gpu_vendor", lambda: "nvidia")
    rw = " ".join(runtime.podman_run_args(_opts(library_rw=True),
                                          library_paths=LIBS))
    default = " ".join(runtime.podman_run_args(_opts(), library_paths=LIBS))
    assert f"{LIBS[0]}:{LIBS[0]}:O,upperdir=" not in rw
    assert f"{LIBS[0]}:{LIBS[0]}:O,upperdir=" in default


def test_provisioning_reports_purged_orphan_downloads(tmp_path, monkeypatch, capsys):
    """A silent sweep of tens of GB would look like the sandbox shrinking on
    its own; the start log has to name it."""
    res = provisioner.ProvisionAllResult(games=[], steam_tools=0, custom_tools=[],
                                         orphan_downloads_purged=3)
    monkeypatch.setattr(provisioner, "ensure_all", lambda *a, **k: res)
    monkeypatch.setattr(runtime.steam, "library_folders", lambda *a, **k: [])
    monkeypatch.setattr(runtime.steam, "find_steam_root", lambda *a, **k: None)

    runtime.shared_library_paths(tmp_path / "home")

    assert "3 orphaned download staging dir(s) purged" in capsys.readouterr().out


# -- superseded build images -----------------------------------------------


def test_stale_images_parses_id_and_bytes(monkeypatch):
    monkeypatch.setattr(runtime, "_run", lambda cmd, timeout=15: (
        0, "88d7e7d3b25f 4991143519\n9fff1b96c6c0 2671639042"))
    assert runtime.stale_images() == [("88d7e7d3b25f", 4991143519),
                                      ("9fff1b96c6c0", 2671639042)]


def test_stale_images_ignores_junk_lines(monkeypatch):
    monkeypatch.setattr(runtime, "_run", lambda cmd, timeout=15: (
        0, "88d7e7d3b25f 4991143519\ngarbage\nabc notanumber"))
    assert runtime.stale_images() == [("88d7e7d3b25f", 4991143519)]


def test_stale_images_empty_when_podman_fails(monkeypatch):
    monkeypatch.setattr(runtime, "_run", lambda cmd, timeout=15: (127, "boom"))
    assert runtime.stale_images() == []


def test_stale_images_query_carries_both_filters(monkeypatch):
    seen = []
    monkeypatch.setattr(runtime, "_run",
                        lambda cmd, timeout=15: (seen.append(cmd), (0, ""))[1])
    runtime.stale_images()
    joined = " ".join(seen[0])
    assert "dangling=true" in joined
    assert f"label={runtime.SRC_HASH_LABEL}" in joined


def test_prune_stale_images_forces_removal(monkeypatch):
    """Interrupted builds leave buildah working containers pinning the image;
    they are invisible to `podman ps -a`, so a plain rm fails with
    'image is in use by a container'."""
    calls = []
    rounds = [[("aaaaaaaaaaaa", 100)], []]

    monkeypatch.setattr(runtime, "stale_images", lambda: rounds.pop(0))
    monkeypatch.setattr(runtime, "_run",
                        lambda cmd, timeout=15: (calls.append(cmd), (0, ""))[1])

    assert runtime.prune_stale_images() == (1, 100)
    assert calls[0][:4] == ["podman", "image", "rm", "-f"]
    assert "aaaaaaaaaaaa" in calls[0]


def test_prune_stale_images_repeats_until_empty(monkeypatch):
    """Removing one generation exposes the next labelled image below it."""
    rounds = [[("aaaaaaaaaaaa", 100)], [("bbbbbbbbbbbb", 50)], []]
    monkeypatch.setattr(runtime, "stale_images", lambda: rounds.pop(0))
    monkeypatch.setattr(runtime, "_run", lambda cmd, timeout=15: (0, ""))

    assert runtime.prune_stale_images() == (2, 150)


def test_prune_stale_images_is_bounded(monkeypatch):
    """A podman that keeps reporting the same image must not spin forever."""
    monkeypatch.setattr(runtime, "stale_images", lambda: [("aaaaaaaaaaaa", 100)])
    calls = []
    monkeypatch.setattr(runtime, "_run",
                        lambda cmd, timeout=15: (calls.append(cmd), (0, ""))[1])

    runtime.prune_stale_images()
    assert len(calls) <= runtime.STALE_IMAGE_ROUNDS


# -- build progress --------------------------------------------------------


def _feed(tracker, lines):
    return [s for s in (tracker.feed(ln) for ln in lines) if s is not None]


def test_build_step_parses_index_total_and_text():
    t = runtime.BuildProgress("podstage-runtime:latest")
    step = t.feed("STEP 14/25: RUN pacman -S --noconfirm --needed patch meson")
    assert (step.index, step.total) == (14, 25)
    assert step.text.startswith("RUN pacman -S")
    assert step.image == "podstage-runtime:latest"
    assert step.cached is False


def test_build_step_text_is_one_line_and_complete():
    """The GUI elides to its own width and keeps the rest in a tooltip, so
    this must not throw anything away."""
    t = runtime.BuildProgress("x")
    step = t.feed("STEP 2/9: RUN " + "a" * 200)
    assert "\n" not in step.text
    assert step.text == "RUN " + "a" * 200


def test_build_step_text_collapses_whitespace():
    t = runtime.BuildProgress("x")
    step = t.feed("STEP 2/9: RUN  pacman   -S \t gcc")
    assert step.text == "RUN pacman -S gcc"


def test_build_progress_ignores_unrelated_lines():
    t = runtime.BuildProgress("x")
    assert t.feed("eins") is None
    assert t.feed("--> fa805572c602") is None
    assert t.feed("") is None


def test_build_progress_marks_a_cached_step():
    t = runtime.BuildProgress("x")
    t.feed("STEP 2/4: RUN echo eins")
    step = t.feed("--> Using cache 9aaeed0c05530edb3ac52ae33c58f3fbea04356a")
    assert step is not None
    assert step.cached is True
    assert step.index == 2


def test_build_progress_fraction_never_goes_backwards():
    t = runtime.BuildProgress("x")
    lines = ["STEP 1/6: FROM base",
             "STEP 2/6: RUN heavy",
             "--> Using cache abc",
             "STEP 3/6: COPY a /a",
             "STEP 4/6: RUN heavy",
             "STEP 5/6: COPY b /b",
             "STEP 6/6: ENV X=1"]
    fractions = [s.fraction for s in _feed(t, lines)]
    assert fractions == sorted(fractions)
    assert all(0.0 <= f <= 1.0 for f in fractions)


def test_build_progress_commit_completes_the_bar():
    t = runtime.BuildProgress("x")
    t.feed("STEP 1/2: FROM base")
    t.feed("STEP 2/2: RUN echo hi")
    step = t.feed("COMMIT localhost/x:latest")
    assert step is not None
    assert step.fraction == 1.0


def test_build_progress_races_through_a_fully_cached_build():
    """Cached steps cost no time, so the bar must not crawl through them."""
    t = runtime.BuildProgress("x")
    lines = ["STEP 1/4: FROM base",
             "STEP 2/4: RUN echo eins", "--> Using cache a",
             "STEP 3/4: RUN echo zwei", "--> Using cache b",
             "STEP 4/4: COPY f /f", "--> Using cache c"]
    assert _feed(t, lines)[-1].fraction > 0.9


def test_build_progress_run_step_outweighs_a_copy():
    """An uncached RUN is the expensive kind; a COPY is nearly free."""
    a = runtime.BuildProgress("x")
    a.feed("STEP 1/3: FROM base")
    a.feed("STEP 2/3: COPY f /f")
    after_copy = a.feed("STEP 3/3: RUN heavy").fraction

    b = runtime.BuildProgress("x")
    b.feed("STEP 1/3: FROM base")
    b.feed("STEP 2/3: RUN heavy")
    after_run = b.feed("STEP 3/3: COPY f /f").fraction

    assert after_run > after_copy


def test_build_image_reports_every_step(monkeypatch, tmp_path):
    """The GUI's only source of progress is this callback."""
    out = ["STEP 1/3: FROM base\n",
           "STEP 2/3: RUN echo hi\n",
           "--> Using cache abc\n",
           "STEP 3/3: COPY f /f\n",
           "COMMIT localhost/x:latest\n"]

    class FakePopen:
        def __init__(self, *a, **k):
            self.stdout = iter(out)
            self.returncode = 0

        def wait(self, timeout=None):
            return 0

    monkeypatch.setattr(runtime.subprocess, "Popen", FakePopen)
    monkeypatch.setattr(runtime, "runtime_src_dir", lambda backend: tmp_path)
    monkeypatch.setattr(runtime, "runtime_src_hash", lambda backend: "deadbeef")
    monkeypatch.setattr(runtime.backends, "base_of", lambda spec: None)

    seen = []
    runtime.build_image(backend=backends.SUNSHINE.name, on_progress=seen.append)

    assert [s.index for s in seen] == [1, 2, 2, 3, 3]
    assert seen[2].cached is True
    assert seen[-1].fraction == 1.0


def test_build_image_failure_keeps_the_output_tail(monkeypatch, tmp_path):
    class FakePopen:
        def __init__(self, *a, **k):
            self.stdout = iter(["STEP 1/1: RUN boom\n", "error: it broke\n"])
            self.returncode = 1

        def wait(self, timeout=None):
            return 1

    monkeypatch.setattr(runtime.subprocess, "Popen", FakePopen)
    monkeypatch.setattr(runtime, "runtime_src_dir", lambda backend: tmp_path)
    monkeypatch.setattr(runtime, "runtime_src_hash", lambda backend: "deadbeef")
    monkeypatch.setattr(runtime.backends, "base_of", lambda spec: None)

    with pytest.raises(RuntimeError, match="it broke"):
        runtime.build_image(backend=backends.SUNSHINE.name,
                            on_progress=lambda _s: None)


def test_advertised_name_derives_from_profile_and_backend():
    # Historical default: the backend stays in the name because the two
    # servers keep separate pairings.
    assert runtime.advertised_name(_opts()) == "deck-sunshine"


def test_advertised_name_honours_the_profile_override():
    opts = _opts(stream_name="Living room!")
    assert runtime.advertised_name(opts) == "Living-room"


def test_advertised_name_falls_back_when_the_override_is_blank():
    assert runtime.advertised_name(_opts(stream_name="  ")) == "deck-sunshine"


def test_container_env_carries_the_custom_name():
    env = runtime.container_env(_opts(stream_name="tv"), LIBS)
    assert env["PS_SUNSHINE_NAME"] == "tv"


def test_container_env_carries_the_custom_name_to_moonshine():
    env = runtime.container_env(_opts(stream_name="tv", backend="moonshine"), LIBS)
    assert env["PS_MOONSHINE_NAME"] == "tv"


def test_pinned_playstation_pad_binds_the_whole_dev():
    # A PlayStation pad is a kernel HID device (libvirtualhid → /dev/uhid), not
    # a uinput one, so the container needs the host /dev. Without it sunshine
    # creates no pad at all when the profile pins ds4/ds5.
    opts = _opts(env={"PS_NEEDS_UHID": "enabled"})
    joined = " ".join(runtime.podman_run_args(opts, library_paths=LIBS))
    assert "-v /dev:/dev" in joined


def test_xbox_pad_keeps_the_narrow_device_set():
    joined = " ".join(runtime.podman_run_args(_opts(), library_paths=LIBS))
    assert "-v /dev:/dev" not in joined
    assert "--device /dev/uinput" in joined


# -- session lock ------------------------------------------------------------

def _start_opts(tmp_path, **kw):
    defaults = {"home_dir": tmp_path / "home", "provision": False}
    defaults.update(kw)
    return runtime.RuntimeOptions(**defaults)


@pytest.fixture
def _stub_start(tmp_path, monkeypatch, seat_rule):
    """A start that reaches no podman, avahi or user data dir. A test that
    scripts ``_run`` replaces the stub after this fixture."""
    monkeypatch.setattr(runtime, "image_exists", lambda image: True)
    monkeypatch.setattr(runtime, "image_is_stale",
                        lambda image=None, backend=None: False)
    monkeypatch.setattr(runtime, "shared_library_paths",
                        lambda home, provision=True, app_ids=None: [])
    monkeypatch.setattr(runtime, "start_publisher", lambda *a, **kw: (None, None))
    monkeypatch.setattr(runtime, "ensure_seccomp_profile",
                        lambda: tmp_path / "seccomp.json")
    monkeypatch.setattr(runtime, "_container_running", lambda: False)
    monkeypatch.setattr(runtime, "_run", lambda cmd, timeout=15: (0, ""))
    monkeypatch.setattr(config, "RUNTIME_SHARE_DIR", tmp_path / "share")


def test_save_state_records_the_owner_and_clear_state_respects_it():
    runtime.save_state(_opts(client="tv"), None, owner="w")
    assert json.loads(runtime.STATE_FILE.read_text())["owner"] == "w"
    runtime.clear_state("someone-else")
    assert runtime.STATE_FILE.exists()
    runtime.clear_state("w")
    assert not runtime.STATE_FILE.exists()
    runtime.save_state(_opts(client="tv"), None, owner="w")
    runtime.clear_state()                       # no owner: unconditional
    assert not runtime.STATE_FILE.exists()


def test_state_records_a_login_session():
    runtime.save_state(_opts(client="tv"), None, owner="w")
    assert json.loads(runtime.STATE_FILE.read_text())["login"] is False
    runtime.save_state(_opts(client="tv", login=True), None, owner="w")
    assert json.loads(runtime.STATE_FILE.read_text())["login"] is True


@pytest.mark.usefixtures("_stub_start")
def test_start_while_locked_is_busy_and_leaves_state(tmp_path):
    runtime.STATE_FILE.parent.mkdir(parents=True, exist_ok=True)
    runtime.STATE_FILE.write_text(json.dumps(
        {"client": "tv", "owner": "w", "publisher_pid": 4242}))
    with locks.session_lock(), pytest.raises(
            locks.LockBusy,
            match="another podstage process is starting or stopping the session"):
        runtime.start(_start_opts(tmp_path, client="deck"))
    assert json.loads(runtime.STATE_FILE.read_text())["client"] == "tv"


@pytest.mark.usefixtures("_stub_start")
def test_failed_start_clears_only_its_own_state(tmp_path, monkeypatch):
    def podman_run(cmd, timeout=15):
        if cmd[:2] == ["podman", "run"]:
            runtime.STATE_FILE.write_text(json.dumps({"client": "tv", "owner": "other"}))
            return 125, "name already in use"
        return 1, ""
    monkeypatch.setattr(runtime, "_run", podman_run)
    with pytest.raises(RuntimeError, match="name already in use"):
        runtime.start(_start_opts(tmp_path, client="deck"))
    assert json.loads(runtime.STATE_FILE.read_text())["owner"] == "other"


@pytest.mark.usefixtures("_stub_start")
def test_failed_start_clears_its_own_state(tmp_path, monkeypatch):
    monkeypatch.setattr(runtime, "_run", lambda cmd, timeout=15: (125, "boom"))
    with pytest.raises(RuntimeError, match="boom"):
        runtime.start(_start_opts(tmp_path, client="deck"))
    assert not runtime.STATE_FILE.exists()


@pytest.mark.usefixtures("_stub_start")
def test_detached_start_holds_the_lock_through_podman_run(tmp_path, monkeypatch):
    seen = []

    def podman_run(cmd, timeout=15):
        if cmd[:2] == ["podman", "run"]:
            seen.append(locks.session_busy())
        return 0, ""
    monkeypatch.setattr(runtime, "_run", podman_run)
    runtime.start(_start_opts(tmp_path, client="deck"))
    assert seen == [True]
    assert locks.session_busy() is False
    assert json.loads(runtime.STATE_FILE.read_text())["client"] == "deck"


_SCOPE = ["systemd-run", "--user", "--scope", "--quiet", "--collect", "--"]


@pytest.mark.usefixtures("_stub_start")
def test_a_start_from_a_unit_runs_podman_in_its_own_scope(tmp_path, monkeypatch):
    """conmon stays in the cgroup of the process that ran ``podman run``. A
    stop or restart of the web unit SIGTERMs it, and the container ends with
    it. In a scope of its own the session outlives the unit."""
    seen: list[list[str]] = []

    def podman_run(cmd, timeout=15):
        if "run" in cmd:
            seen.append(cmd)
        return 0, ""
    monkeypatch.setenv("INVOCATION_ID", "0123456789abcdef")
    monkeypatch.setattr(runtime.shutil, "which", lambda exe: f"/usr/bin/{exe}")
    monkeypatch.setattr(runtime, "_run", podman_run)
    runtime.start(_start_opts(tmp_path, client="deck"))
    assert seen[0][:len(_SCOPE) + 3] == [*_SCOPE, "podman", "run", "--rm"]

    proc = _FakeAttached(exit_after=0)
    argvs: list[list[str]] = []
    monkeypatch.setattr(runtime.subprocess, "Popen",
                        lambda argv: argvs.append(argv) or proc)
    runtime.start(_start_opts(tmp_path, client="deck", attach=True))
    assert argvs[0][:len(_SCOPE) + 2] == [*_SCOPE, "podman", "run"]


@pytest.mark.usefixtures("_stub_start")
def test_a_start_outside_a_unit_runs_podman_directly(tmp_path, monkeypatch):
    seen: list[list[str]] = []

    def podman_run(cmd, timeout=15):
        if "run" in cmd:
            seen.append(cmd)
        return 0, ""
    monkeypatch.setattr(runtime, "_run", podman_run)
    runtime.start(_start_opts(tmp_path, client="deck"))
    assert seen[0][:2] == ["podman", "run"]


class _FakeAttached:
    """Popen stand-in: running until ``exit_after`` polls, then ``rc``.
    Records whether the session lock is held at each wait."""

    def __init__(self, rc=0, exit_after=None):
        self.rc, self.exit_after, self.polls = rc, exit_after, 0
        self.waits: list[bool] = []

    def __call__(self, argv):
        return self

    def poll(self):
        self.polls += 1
        if self.exit_after is not None and self.polls > self.exit_after:
            return self.rc
        return None

    def wait(self):
        self.waits.append(locks.session_busy())
        return self.rc

    def kill(self):
        pass


@pytest.mark.usefixtures("_stub_start")
def test_attached_start_holds_the_lock_until_the_container_runs(tmp_path, monkeypatch):
    proc = _FakeAttached()
    checks: list[bool] = []

    def running():
        checks.append(locks.session_busy())
        return len(checks) >= 3
    monkeypatch.setattr(runtime.subprocess, "Popen", proc)
    monkeypatch.setattr(runtime, "_container_running", running)
    monkeypatch.setattr(runtime, "_ATTACH_POLL", 0.01)
    runtime.start(_start_opts(tmp_path, client="deck", attach=True))
    assert checks == [True, True, True]   # held until the container is seen
    assert proc.waits == [False]          # released while it runs: stop gets through
    assert not runtime.STATE_FILE.exists()


@pytest.mark.usefixtures("_stub_start")
def test_attached_start_releases_the_lock_when_the_process_exits_early(tmp_path, monkeypatch):
    proc = _FakeAttached(rc=125, exit_after=2)
    monkeypatch.setattr(runtime.subprocess, "Popen", proc)
    monkeypatch.setattr(runtime, "_ATTACH_POLL", 0.01)
    with pytest.raises(RuntimeError, match="status 125"):
        runtime.start(_start_opts(tmp_path, client="deck", attach=True))
    assert proc.waits == [False]
    assert not runtime.STATE_FILE.exists()


@pytest.mark.usefixtures("_stub_start")
def test_attached_start_releases_the_lock_after_the_bound(tmp_path, monkeypatch):
    proc = _FakeAttached()                # never exits, container never seen
    monkeypatch.setattr(runtime.subprocess, "Popen", proc)
    monkeypatch.setattr(runtime, "_ATTACH_POLL", 0.01)
    monkeypatch.setattr(runtime, "_ATTACH_SETTLE", 0.05)
    runtime.start(_start_opts(tmp_path, client="deck", attach=True))
    assert proc.waits == [False]


@pytest.mark.usefixtures("_stub_start")
def test_stop_while_locked_is_busy():
    with locks.session_lock(), pytest.raises(locks.LockBusy):
        runtime.stop()


def test_stop_of_a_replaced_session_is_refused(monkeypatch):
    """``started``: the session the caller checked; one started since is left
    running with its state."""
    runtime.STATE_FILE.parent.mkdir(parents=True, exist_ok=True)
    runtime.STATE_FILE.write_text(json.dumps({"client": "deck", "started": 200}))
    monkeypatch.setattr(runtime, "_container_running", lambda: True)
    ran = []
    monkeypatch.setattr(runtime, "_run", lambda cmd, timeout=15: ran.append(cmd) or (0, ""))
    with pytest.raises(runtime.SessionChanged):
        runtime.stop(started=100)
    assert ran == [] and runtime.STATE_FILE.exists()
    assert runtime.stop(started=200) is True
    assert ran[0][:2] == ["podman", "stop"] and not runtime.STATE_FILE.exists()


@pytest.mark.usefixtures("_stub_start")
def test_a_state_probe_does_not_refuse_a_start_or_stop(tmp_path):
    """session_busy() holds the lock for a moment; a start or stop that
    meets it waits instead of answering busy."""
    import threading
    held, release = threading.Event(), threading.Event()

    def probe() -> None:
        with locks.session_lock():
            held.set()
            release.wait(5)

    for call in (runtime.stop, lambda: runtime.start(_start_opts(tmp_path, client="deck"))):
        t = threading.Thread(target=probe)
        t.start()
        held.wait(5)
        threading.Timer(0.1, release.set).start()
        call()
        t.join()
        held.clear()
        release.clear()


def test_home_root_volume(tmp_path):
    home_bind = (str(runtime.HOME_ROOT), "/home")
    args = runtime.podman_run_args(_opts(binds=[home_bind]), library_paths=LIBS)
    vol = args.index(f"{runtime.HOME_ROOT}:/home")
    assert args[vol - 1] == "-v"
    assert vol < args.index("/tmp/home-x:/home/player")
    plain = runtime.podman_run_args(_opts(), library_paths=LIBS)
    assert not any(a.endswith(":/home") for a in plain)

    real = tmp_path / "var/home/user"
    assert runtime.ensure_home_root(("user", real)) == runtime.HOME_ROOT
    assert (runtime.HOME_ROOT / "player").is_dir()
    assert os.readlink(runtime.HOME_ROOT / "user") == str(real)
    # A renamed or moved host user: the stale link goes, the new one lands.
    moved = tmp_path / "data/home/user"
    runtime.ensure_home_root(("user", moved))
    assert os.readlink(runtime.HOME_ROOT / "user") == str(moved)
    runtime.ensure_home_root(("other", moved))
    assert sorted(p.name for p in runtime.HOME_ROOT.iterdir()) == ["other", "player"]
    assert os.readlink(runtime.HOME_ROOT / "other") == str(moved)


def test_compat_mounts_alias(linked_home):
    libs = [Path("/var/home/user/.local/share/Steam/steamapps"),
            Path("/data/lib/steamapps")]
    served = _opts(binds=[(str(runtime.HOME_ROOT), "/home")])
    env = runtime.container_env(served, libs, vendor="amd")
    assert env["STEAM_COMPAT_MOUNTS"].split(":") == [
        "/var/home/user/.local/share/Steam/steamapps",
        "/home/user/.local/share/Steam/steamapps", "/data/lib/steamapps"]
    # Without the /home volume the spelling names nothing in the session.
    env = runtime.container_env(_opts(), libs, vendor="amd")
    assert env["STEAM_COMPAT_MOUNTS"].split(":") == [str(p) for p in libs]


# -- port probe and settle -----------------------------------------------------

def _held(proto: str):
    """A socket bound to an ephemeral port on all addresses, as a transient
    outbound connection holds one; ``(socket, port)``."""
    import socket
    kind = socket.SOCK_STREAM if proto == "tcp" else socket.SOCK_DGRAM
    sock = socket.socket(socket.AF_INET, kind)
    sock.bind(("0.0.0.0", 0))
    return sock, sock.getsockname()[1]


@pytest.mark.parametrize("proto", ["tcp", "udp"])
def test_busy_ports_names_a_held_port(proto):
    sock, port = _held(proto)
    try:
        assert REAL_BUSY_PORTS([(proto, port)]) == [(proto, port)]
    finally:
        sock.close()
    assert REAL_BUSY_PORTS([(proto, port)]) == []


def test_session_ports_are_the_ones_the_servers_bind():
    sun = runtime.session_ports(_opts(stream_port=47989))
    assert sun == [("tcp", 47984), ("tcp", 47989), ("tcp", 48010), ("tcp", 47990),
                   ("udp", 47998), ("udp", 47999), ("udp", 48000)]
    moon = runtime.session_ports(_opts(stream_port=47989, backend="moonshine"))
    assert ("tcp", 47990) not in moon and ("tcp", 47984) in moon


def test_wait_ports_free_passes_once_the_holder_lets_go(monkeypatch):
    import threading
    monkeypatch.setattr(runtime, "busy_ports", REAL_BUSY_PORTS)
    sock, port = _held("tcp")
    threading.Timer(0.3, sock.close).start()
    runtime.wait_ports_free([("tcp", port)], wait=5.0, poll=0.1)


def test_wait_ports_free_refuses_a_port_that_stays_held(monkeypatch):
    monkeypatch.setattr(runtime, "busy_ports", REAL_BUSY_PORTS)
    sock, port = _held("udp")
    try:
        with pytest.raises(runtime.PortBusy, match=f"udp port {port}") as info:
            runtime.wait_ports_free([("udp", port)], wait=0.3, poll=0.1)
    finally:
        sock.close()
    assert info.value.port == port and info.value.proto == "udp"


@pytest.mark.usefixtures("_stub_start")
def test_start_refuses_a_held_port_before_podman_run(tmp_path, monkeypatch):
    ran = []
    monkeypatch.setattr(runtime, "_run", lambda cmd, timeout=15: ran.append(cmd) or (0, ""))
    monkeypatch.setattr(runtime, "busy_ports", lambda ports: [ports[0]])
    monkeypatch.setattr(runtime, "PORT_WAIT_S", 0.0)
    with pytest.raises(runtime.PortBusy):
        runtime.start(_start_opts(tmp_path, client="deck"))
    assert not any("run" in cmd for cmd in ran)
    assert not runtime.STATE_FILE.exists()


def _own_state(owner: str = "me") -> None:
    runtime.save_state(_opts(client="deck"), None, owner=owner)


def _inspect(monkeypatch, *answers):
    """``_container_state`` answers in order, the last one repeated."""
    seq = list(answers)
    monkeypatch.setattr(runtime, "_container_state",
                        lambda: seq.pop(0) if len(seq) > 1 else seq[0])


def test_settle_holds_a_container_that_keeps_running(monkeypatch):
    _own_state()
    _inspect(monkeypatch, "running")
    assert runtime.settle("me", seconds=0.2, poll=0.05) is True
    assert runtime.STATE_FILE.exists()


@pytest.mark.parametrize("dead", ["gone", "exited"])
def test_settle_reports_a_container_that_died_and_clears_its_state(monkeypatch, dead):
    _own_state()
    _inspect(monkeypatch, "running", dead)
    assert runtime.settle("me", seconds=5.0, poll=0.01) is False
    assert not runtime.STATE_FILE.exists()


def test_settle_keeps_the_session_when_podman_does_not_answer(monkeypatch):
    """A timed-out or failed inspect says nothing about the container: its
    state and publishers stay."""
    _own_state()
    _inspect(monkeypatch, None, None, "running")
    assert runtime.settle("me", seconds=0.2, poll=0.01) is True
    assert runtime.STATE_FILE.exists()


def test_container_state_tells_gone_from_unknown(monkeypatch):
    answers = {"run": (0, "running\n")}
    monkeypatch.setattr(runtime, "_run", lambda cmd, timeout=15: answers["run"])
    assert REAL_CONTAINER_STATE() == "running"
    answers["run"] = (125, "Error: no such container podstage-runtime")
    assert REAL_CONTAINER_STATE() == "gone"
    answers["run"] = (127, "timed out after 15 seconds")
    assert REAL_CONTAINER_STATE() is None


@pytest.mark.parametrize("state, running", [("running", True), ("exited", False),
                                            ("gone", False), (None, False)])
def test_container_running_reads_the_container_state(monkeypatch, state, running):
    calls = []
    monkeypatch.setattr(runtime, "_container_state", lambda: calls.append(1) or state)
    monkeypatch.setattr(runtime, "_run", lambda *a, **k: pytest.fail("a second inspect"))
    assert REAL_CONTAINER_RUNNING() is running
    assert calls == [1]


def test_settle_leaves_a_stopped_or_replaced_session_alone(monkeypatch):
    """A stop clears the state, a new start writes its own owner: neither is a death."""
    _inspect(monkeypatch, "gone")
    assert runtime.settle("me", seconds=1.0, poll=0.01) is True
    _own_state("other")
    assert runtime.settle("me", seconds=1.0, poll=0.01) is True
    assert runtime.STATE_FILE.exists()


def test_settle_leaves_the_session_to_a_stop_that_holds_the_lock(monkeypatch):
    _own_state()
    _inspect(monkeypatch, "gone")
    with locks.session_lock():
        assert runtime.settle("me", seconds=1.0, poll=0.01) is True
    assert runtime.STATE_FILE.exists()


# -- first frame ---------------------------------------------------------------

def _frame(home: Path, name: str, mtime: float) -> None:
    path = home / ".cache/podstage" / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("x")
    os.utime(path, (mtime, mtime))


def test_save_state_records_whether_the_session_has_a_preview(tmp_path):
    runtime.save_state(_opts(home_dir=tmp_path), None, owner="w")
    assert json.loads(runtime.STATE_FILE.read_text())["preview"] is True
    runtime.save_state(_opts(home_dir=tmp_path, env={"PS_THUMBNAIL": "disabled"}), None,
                       owner="w")
    assert json.loads(runtime.STATE_FILE.read_text())["preview"] is False


def test_first_frame_is_a_preview_frame_of_this_session(tmp_path):
    state = {"home_dir": str(tmp_path), "started": 1_000_000, "preview": True}
    assert runtime.first_frame(state) is False                 # no frame yet
    _frame(tmp_path, "thumb.png", 999_990)
    assert runtime.first_frame(state) is False                 # the previous session's
    _frame(tmp_path, "thumb.png", 1_000_002)
    assert runtime.first_frame(state) is True


def test_first_frame_is_unknown_without_a_preview(tmp_path):
    """Nothing writes a frame then: False would read as never ready."""
    assert runtime.first_frame({"home_dir": str(tmp_path), "started": 1,
                                "preview": False}) is None
    assert runtime.first_frame({"home_dir": str(tmp_path), "started": 1}) is None
    assert runtime.first_frame({}) is None


def test_app_launched_reads_the_client_mode_of_this_session(tmp_path):
    state = {"home_dir": str(tmp_path), "started": 1_000_000}
    assert runtime.app_launched(state) is False
    _frame(tmp_path, "client-mode", 999_000)
    assert runtime.app_launched(state) is False
    _frame(tmp_path, "client-mode", 1_000_001)
    assert runtime.app_launched(state) is True
