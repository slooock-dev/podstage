"""Environment validation for podstage.

``podstage doctor`` checks that everything the container-based streaming
pipeline needs is present *before* anything tries to stream. Checks carry an
optional ``fix``, a ready-made (usually sudo) command line. ``podstage
setup`` aggregates those into a guided one-shot script. Host-side gamescope/
labwc/sunshine are NOT checked anymore: they live inside the runtime image.
"""

import getpass
import glob
import json
import os
import platform
import re
import shutil
import socket
import subprocess
from collections.abc import Callable
from dataclasses import dataclass
from enum import Enum
from pathlib import Path

from .. import config
from . import (
    backends,
    games,
    hostshortcuts,
    provisioner,
    runtime,
    savesync,
    steam,
    udev,
)

CDI_SPEC = Path("/etc/cdi/nvidia.yaml")

# Fix placeholder for the udev rules: the per-user OWNER rule must be
# generated first, so the real install commands come from `podstage setup`
# (CLI) or the pkexec button on the GUI's Setup page.
UDEV_FIX = "podstage setup   # stages the udev rules and prints the install commands"


class Status(str, Enum):
    OK = "OK"
    WARN = "WARN"
    FAIL = "FAIL"
    # A fact about a path this install does not take. See run_all() for how
    # severity is decided.
    INFO = "INFO"


# Check groups, in the order they are meant to be worked through. The host
# has to be right before any backend can stream, so backend groups come last.
# Labels are the GUI's business (they get translated there). Doctor only says
# which group a check belongs to.
GROUP_HOST = "host"
GROUP_STREAMING = "streaming"
GROUP_WEB = "web"
GROUP_ORDER = [GROUP_HOST, GROUP_STREAMING, backends.SUNSHINE.name,
               backends.MOONSHINE.name, GROUP_WEB]


@dataclass
class CheckResult:
    name: str
    status: Status
    detail: str
    fix: str = ""  # ready-made command that resolves a WARN/FAIL
    group: str = GROUP_HOST  # one of GROUP_ORDER


def _run(cmd: list[str], timeout: int = 10) -> tuple[int, str]:
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout,
                           check=False)
        return p.returncode, (p.stdout + p.stderr).strip()
    except (OSError, subprocess.SubprocessError) as e:
        return 127, str(e)


# -- container runtime ------------------------------------------------------

def check_podman() -> CheckResult:
    if not shutil.which("podman"):
        return CheckResult("podman", Status.FAIL, "not found, the runtime is a podman container")
    _, ver = _run(["podman", "--version"])
    # Overlay volume options (:O with upperdir=) need podman ≥ 4. Older
    # podman silently ignores them.
    m = re.search(r"(\d+)\.(\d+)", ver or "")
    if m and int(m.group(1)) < 4:
        return CheckResult("podman", Status.FAIL,
                           f"{ver}, overlay volume mounts need podman ≥ 4")
    return CheckResult("podman", Status.OK, ver or "present")


def configured_backends() -> set[str]:
    """Backends the configured profiles actually use. Empty/unreadable config
    → the default, since that is what a first session will run.

    Every backend is CHECKED regardless (see run_all). This only decides how
    severely a missing prerequisite is reported.
    """
    try:
        used = {s.backend
                for s in config.AppConfig.load(config.CONFIG_FILE).sessions}
    except (OSError, ValueError, TypeError, config.ConfigInvalid):
        used = set()
    return used or {backends.DEFAULT}


def config_signature(cfg: "config.AppConfig") -> tuple:
    """The config bits the checks actually read, so a caller can tell whether
    a config change can change any result.

    The GUI re-runs the checks on this and nothing else: the Setup page saves
    on every toggle it owns, and a container probe per toggle is a storm for
    no gain.
    """
    return (
        tuple(sorted((s.name, s.backend, s.sunshine_port_base)
                     for s in cfg.sessions)),
        bool(cfg.experimental.get("gamepad_ds5")),   # check_uhid reads this
        (cfg.web.enabled, cfg.web.bind, cfg.web.port),  # the web checks
    )


def check_image() -> CheckResult:
    # Shown even for an install whose profiles all use another backend, as
    # long as that backend's image is built FROM this one (see run_all).
    role = ("" if backends.SUNSHINE.name in configured_backends()
            else " (base image for the moonshine backend)")
    rc, _ = _run(["podman", "image", "exists", runtime.DEFAULT_IMAGE])
    if rc != 0:
        return CheckResult(
            "image", Status.FAIL,
            f"{runtime.DEFAULT_IMAGE} not built yet{role}",
            fix="podstage runtime build",
        )
    _, img_id = _run(["podman", "image", "inspect", "--format", "{{.Id}}", runtime.DEFAULT_IMAGE])
    # Hash label vs. current sources. Unlabeled (plain podman build) counts
    # as stale too.
    if runtime.image_is_stale():
        return CheckResult(
            "image", Status.WARN,
            f"image is stale{role}, containers/runtime/ changed since it was built",
            fix="podstage runtime build",
        )
    return CheckResult("image", Status.OK, f"present: {img_id[:12]}{role}")


def game_problems(sc: "config.SessionConfig", steam_root: Path | None = None,
                  app: "config.AppConfig | None" = None,
                  running: bool = False) -> list[str]:
    """What keeps one sandbox's non-Steam games from starting.

    ``steam_root`` (the host Steam, None: looked up when a taken-over game
    needs it), ``app`` (None: loaded then) and ``running`` (this sandbox's
    session runs now) only matter for taken-over games.
    """
    out: list[str] = []
    try:
        sc.validate_games()
    except ValueError as e:
        return [str(e)]
    home = sc.home_dir()
    usable = provisioner.usable_compat_tools(home)
    image = backends.get_or_default(sc.backend).image
    has_umu = None
    for g in sc.games:
        if games.target_missing(g):
            out.append(f"{g.id}: target missing ({games.target(g)})")
        try:
            rows = games.game_mount_rows(g)
        except ValueError as e:
            out.append(str(e))
            rows = []
        out += [f"{g.id}: folder missing ({r.path})" for r in rows
                if not r.path.is_dir() and r.origin != "target"]
        tool = g.compat_tool.strip()
        if g.kind == "proton" and tool and not provisioner.compat_tool_usable(tool, usable):
            out.append(f"{g.id}: compat tool {tool} is not in the sandbox")
        if g.kind == "umu":
            if has_umu is None:
                has_umu = bool(runtime.image_label(image, "podstage.umu-version"))
            if not has_umu:
                out.append(f"{g.id}: {image} has no umu-run (podstage runtime build)")
        out += _save_findings(sc, g)[0]
        out += _takeover_findings(sc, g, steam_root)[0]
    out += _takeover_sandbox_problems(sc, steam_root, app, running)
    for hit in games.host_lock_hits(sc.games):
        out.append(f"{hit.game.id}: running on the desktop (pid {hit.pid})")
    return out


def _is_takeover(g: "config.GameEntry") -> bool:
    return bool(g.shared_prefix.strip() or g.own_files or g.desktop_appid)


def _shared(sc: "config.SessionConfig") -> list["config.GameEntry"]:
    return [g for g in sc.games if games.takes_over(g)]


def _takeover_findings(sc: "config.SessionConfig", g: "config.GameEntry",
                       steam_root: Path | None) -> tuple[list[str], list[str]]:
    """``(problems, notes)`` of one taken-over game. Read-only. A prefix
    folder that is missing altogether is already the "folder missing" line."""
    problems: list[str] = []
    notes: list[str] = []
    if not _is_takeover(g):
        return problems, notes
    prefix = g.shared_prefix.strip()
    if g.kind == "proton" and prefix:
        data = Path(games.expand(prefix))
        if data.is_dir() and not (data / "pfx").is_dir():
            problems.append(f"{g.id}: shared prefix {data} is missing or has "
                            "no pfx/")
        if not g.host_lock:
            problems.append(f"{g.id}: shared prefix without host_lock, only "
                            "the prefix check guards it")
        own = f"compatdata/{games.shortcut_appid(g)}/pfx"
        used = games.own_prefix_used(sc.home_dir(), g)
        if used:
            problems.append(f"{g.id}: the sandbox ran its own prefix ({own}) "
                            "after the takeover, Steam did not use the shared "
                            "prefix")
        elif used is False:
            notes.append(f"{g.id}: {own} is left from before the takeover "
                         "and unused; it holds the sandbox's earlier saves")
    tool = g.compat_tool.strip()
    root = steam_root if steam_root is not None else steam.find_steam_root()
    if (g.kind == "proton" and tool and root is not None
            and not provisioner.compat_tool_usable(
                tool, hostshortcuts._host_tools(root))):
        problems.append(f"{g.id}: compat tool {tool} is not on the host")
    if g.desktop_appid and root is not None:
        found = hostshortcuts.read_host_shortcuts(root)
        # An unreadable host side says nothing about this shortcut.
        if not found.reason:
            sh = next((s for s in found.items if s.appid == g.desktop_appid),
                      None)
            if sh is None:
                notes.append(f"{g.id}: desktop shortcut {g.desktop_appid} is gone")
            elif tool and sh.tool and sh.tool != tool:
                problems.append(
                    f"{g.id}: the desktop runs it with {sh.tool}, the entry "
                    f"with {tool}; Proton converts the prefix at every side "
                    "switch")
    if (g.kind == "proton" and tool and not sc.library_rw
            and provisioner.compat_tool_usable(tool, set())):
        problems.append(f"{g.id}: official Proton in an overlay sandbox, "
                        "switch the sandbox to library_rw")
    problems += games.own_file_problems(g)
    for of in games.own_files_state(sc.name, g):
        if of.not_regular:
            problems.append(f"{g.id}: own file {of.host} is a link or a "
                            "folder on the desktop, the session uses the "
                            "desktop's")
        elif of.desktop_missing:
            problems.append(f"{g.id}: own file {of.host} is missing on the "
                            "desktop")
        elif of.copied is None:
            notes.append(f"{g.id}: own copy of {of.host} is made at the next "
                         "session start")
    return problems, notes


def _takeover_sandbox_problems(sc: "config.SessionConfig",
                               steam_root: Path | None,
                               app: "config.AppConfig | None",
                               running: bool) -> list[str]:
    """Taken-over facts of the whole sandbox: the ``/home`` link and the
    desktop Steam account. A prefix hit on the desktop is the "running on the
    desktop" line, not repeated here."""
    shared = _shared(sc)
    if not shared:
        return []
    out: list[str] = []
    link = games.home_link_problem()
    if link:
        out.append(link)
    if app is None:
        app = config.AppConfig.load(config.CONFIG_FILE)
    if not app.close_desktop_steam and games.same_steam_account(
            sc.home_dir(), steam_root):
        out.append("close_desktop_steam is off and host and sandbox use the "
                   "same Steam account; taken-over games are refused at "
                   "session start")
    elif running and games.desktop_conflicts(
            sc, host_root=steam_root).steam_same_account:
        out.append("desktop Steam runs with the sandbox's account; desktop "
                   "game starts die until it restarts")
    return out


def _save_findings(sc: "config.SessionConfig",
                   g: "config.GameEntry") -> tuple[list[str], list[str]]:
    """``(problems, notes)`` of one game's save sync. Read-only: a missing
    host folder is classified (games.missing_host_folder), never created."""
    problems: list[str] = []
    notes: list[str] = []
    if not g.saves:
        return problems, notes
    if savesync.status(config.saves_vault(sc.name, g.id))["status"] == "conflict":
        problems.append(f"{g.id}: save conflict open (podstage game saves "
                        f"{sc.name} {g.id} resolve --keep host|sandbox)")
    for i, pair in enumerate(g.saves):
        host = games.host_save_path(pair)
        if host.is_dir():
            continue
        verdict, reason = games.missing_host_folder(
            host, games.pair_synced(sc.name, g, i))
        if verdict == "pending":
            notes.append(f"{g.id}: save folder {host} {reason}, pending")
        elif verdict == "create":
            notes.append(f"{g.id}: save folder {host} is missing, created "
                         "at the next session start")
        else:
            problems.append(f"{g.id}: save folder {host} {reason}")
    return problems, notes


def game_notes(sc: "config.SessionConfig",
               steam_root: Path | None = None) -> list[str]:
    """Facts about one sandbox's games that need no action: host save
    folders that the next start creates or that wait for their prefix, own
    copies the next start makes, a desktop shortcut that is gone, an own
    prefix left from before a takeover."""
    try:
        sc.validate_games()
    except ValueError:
        return []
    return [n for g in sc.games
            for n in _save_findings(sc, g)[1] + _takeover_findings(sc, g, steam_root)[1]]


def check_games() -> CheckResult:
    cfg = config.AppConfig.load(config.CONFIG_FILE)
    with_games = [sc for sc in cfg.sessions if sc.games]
    if not with_games:
        return CheckResult("non-Steam games", Status.OK, "none configured")
    st = runtime.status()
    problems = [f"{sc.name}/{p}" for sc in with_games for p in game_problems(
        sc, app=cfg, running=st.running and st.client in (None, "", sc.name))]
    notes = [f"{sc.name}/{n}" for sc in with_games for n in game_notes(sc)]
    total = sum(len(sc.games) for sc in with_games)
    if problems:
        return CheckResult("non-Steam games", Status.WARN,
                           "; ".join(problems + notes))
    if notes:
        return CheckResult("non-Steam games", Status.INFO,
                           f"{total} ready; " + "; ".join(notes))
    return CheckResult("non-Steam games", Status.OK, f"{total} ready")


STALE_IMAGE_FIX = "podstage runtime prune-images"


def check_stale_images() -> CheckResult:
    """Images left over from earlier `podstage runtime build` runs.

    Every rebuild produces one and nothing else reports them. Decimal GB to
    match `podman images`; the size is an upper bound, superseded runtime and
    moonshine builds share base layers. The fix goes through the CLI because
    the removal needs the running-session guard in
    :func:`runtime.prune_stale_images`.
    """
    found = runtime.stale_images()
    if not found:
        return CheckResult("stale images", Status.OK, "none")
    total = sum(b for _, b in found)
    return CheckResult(
        "stale images", Status.WARN,
        f"{len(found)} superseded podstage build(s) from earlier rebuilds, "
        f"up to {total / 1e9:.1f} GB reclaimable",
        fix=STALE_IMAGE_FIX,
    )


# -- moonshine backend ------------------------------------------------------
#
# Every backend is checked regardless of what the profiles use. Unused only
# lowers severity, see run_all().

MOONSHINE_BUILD_FIX = "podstage runtime build --backend moonshine"


def _severity(backend: str, problem: Status) -> Status:
    """A gap only blocks when a profile actually needs that backend."""
    return problem if backend in configured_backends() else Status.INFO


def _unused_note(backend: str) -> str:
    return "" if backend in configured_backends() else " (no profile uses it)"


def check_moonshine_image() -> CheckResult:
    spec = backends.MOONSHINE
    in_use = spec.name in configured_backends()
    note = _unused_note(spec.name)
    rc, _ = _run(["podman", "image", "exists", spec.image])
    if rc != 0:
        return CheckResult("moonshine image", _severity(spec.name, Status.FAIL),
                           f"{spec.image} not built yet{note}",
                           fix=MOONSHINE_BUILD_FIX if in_use else "")
    if runtime.image_is_stale(backend=spec.name):
        return CheckResult("moonshine image", _severity(spec.name, Status.WARN),
                           f"image is stale{note}, {spec.src_subdir}/ changed "
                           "since it was built",
                           fix=MOONSHINE_BUILD_FIX if in_use else "")
    _, img_id = _run(["podman", "image", "inspect", "--format", "{{.Id}}", spec.image])
    return CheckResult("moonshine image", Status.OK, f"present: {img_id[:12]}")


# Vulkan video encode is asked of the RUNTIME image, not of moonshine's: it
# ships vulkaninfo, everyone has it built, and it answers in well under a
# second where moonshine's own health check needs its image and four times as
# long. Same question either way, since both end up at the driver.
_VK_ENCODE_QUEUE = "QUEUE_VIDEO_ENCODE_BIT_KHR"
_VK_CODECS = {"VK_KHR_video_encode_h264": "H.264",
              "VK_KHR_video_encode_h265": "HEVC",
              "VK_KHR_video_encode_av1": "AV1"}


def _vulkaninfo_argv() -> list[str]:
    """A throwaway container running vulkaninfo with the session's GPU wiring
    (core/runtime.container_flags) minus display access: vulkaninfo's
    VK_KHR_display pass otherwise probes the host connectors and briefly wakes
    disabled monitors on every doctor run. Mesa gets render nodes instead of
    all of /dev/dri. NVIDIA needs a /dev/nvidia-modeset that is /dev/null: the
    ICD accepts it as zero displays, a missing node makes it segfault. The
    ``--device`` stand-in only holds with CDI specs that list the node by path;
    specs that carry its major/minor (nvidia-container-toolkit >= 1.20) win
    over it silently, so a root shell bind-mounts /dev/null over whatever node
    CDI created before exec'ing vulkaninfo."""
    vulkaninfo = ["--entrypoint", "/usr/sbin/vulkaninfo", runtime.DEFAULT_IMAGE]
    if runtime.gpu_vendor() in runtime.MESA_VENDORS:
        devices = [flag for node in sorted(glob.glob("/dev/dri/renderD*"))
                   for flag in ("--device", node)]
    else:
        devices = ["--device", "nvidia.com/gpu=all",
                   "--device", "/dev/null:/dev/nvidia-modeset",
                   "--user", "0", "--cap-add", "SYS_ADMIN"]
        vulkaninfo = ["--entrypoint", "/bin/sh", runtime.DEFAULT_IMAGE, "-c",
                      ("mount --bind /dev/null /dev/nvidia-modeset"
                       " && exec /usr/sbin/vulkaninfo")]
    return (["podman", "run", "--rm", "--name", "podstage-vulkan-doctor"]
            + devices
            + ["--security-opt", "label=disable", "--userns=keep-id"]
            + vulkaninfo)


def parse_video_encode(out: str) -> tuple[bool, list[str]]:
    """``(has_encode_queue, codecs)`` from vulkaninfo output.

    Both halves matter: the queue flag says the GPU can encode at all, the
    extensions say in which formats.
    """
    has_queue = _VK_ENCODE_QUEUE in out
    codecs = [label for ext, label in _VK_CODECS.items() if ext in out]
    return has_queue, codecs


# moonshine validates every cached Vulkan DMA-BUF import with kcmp(2), which
# a session gets through runtime.ensure_seccomp_profile. Without it moonshine
# falls back to comparing inode numbers, so a blocked syscall is a warning,
# not a broken session.
#
# x86_64 syscall number. Another architecture needs its own, so the probe
# reports "not checked" instead of calling something else by that number.
_KCMP_NR_X86_64 = 312
_KCMP_PROBE = (
    "import ctypes,os;"
    "l=ctypes.CDLL('libc.so.6',use_errno=True);p=os.getpid();"
    "a=os.open('/dev/null',os.O_RDONLY);b=os.dup(a);"
    f"r=l.syscall({_KCMP_NR_X86_64},p,p,0,a,b);"
    "print('ok' if r==0 else 'errno=%d' % ctypes.get_errno())"
)


def check_moonshine_kcmp() -> CheckResult:
    """Does kcmp(2) answer inside the container the moonshine backend gets?

    Probes with the profile a session would use, so green means the session
    has the syscall too.
    """
    name = backends.MOONSHINE.name
    if platform.machine() != "x86_64":
        return CheckResult("moonshine kcmp", Status.OK,
                           f"not checked on {platform.machine()}")
    if _run(["podman", "image", "exists", runtime.DEFAULT_IMAGE])[0] != 0:
        return CheckResult("moonshine kcmp", Status.OK,
                           "not checked yet, needs the runtime image")
    profile = runtime.ensure_seccomp_profile()
    if profile is None:
        return CheckResult(
            "moonshine kcmp", _severity(name, Status.FAIL),
            "podman's default seccomp profile could not be read, so the "
            "session profile cannot be derived from it (`podman info`, "
            "host.security.seccompProfilePath)")
    rc, out = _run(["podman", "run", "--rm", "--name", "podstage-kcmp-doctor",
                    "--userns=keep-id", "--security-opt", "label=disable",
                    "--security-opt", f"seccomp={profile}",
                    "--entrypoint", "/usr/bin/python3", runtime.DEFAULT_IMAGE,
                    "-c", _KCMP_PROBE], timeout=120)
    if "ok" in out:
        return CheckResult("moonshine kcmp", Status.OK,
                           "kcmp(2) answers under the generated seccomp profile")
    if rc != 0 and "errno=" not in out:
        return CheckResult("moonshine kcmp", Status.WARN,
                           f"probe could not be run (exit {rc})")
    return CheckResult(
        "moonshine kcmp", _severity(name, Status.WARN),
        f"kcmp(2) stays blocked under the generated profile ({out.strip()}), "
        "so moonshine's DMA-BUF import cache compares inode numbers instead. "
        "A kernel without CONFIG_CHECKPOINT_RESTORE causes this")


# moonshine (v0.20+) starts every application in a bwrap sandbox and refuses
# to start at all unless bwrap can nest a second sandbox inside it, which
# Steam's games need. Same probe moonshine runs (sandbox::check), under the
# flags a session gets: keep-id, the generated seccomp profile,
# unmask=/proc/* and the GPU wiring. The GPU is not optional here: NVIDIA's
# system CDI spec alone makes the probe fail (runtime.CDI_SPEC_DIR).
_BWRAP_PROBE = ("bwrap --unshare-user --unshare-pid --bind / / --dev /dev"
                " --proc /proc bwrap --unshare-user --dev-bind / / true"
                " && echo nested-ok")


def check_moonshine_sandbox() -> CheckResult:
    """Can moonshine's app sandbox run inside the session container?"""
    name = backends.MOONSHINE.name
    if _run(["podman", "image", "exists", runtime.DEFAULT_IMAGE])[0] != 0:
        return CheckResult("moonshine sandbox", Status.OK,
                           "not checked yet, needs the runtime image")
    argv = ["podman"]
    nvidia = runtime.gpu_vendor() not in runtime.MESA_VENDORS
    if nvidia:
        spec_dir = runtime.ensure_cdi_spec()
        if spec_dir is None:
            return CheckResult(
                "moonshine sandbox", _severity(name, Status.FAIL),
                "nvidia-ctk could not generate a CDI spec without the "
                f"{runtime.CDI_DROPPED_HOOK} hook, and with it moonshine's "
                "sandbox cannot mount /proc (moonshine refuses to start)")
        argv += ["--cdi-spec-dir", str(spec_dir)]
    argv += ["run", "--rm", "--name", "podstage-bwrap-doctor",
             "--userns=keep-id", "--security-opt", "label=disable"]
    argv += (["--device", "nvidia.com/gpu=all"] if nvidia
             else ["--device", "/dev/dri"])
    profile = runtime.ensure_seccomp_profile()
    if profile is not None:
        argv += ["--security-opt", f"seccomp={profile}"]
    if backends.MOONSHINE.nested_procfs:
        argv += ["--security-opt", "unmask=/proc/*"]
    argv += ["--entrypoint", "/bin/sh", runtime.DEFAULT_IMAGE, "-c", _BWRAP_PROBE]
    rc, out = _run(argv, timeout=120)
    if "nested-ok" in out:
        return CheckResult("moonshine sandbox", Status.OK,
                           "bwrap nests inside the session container")
    if rc != 0 and "bwrap" not in out:
        return CheckResult("moonshine sandbox", Status.WARN,
                           f"probe could not be run (exit {rc})")
    return CheckResult(
        "moonshine sandbox", _severity(name, Status.FAIL),
        f"bwrap cannot nest in the container ({out.strip()[:160]}), so "
        "moonshine refuses to start. Unprivileged user namespaces must be "
        "allowed (sysctl user.max_user_namespaces, AppArmor on Ubuntu)")


CUSE_DEV = Path("/dev/cuse")
CUSE_SYS = Path("/sys/class/misc/cuse")   # present once the module is loaded


def check_moonshine_cuse() -> CheckResult:
    """moonshine binds a per-session CUSE proxy at /dev/uinput in its app
    sandbox. Without /dev/cuse access moonshine only logs a warning and the
    stream still starts, but Steam Input cannot create its virtual controllers,
    a silent loss nobody traces back to a device node."""
    name = backends.MOONSHINE.name
    dev = CUSE_DEV
    if not dev.exists():
        return CheckResult(
            "moonshine cuse", _severity(name, Status.WARN),
            "/dev/cuse missing (cuse kernel module), Steam Input in the "
            "stream cannot create virtual controllers",
            fix="sudo modprobe cuse")
    if os.access(dev, os.R_OK | os.W_OK):
        return CheckResult("moonshine cuse", Status.OK, "/dev/cuse accessible")
    if not CUSE_SYS.exists():
        return CheckResult(
            "moonshine cuse", _severity(name, Status.WARN),
            "cuse module not loaded, so /dev/cuse is the root-only static "
            "node and Steam Input in the stream cannot create virtual "
            "controllers. The udev install loads it and adds it to "
            f"{udev.MODULES_DEST}",
            fix=UDEV_FIX)
    return CheckResult(
        "moonshine cuse", _severity(name, Status.WARN),
        "/dev/cuse not accessible, Steam Input in the stream cannot create "
        "virtual controllers. The generated owner rule grants it (reinstall "
        "the udev rules)",
        fix=UDEV_FIX)


def check_moonshine_gpu() -> CheckResult:
    """Can this GPU run moonshine at all?

    moonshine encodes through Vulkan Video, which needs NVIDIA RTX, AMD
    RDNA2+ or Intel Arc. Every older GPU streams fine through sunshine's
    NVENC/VAAPI path and cannot use this backend, so this is a hardware fact
    to surface before the choice is made, not something a fix can resolve.
    """
    name = backends.MOONSHINE.name
    if _run(["podman", "image", "exists", runtime.DEFAULT_IMAGE])[0] != 0:
        # Nothing to probe with yet. The runtime image row says so already.
        return CheckResult("moonshine gpu", Status.OK,
                           "not checked yet, needs the runtime image")
    rc, out = _run(_vulkaninfo_argv(), timeout=120)
    has_queue, codecs = parse_video_encode(out)
    if has_queue and codecs:
        return CheckResult("moonshine gpu", Status.OK,
                           "Vulkan video encode: " + ", ".join(codecs))
    if rc != 0 and not out.strip():
        return CheckResult("moonshine gpu", Status.WARN,
                           f"vulkaninfo could not be run (exit {rc})")
    return CheckResult(
        "moonshine gpu", _severity(name, Status.FAIL),
        "this GPU has no Vulkan video-encode queue, so the moonshine backend "
        "cannot run here. The sunshine backend is unaffected")


def check_udev_rules() -> CheckResult:
    """Both host udev rules must be installed: the static seat9 rule (input
    isolation) and the generated per-user OWNER rule (rootless device
    access: without it sunshine cannot open /dev/uinput and the stream has
    no input at all)."""
    if not udev.STATIC_DEST.exists():
        return CheckResult(
            "udev rules", Status.FAIL,
            f"{udev.STATIC_DEST.name} missing, client input would control the DESKTOP",
            fix=UDEV_FIX,
        )
    # Matched per rule line, not against the shipped text: a device the
    # installed rule does not pin stays on seat0 and the desktop receives
    # the client's input, silently. A sunshine start refuses on the same
    # result (runtime.start).
    unpinned = udev.unpinned_devices()
    if unpinned:
        return CheckResult(
            "udev rules", Status.FAIL,
            "installed seat rule is outdated: it does not pin "
            f"{', '.join(unpinned)} to seat9, so the desktop receives the "
            "client's input from those devices",
            fix=UDEV_FIX,
        )
    if not udev.OWNER_DEST.exists():
        return CheckResult(
            "udev rules", Status.FAIL,
            f"{udev.OWNER_DEST.name} missing, the container cannot open "
            "/dev/uinput or the streaming devices (no client input)",
            fix=UDEV_FIX,
        )
    try:
        owner_text = udev.OWNER_DEST.read_text()
    except OSError:
        owner_text = ""
    user = getpass.getuser()
    if f'OWNER="{user}"' not in owner_text:
        return CheckResult(
            "udev rules", Status.FAIL,
            f"installed owner rule does not grant user '{user}'. Regenerate it",
            fix=UDEV_FIX,
        )
    unowned = udev.missing_matches(owner_text, udev.owner_action(user))
    if unowned:
        return CheckResult(
            "udev rules", Status.FAIL,
            "installed owner rule is outdated: it does not own "
            f"{', '.join(unowned)}, so the container cannot open those "
            "devices (no client input)",
            fix=UDEV_FIX,
        )
    if not udev.MODULES_DEST.exists():
        return CheckResult(
            "udev rules", Status.WARN,
            f"{udev.MODULES_DEST} missing, so the cuse module is not loaded "
            "at boot. Reinstall the udev rules",
            fix=UDEV_FIX,
        )
    if owner_text != udev.owner_rule_text(user):
        # Generated text, so any difference means an older podstage wrote it
        # (or a hand edit). It still grants the basics, which is why this
        # stays a warning, but a device added since (/dev/cuse) is missing
        # and only shows up as a feature that silently does not work.
        return CheckResult(
            "udev rules", Status.WARN,
            f"installed {udev.OWNER_DEST.name} is outdated, reinstall it to "
            "pick up the devices added since",
            fix=UDEV_FIX,
        )
    return CheckResult("udev rules", Status.OK,
                       f"{udev.STATIC_DEST.name} + {udev.OWNER_DEST.name} (seat9 + owner DAC)")


def check_mdns() -> CheckResult:
    """moonlight auto-discovery: the host announces via avahi, so the host
    firewall must let mDNS (UDP 5353) in. Add-by-IP works without it."""
    if _firewalld_running():
        fix = ("sudo firewall-cmd --permanent --add-service=mdns "
               "&& sudo firewall-cmd --reload")
        rc, out = _run(["firewall-cmd", "--query-service=mdns"])
        if rc == 0 and out.strip().endswith("yes"):
            return CheckResult("mdns firewall", Status.OK,
                               "mDNS allowed (auto-discovery works)")
        return CheckResult("mdns firewall", Status.WARN,
                           "mDNS blocked, Moonlight won't auto-discover "
                           "(add-by-IP still works)", fix=fix)
    if ufw_enabled():
        fix = f"sudo ufw allow {MDNS_PORT}/udp"
        ranges = ufw_open_ranges()
        if ranges is None:
            if _ufw_fix_recorded("mdns firewall"):
                return CheckResult("mdns firewall", Status.OK,
                                   "mDNS applied by podstage, not verifiable "
                                   "without root")
            return CheckResult("mdns firewall", Status.WARN,
                               "ufw is active and its rule list is not readable, "
                               "so mDNS cannot be verified", fix=fix)
        if _fw_covered(MDNS_PORT, "udp", ranges):
            return CheckResult("mdns firewall", Status.OK,
                               "mDNS allowed (auto-discovery works)")
        return CheckResult("mdns firewall", Status.WARN,
                           "mDNS blocked by ufw, Moonlight won't auto-discover "
                           "(add-by-IP still works)", fix=fix)
    return CheckResult("mdns firewall", Status.OK, "no host firewall running")


# Ports moonlight needs, as offsets from a profile's base port
# (backends.STREAM_*_OFFSETS). A custom base shifts the whole set. Both
# backends use the same block. The default base (47989) yields
# TCP 47984/47989/48010 and UDP 47998-48000/48100/48200.
_STREAM_TCP_OFFSETS = backends.STREAM_TCP_OFFSETS
_STREAM_UDP_OFFSETS = backends.STREAM_UDP_OFFSETS


def stream_port_bases() -> list[int]:
    """The moonlight base ports the firewall must cover: one per configured
    session profile, or the default base with no (readable) config."""
    try:
        bases = {s.sunshine_port_base
                 for s in config.AppConfig.load(config.CONFIG_FILE).sessions}
    except (OSError, ValueError, TypeError, config.ConfigInvalid):
        bases = set()
    return sorted(bases) or [runtime.DEFAULT_STREAM_PORT]


def stream_ports() -> tuple[list[int], list[int]]:
    """``(tcp, udp)`` stream ports for every configured base port."""
    bases = stream_port_bases()
    tcp = sorted({b + o for b in bases for o in _STREAM_TCP_OFFSETS})
    udp = sorted({b + o for b in bases for o in _STREAM_UDP_OFFSETS})
    return tcp, udp


def _stream_fw_fix(tcp: list[int], udp: list[int]) -> str:
    adds = ([f"--add-port={p}/tcp" for p in tcp]
            + [f"--add-port={p}/udp" for p in udp])
    return ("sudo firewall-cmd --permanent " + " ".join(adds)
            + " && sudo firewall-cmd --reload")


def _fw_open_ranges(list_ports_out: str) -> dict[str, list[tuple[int, int]]]:
    """Parse ``firewall-cmd --list-ports`` tokens (e.g. ``1025-65535/tcp``) into
    ``{proto: [(lo, hi), ...]}`` so a broad range counts as covering a port."""
    ranges: dict[str, list[tuple[int, int]]] = {"tcp": [], "udp": []}
    for tok in list_ports_out.split():
        rng, _, proto = tok.partition("/")
        if proto not in ranges:
            continue
        lo, _, hi = rng.partition("-")
        try:
            ranges[proto].append((int(lo), int(hi) if hi else int(lo)))
        except ValueError:
            continue
    return ranges


def _fw_covered(port: int, proto: str, ranges: dict[str, list[tuple[int, int]]]) -> bool:
    return any(lo <= port <= hi for lo, hi in ranges.get(proto, []))


# ufw keeps its enabled flag world-readable and its rule list root-owned on
# most distros, so detection works unprivileged while verification may not.
MDNS_PORT = 5353
UFW_CONF = Path("/etc/ufw/ufw.conf")
UFW_USER_RULES = Path("/etc/ufw/user.rules")
# Debian keeps ufw in /usr/sbin, which is not on a regular user's PATH.
UFW_PATH_DIRS = ("/usr/sbin", "/sbin")

# What podstage itself opened through ufw, keyed by the check name. With a
# root-only rule file the checks cannot verify their own work, so they record
# it here and report "applied, not verifiable" instead of a warning the user
# has no way to clear.
UFW_FIX_STATE = config.DATA_DIR / "ufw-fix.json"


def _ufw_fix_state() -> dict:
    try:
        state = json.loads(UFW_FIX_STATE.read_text())
    except (OSError, json.JSONDecodeError):
        return {}
    return state if isinstance(state, dict) else {}


def record_ufw_fix(check: str) -> None:
    """Remember that podstage applied the ufw fix of ``check``.

    The stream fixes are recorded with the ports they opened, so a later
    profile with a different base port does not inherit the claim.
    """
    state = _ufw_fix_state()
    if check == "stream firewall":
        tcp, udp = stream_ports()
        state[check] = [f"{p}/tcp" for p in tcp] + [f"{p}/udp" for p in udp]
    elif check == "web firewall":
        state[check] = [f"{_web_settings().port}/tcp"]
    else:
        state[check] = True
    try:
        UFW_FIX_STATE.parent.mkdir(parents=True, exist_ok=True)
        UFW_FIX_STATE.write_text(json.dumps(state))
    except OSError:
        pass  # an unwritable data dir must not fail the fix that just worked


def _ufw_fix_recorded(check: str, ports: list[str] | None = None) -> bool:
    """Whether podstage already applied ``check``'s fix through ufw.

    With ``ports`` the record has to cover every one of them, otherwise an
    earlier fix for a different base port would hide a real gap.
    """
    applied = _ufw_fix_state().get(check)
    if ports is None:
        return applied is True
    return isinstance(applied, list) and set(ports) <= set(applied)


def ufw_applied_ports() -> list[str]:
    """The stream and web service ports podstage itself opened through ufw,
    from its record.

    Ownership comes from this record and never from the rule file: a rule that
    merely matches a stream port looks exactly like one of podstage's own, so
    the rules cannot tell whose allow it is.
    """
    state = _ufw_fix_state()
    ports: list[str] = []
    for check in ("stream firewall", "web firewall"):
        applied = state.get(check)
        if isinstance(applied, list):
            ports += [p for p in applied if isinstance(p, str) and p not in ports]
    return ports


def ufw_mdns_applied() -> bool:
    """Whether podstage itself opened the mDNS port through ufw."""
    return _ufw_fix_state().get("mdns firewall") is True


def _which_ufw() -> str | None:
    """``ufw`` as the login session would not see it: the sbin dirs count."""
    path = os.environ.get("PATH", "")
    dirs = ":".join((path, *UFW_PATH_DIRS) if path else UFW_PATH_DIRS)
    return shutil.which("ufw", path=dirs)


def _firewalld_running() -> bool:
    rc, state = _run(["firewall-cmd", "--state"])
    return rc == 0 and "running" in state


def ufw_enabled() -> bool:
    """ufw is enabled when it is installed and its config opts in."""
    if _which_ufw() is None:
        return False
    try:
        text = UFW_CONF.read_text(errors="replace")
    except OSError:
        return False
    return bool(re.search(r"^\s*ENABLED\s*=\s*[\"']?yes", text,
                         re.IGNORECASE | re.MULTILINE))


# A rule narrowed by source, destination, interface or a rate limit applies to
# part of the traffic only, so it never proves the port is globally open.
_UFW_RESTRICTIONS = re.compile(
    r"(?:^|\s)(?:-s|-d|-i|-o|--in-interface|--out-interface)(?=\s|$)"
    r"|(?:^|\s)-m\s+limit(?=\s|$)")
_UFW_BLOCK = re.compile(r"-j\s+(?:DROP|REJECT)(?=\s|$)")


def _ufw_rule_ports(line: str) -> tuple[str, list[tuple[int, int]]] | None:
    """``(proto, [(lo, hi), ...])`` of a ``ufw-user-input`` rule line.

    ufw writes either a single ``--dport``, a ``--dport lo:hi`` range or a
    ``--dports a,b,c`` list.
    """
    proto = re.search(r"(?:^|\s)-p\s+(tcp|udp)(?=\s|$)", line)
    if not proto:
        return None
    spans: list[tuple[int, int]] = []
    for token in re.findall(r"--dports?\s+([0-9:,]+)", line):
        for part in token.split(","):
            lo, _, hi = part.partition(":")
            try:
                spans.append((int(lo), int(hi) if hi else int(lo)))
            except ValueError:
                continue
    return proto.group(1), spans


def ufw_open_ranges() -> dict[str, list[tuple[int, int]]] | None:
    """``{proto: [(lo, hi), ...]}`` allowed by ufw's user rules, or None when
    the file cannot be read (root-owned on most distros).

    Only unrestricted allow lines count: a rule limited to a source,
    destination, interface or rate is no evidence that the port is open.
    First-match blocking rules are handled by :func:`_ufw_shadowed_ports`.
    """
    try:
        text = UFW_USER_RULES.read_text(errors="replace")
    except OSError:
        return None
    ranges: dict[str, list[tuple[int, int]]] = {"tcp": [], "udp": []}
    for line in text.splitlines():
        if (not line.startswith("-A ufw-user-input")
                or "-j ACCEPT" not in line or _UFW_RESTRICTIONS.search(line)):
            continue
        parsed = _ufw_rule_ports(line)
        if parsed is None:
            continue
        proto, spans = parsed
        ranges[proto].extend(spans)
    return ranges


def _ufw_shadowed_ports(text: str) -> set[tuple[str, int]]:
    """``{(proto, port)}`` that a blocking rule answers before any allow.

    ufw is first-match, so a DROP/REJECT that precedes the covering ACCEPT for
    the same protocol and port leaves that port unreachable; the later allow is
    dead. A blocking rule after the allow changes nothing. Only exact single
    ports are reported, a blocked range is not expanded here.
    """
    rules: list[tuple[str, bool, list[tuple[int, int]]]] = []
    candidates: set[tuple[str, int]] = set()
    for line in text.splitlines():
        if (not line.startswith("-A ufw-user-input")
                or _UFW_RESTRICTIONS.search(line)):
            continue
        blocks = bool(_UFW_BLOCK.search(line))
        if not blocks and "-j ACCEPT" not in line:
            continue
        parsed = _ufw_rule_ports(line)
        if parsed is None:
            continue
        proto, spans = parsed
        rules.append((proto, blocks, spans))
        if blocks:
            candidates |= {(proto, lo) for lo, hi in spans if lo == hi}
    shadowed: set[tuple[str, int]] = set()
    for proto, port in candidates:
        for rule_proto, blocks, spans in rules:  # file order == match order
            if rule_proto == proto and any(lo <= port <= hi
                                           for lo, hi in spans):
                if blocks:
                    shadowed.add((proto, port))
                break
    return shadowed


def _subtract_ports(ranges: dict[str, list[tuple[int, int]]],
                    shadowed: set[tuple[str, int]]
                    ) -> dict[str, list[tuple[int, int]]]:
    """``ranges`` without the single ports that a blocking rule shadows.

    A port inside a range splits it into up to two ranges; empty pieces drop.
    """
    out: dict[str, list[tuple[int, int]]] = {}
    for proto, spans in ranges.items():
        holes = sorted(port for hole_proto, port in shadowed
                       if hole_proto == proto)
        kept: list[tuple[int, int]] = []
        for lo, hi in spans:
            pieces = [(lo, hi)]
            for port in holes:
                split: list[tuple[int, int]] = []
                for a, b in pieces:
                    if port < a or port > b:
                        split.append((a, b))
                        continue
                    if a <= port - 1:
                        split.append((a, port - 1))
                    if port + 1 <= b:
                        split.append((port + 1, b))
                pieces = split
            kept.extend(pieces)
        out[proto] = kept
    return out


def _stream_fw_fix_ufw(tcp: list[int], udp: list[int]) -> str:
    allows = ([f"ufw allow {p}/tcp" for p in tcp]
              + [f"ufw allow {p}/udp" for p in udp])
    return "sudo " + " && sudo ".join(allows)


def _stream_fw_verdict(ranges: dict[str, list[tuple[int, int]]],
                       tcp: list[int], udp: list[int],
                       fix_of: Callable[[list[int], list[int]], str],
                       firewall: str) -> CheckResult:
    missing_tcp = [p for p in tcp if not _fw_covered(p, "tcp", ranges)]
    missing_udp = [p for p in udp if not _fw_covered(p, "udp", ranges)]
    if not missing_tcp and not missing_udp:
        bases = stream_port_bases()
        detail = "Moonlight stream ports open"
        if bases != [runtime.DEFAULT_STREAM_PORT]:
            detail += " (base " + ", ".join(str(b) for b in bases) + ")"
        return CheckResult("stream firewall", Status.OK, detail)
    missing = ([f"{p}/tcp" for p in missing_tcp]
               + [f"{p}/udp" for p in missing_udp])
    # firewalld keeps the wording it has always had; only ufw needs to say
    # which firewall the verdict came from.
    prefix = "closed in ufw: " if firewall == "ufw" else "closed: "
    return CheckResult("stream firewall", Status.WARN,
                       prefix + ", ".join(missing)
                       + ". Moonlight may fail to pair/stream",
                       fix=fix_of(missing_tcp, missing_udp))


def check_stream_firewall() -> CheckResult:
    """The host firewall must let the moonlight stream ports through, for every
    configured profile's base port and not just the default (a custom
    ``sunshine_port_base`` shifts the whole port set). Both firewalld and ufw
    are inspected; range-aware, so a broad high-port range counts as open
    (this never warns on a host that opens e.g. 1025-65535).

    Only ports are inspected: if you opened them through a firewalld *service*
    or a ufw app profile, ignore a warning. Add-by-IP pairing still needs these;
    without them moonlight fails to pair/stream, often silently."""
    tcp, udp = stream_ports()
    if _firewalld_running():
        rc, out = _run(["firewall-cmd", "--list-ports"])
        if rc != 0:
            return CheckResult("stream firewall", Status.WARN,
                               f"cannot query firewalld ({out})",
                               fix=_stream_fw_fix(tcp, udp))
        return _stream_fw_verdict(_fw_open_ranges(out), tcp, udp,
                                  _stream_fw_fix, "firewalld")
    if ufw_enabled():
        ranges = ufw_open_ranges()
        if ranges is None:
            opened = [f"{p}/tcp" for p in tcp] + [f"{p}/udp" for p in udp]
            if _ufw_fix_recorded("stream firewall", opened):
                return CheckResult("stream firewall", Status.OK,
                                   "stream ports applied by podstage, not "
                                   "verifiable without root")
            return CheckResult("stream firewall", Status.WARN,
                               "ufw is active and its rule list is not readable, "
                               "so the Moonlight ports cannot be verified",
                               fix=_stream_fw_fix_ufw(tcp, udp))
        try:
            rules_text = UFW_USER_RULES.read_text(errors="replace")
        except OSError:
            rules_text = ""
        ranges = _subtract_ports(ranges, _ufw_shadowed_ports(rules_text))
        return _stream_fw_verdict(ranges, tcp, udp,
                                  _stream_fw_fix_ufw, "ufw")
    return CheckResult("stream firewall", Status.OK,
                       "no host firewall running (ports unrestricted)")


def check_avahi() -> CheckResult:
    if shutil.which("avahi-publish-service"):
        return CheckResult("avahi", Status.OK, "avahi-publish-service present")
    # Only the sunshine backend announces itself through the host's avahi;
    # moonshine carries its own mDNS responder (Backend.host_mdns).
    if not any(backends.get_or_default(b).host_mdns
               for b in configured_backends()):
        return CheckResult("avahi", Status.OK,
                           "not needed, moonshine announces itself")
    return CheckResult("avahi", Status.WARN,
                       "avahi-publish-service missing, no Moonlight auto-discovery")


def check_cdi() -> CheckResult:
    if runtime.gpu_vendor() != "nvidia":
        return CheckResult("nvidia cdi", Status.OK,
                           "not needed, non-NVIDIA GPU uses /dev/dri directly")
    if CDI_SPEC.exists():
        return CheckResult("nvidia cdi", Status.OK, str(CDI_SPEC))
    return CheckResult("nvidia cdi", Status.FAIL,
                       f"{CDI_SPEC} missing, GPU injection (--device nvidia.com/gpu) fails",
                       fix="sudo nvidia-ctk cdi generate --output=/etc/cdi/nvidia.yaml")


# -- host prerequisites -----------------------------------------------------

def check_uinput() -> CheckResult:
    """The rootless container injects client input through the REAL
    /dev/uinput. The udev owner rule chowns it to this user. Not writable →
    no client input at all."""
    dev = Path("/dev/uinput")
    if not dev.exists():
        return CheckResult("uinput", Status.FAIL,
                           "/dev/uinput missing, client input won't work")
    if os.access(dev, os.W_OK):
        # Writable either via the installed owner rule or because the distro
        # already grants the user access (e.g. Bazzite). Both are fine.
        return CheckResult("uinput", Status.OK, "/dev/uinput writable")
    return CheckResult(
        "uinput", Status.FAIL,
        "/dev/uinput not writable, sunshine cannot create input devices. "
        "Install the udev rules, then re-trigger",
        fix="sudo udevadm trigger --sysname-match=uinput")


def check_uhid() -> CheckResult:
    """PlayStation-style pads are kernel HID devices created through
    /dev/uhid: the gamepad_ds5 feature, or any profile that pins
    gamepad = ds4/ds5. Without access sunshine silently creates no pad at all.
    Only meaningful when one of those is in play."""
    try:
        cfg = config.AppConfig.load(config.CONFIG_FILE)
        enabled = bool(cfg.experimental.get("gamepad_ds5")) or any(
            s.sunshine_extra.get("gamepad") in ("ds4", "ds5")
            for s in cfg.sessions)
    except (OSError, ValueError, TypeError, config.ConfigInvalid):
        enabled = False
    if not enabled:
        return CheckResult("uhid (PS4/PS5)", Status.OK,
                           "not needed (no profile pins a PlayStation pad)")
    dev = Path("/dev/uhid")
    if not dev.exists():
        return CheckResult("uhid (PS4/PS5)", Status.FAIL,
                           "/dev/uhid missing, PlayStation pad emulation "
                           "cannot work")
    if os.access(dev, os.R_OK | os.W_OK):
        return CheckResult("uhid (PS4/PS5)", Status.OK, "/dev/uhid accessible")
    return CheckResult(
        "uhid (PS4/PS5)", Status.FAIL,
        "/dev/uhid not accessible. The generated owner rule grants it "
        "(reinstall the udev rules), or pin a non-PlayStation pad",
        fix=UDEV_FIX)


def check_ntsync() -> CheckResult:
    """ntsync gives Proton in-kernel NT sync primitives instead of fsync/esync.
    Optional: without it the session streams unchanged, so every verdict here is
    informational. The node is passed into the container only when this user can
    open it read-write, see runtime.ntsync_usable."""
    dev = runtime.NTSYNC_DEV
    if dev.exists():
        if runtime.ntsync_usable():
            return CheckResult("ntsync", Status.OK, f"{dev} usable, Proton uses ntsync")
        return CheckResult("ntsync", Status.INFO,
                           f"{dev} not writable for {getpass.getuser()}, "
                           "Proton falls back to fsync/esync")
    rc, out = _run(["modinfo", "-n", "ntsync"])
    if rc == 0 and out.strip():
        return CheckResult(
            "ntsync", Status.INFO,
            "ntsync module present but not loaded, Proton falls back to fsync/esync",
            fix="sudo modprobe ntsync && "
                "echo ntsync | sudo tee /etc/modules-load.d/ntsync.conf")
    return CheckResult("ntsync", Status.INFO,
                       "no ntsync in this kernel (needs 6.14+), "
                       "Proton uses fsync/esync")


def check_gpu() -> CheckResult:
    vendor = runtime.gpu_vendor()
    if vendor == "amd":
        if glob.glob("/dev/dri/renderD*"):
            return CheckResult("gpu/encoder", Status.OK,
                               "AMD GPU: VAAPI encoder (validated on a Rembrandt iGPU)")
        return CheckResult("gpu/encoder", Status.FAIL,
                           "AMD GPU detected but no /dev/dri render node")
    if vendor == "intel":
        if glob.glob("/dev/dri/renderD*"):
            telemetry = ("GPU-load telemetry via intel_gpu_top"
                         if shutil.which("intel_gpu_top")
                         else "no GPU-load telemetry (optional: install "
                              "intel_gpu_top / igt-gpu-tools)")
            return CheckResult(
                "gpu/encoder", Status.OK,
                "Intel GPU: VAAPI encoder via iHD (confirmed on an Arc B580; "
                f"needs Broadwell+ for intel-media-driver); {telemetry}")
        return CheckResult("gpu/encoder", Status.FAIL,
                           "Intel GPU detected but no /dev/dri render node")
    if not shutil.which("nvidia-smi"):
        return CheckResult("gpu/encoder", Status.WARN,
                           "nvidia-smi not found (non-NVIDIA or driver issue)")
    rc, out = _run(["nvidia-smi", "--query-gpu=name,driver_version",
                    "--format=csv,noheader"])
    lines = out.splitlines()
    if rc != 0 or not lines:
        return CheckResult("gpu/encoder", Status.WARN,
                           f"nvidia-smi gave nothing usable (exit {rc})")
    detail = lines[0].strip()
    # DLSS needs the driver's wine NGX DLLs mounted in. Without them Proton
    # just runs without it (no error anywhere).
    if runtime.nvidia_wine_dll_dir() is None:
        detail += "; no nvngx.dll on the host, no DLSS in the sandbox"
    return CheckResult("gpu/encoder", Status.OK, detail)


def check_steam() -> CheckResult:
    root = steam.find_steam_root()
    if root is None:
        return CheckResult("steam", Status.FAIL, "no Steam install found")
    libs = steam.library_folders(root)
    n = len(libs)
    return CheckResult("steam", Status.OK,
                       f"{root} ({n} librar{'y' if n == 1 else 'ies'})")


def check_sunshine_conflict() -> CheckResult:
    """Warn about an always-on sunshine that would occupy podstage's ports."""
    rc, state = _run(["systemctl", "--user", "is-enabled",
                      "app-dev.lizardbyte.app.Sunshine.service"])
    if rc == 0 and state.strip() == "enabled":
        return CheckResult(
            "sunshine-conflict", Status.WARN,
            "flatpak sunshine auto-start is enabled and will grab ports 47989/47990",
            fix="systemctl --user disable --now app-dev.lizardbyte.app.Sunshine.service",
        )
    return CheckResult("sunshine-conflict", Status.OK, "no always-on sunshine service")


# -- web service ---------------------------------------------------------------
#
# podstage.web.service is imported inside the checks: core must import
# without web, and web.server imports core.

WEB_OFF = "web service off"
WEB_ENABLE_FIX = "podstage web enable"


def _web_settings() -> "config.WebConfig":
    """``[web]``; the defaults (service undecided) when the config is
    missing or unreadable."""
    try:
        return config.AppConfig.load(config.CONFIG_FILE).web
    except (OSError, config.ConfigInvalid):
        return config.WebConfig()


def web_port() -> int:
    """The web service's TCP port from ``[web]``."""
    return _web_settings().port


def _web_off(name: str) -> CheckResult | None:
    """INFO for every web check unless the service is enabled."""
    if _web_settings().enabled is True:
        return None
    return CheckResult(name, Status.INFO, WEB_OFF)


def _port_free(bind: str, port: int) -> bool:
    """Whether a listener could bind ``port`` the way ``serve`` does."""
    addr = "127.0.0.1" if bind == "127.0.0.1" else "0.0.0.0"
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            s.bind((addr, port))
        except OSError:
            return False
    return True


def check_web_port() -> CheckResult:
    """The web port must lie outside every sandbox's port block (stream
    ports and backend web UI) and be free, or held by our own unit."""
    if off := _web_off("web port"):
        return off
    from ..web import service
    from .actions.sandboxes import port_block
    try:
        cfg = config.AppConfig.load(config.CONFIG_FILE)
    except (OSError, config.ConfigInvalid) as exc:
        return CheckResult("web port", Status.WARN, f"config unreadable: {exc}")
    port = cfg.web.port
    for sc in cfg.sessions:
        if port in port_block(sc.sunshine_port_base, sc.backend):
            return CheckResult(
                "web port", Status.FAIL,
                f"{port}/tcp is in the port block of sandbox {sc.name} "
                f"(base {sc.sunshine_port_base}): change [web] port or the sandbox's base")
    if _port_free(cfg.web.bind, port):
        return CheckResult("web port", Status.OK, f"{port}/tcp free")
    if service.UNIT_FILE.exists() and service.is_active():
        return CheckResult("web port", Status.OK, f"{port}/tcp held by {service.UNIT_NAME}")
    return CheckResult("web port", Status.WARN,
                       f"{port}/tcp in use by another program; the web service cannot listen")


def check_web_firewall() -> CheckResult:
    """The web port must be open for LAN devices, same firewalld/ufw logic
    as :func:`check_stream_firewall`. A loopback bind needs no rule."""
    if off := _web_off("web firewall"):
        return off
    web = _web_settings()
    if web.bind == "127.0.0.1":
        return CheckResult("web firewall", Status.OK, "loopback only, no rule needed")
    port, token = web.port, f"{web.port}/tcp"
    gap = f"{token}. Devices on the network cannot reach the web service"
    if _firewalld_running():
        fix = _stream_fw_fix([port], [])
        rc, out = _run(["firewall-cmd", "--list-ports"])
        if rc != 0:
            return CheckResult("web firewall", Status.WARN,
                               f"cannot query firewalld ({out})", fix=fix)
        if _fw_covered(port, "tcp", _fw_open_ranges(out)):
            return CheckResult("web firewall", Status.OK, f"{token} open")
        return CheckResult("web firewall", Status.WARN, "closed: " + gap, fix=fix)
    if ufw_enabled():
        fix = _stream_fw_fix_ufw([port], [])
        ranges = ufw_open_ranges()
        if ranges is None:
            if _ufw_fix_recorded("web firewall", [token]):
                return CheckResult("web firewall", Status.OK,
                                   f"{token} applied by podstage, not verifiable without root")
            return CheckResult("web firewall", Status.WARN,
                               "ufw is active and its rule list is not readable, "
                               f"so {token} cannot be verified", fix=fix)
        try:
            rules_text = UFW_USER_RULES.read_text(errors="replace")
        except OSError:
            rules_text = ""
        ranges = _subtract_ports(ranges, _ufw_shadowed_ports(rules_text))
        if _fw_covered(port, "tcp", ranges):
            return CheckResult("web firewall", Status.OK, f"{token} open")
        return CheckResult("web firewall", Status.WARN, "closed in ufw: " + gap, fix=fix)
    return CheckResult("web firewall", Status.OK,
                       "no host firewall running (ports unrestricted)")


DESKTOP_ENTRIES_FIX = "podstage desktop refresh"


def check_desktop_entries() -> CheckResult:
    """Autostart and menu entries start a file that exists, and this
    install's. A dead entry fails silently at login or on click."""
    from . import desktop
    current = desktop._launcher()
    found = [(label, path, desktop.entry_launcher(path))
             for label, path in (("autostart", desktop.AUTOSTART_FILE),
                                 ("menu", desktop.MENU_FILE)) if path.exists()]
    for label, _path, launcher in found:
        if launcher is not None and not launcher.exists():
            return CheckResult("desktop entries", Status.WARN,
                               f"{label} starts {launcher}, which is gone",
                               fix=DESKTOP_ENTRIES_FIX)
    for label, _path, launcher in found:
        if launcher is not None and launcher != current:
            return CheckResult("desktop entries", Status.INFO,
                               f"{label} starts {launcher}, another podstage install")
    if not found:
        return CheckResult("desktop entries", Status.OK, "no entries installed")
    return CheckResult("desktop entries", Status.OK,
                       f"entries start {found[0][2] or 'this install'}")


def check_web_unit() -> CheckResult:
    """The user unit exists, runs this install's launcher and is active."""
    if off := _web_off("web unit"):
        return off
    from ..web import service
    if not service.UNIT_FILE.exists():
        return CheckResult("web unit", Status.WARN, f"no user unit {service.UNIT_NAME}",
                           fix=WEB_ENABLE_FIX)
    if not service.unit_is_current():
        return CheckResult("web unit", Status.WARN,
                           f"{service.UNIT_NAME} starts another podstage install",
                           fix=WEB_ENABLE_FIX)
    if not service.is_active():
        return CheckResult("web unit", Status.WARN,
                           f"{service.UNIT_NAME} not running, see "
                           f"journalctl --user -u {service.UNIT_NAME}",
                           fix=WEB_ENABLE_FIX)
    return CheckResult("web unit", Status.OK, f"{service.UNIT_NAME} running")


def check_web_linger() -> CheckResult:
    """Without linger the user manager, and with it the unit, runs only
    while the user is logged in: no web service after a reboot until then."""
    if off := _web_off("web linger"):
        return off
    from ..web import service
    if not service.UNIT_FILE.exists():
        return CheckResult("web linger", Status.OK, "no unit to keep running")
    state = service.linger()
    if state is False:
        return CheckResult("web linger", Status.WARN,
                           "linger off: the web service runs only while you are logged in",
                           fix="loginctl enable-linger")
    if state is None:
        return CheckResult("web linger", Status.INFO, "loginctl cannot report linger")
    return CheckResult("web linger", Status.OK, "linger on: the web service starts at boot")


def check_client_package() -> CheckResult:
    """The client package the web service hands out."""
    if off := _web_off("client package"):
        return off
    from .. import resources
    from ..web import clientpkg
    pkg = clientpkg.locate()
    if pkg is None:
        return CheckResult(
            "client package", Status.WARN,
            "no client package: clients cannot install or update from this host",
            fix="tools/build_appimage.sh" if resources.IS_CHECKOUT
            else "podstage web fetch-client")
    return CheckResult("client package", Status.OK, f"{pkg.version} ({clientpkg.source(pkg)})")


# (check, group) pairs, in host-first order. Group is stamped onto the
# result in run_all() rather than repeated at every CheckResult call site.
ALL_CHECKS: list[tuple[Callable[[], CheckResult], str]] = [
    (check_podman, GROUP_HOST),
    (check_cdi, GROUP_HOST),
    (check_gpu, GROUP_HOST),
    (check_udev_rules, GROUP_HOST),
    (check_uinput, GROUP_HOST),
    (check_uhid, GROUP_HOST),
    (check_ntsync, GROUP_HOST),
    (check_steam, GROUP_HOST),
    (check_stale_images, GROUP_HOST),
    (check_games, GROUP_HOST),
    (check_desktop_entries, GROUP_HOST),
    (check_mdns, GROUP_STREAMING),
    (check_stream_firewall, GROUP_STREAMING),
    (check_avahi, GROUP_STREAMING),
    # An always-on sunshine occupies the base port block, which collides with
    # a session on ANY backend, so this belongs to streaming, not to the
    # sunshine backend.
    (check_sunshine_conflict, GROUP_STREAMING),
    (check_image, backends.SUNSHINE.name),
    (check_moonshine_gpu, backends.MOONSHINE.name),
    (check_moonshine_kcmp, backends.MOONSHINE.name),
    (check_moonshine_sandbox, backends.MOONSHINE.name),
    (check_moonshine_cuse, backends.MOONSHINE.name),
    (check_moonshine_image, backends.MOONSHINE.name),
    (check_web_port, GROUP_WEB),
    (check_web_firewall, GROUP_WEB),
    (check_web_unit, GROUP_WEB),
    (check_web_linger, GROUP_WEB),
    (check_client_package, GROUP_WEB),
]


def run_all() -> list[CheckResult]:
    """Every check, stamped with its group.

    Nothing is filtered by what the profiles happen to use: a user deciding
    between backends needs to see whether the other one is even possible on
    this machine. Whether a backend is in use decides SEVERITY instead, so an
    unused backend states its missing prerequisites without ever turning the
    summary red.
    """
    results: list[CheckResult] = []
    for check, group in ALL_CHECKS:
        try:
            result = check()
        except Exception as exc:  # noqa: BLE001
            # One check blowing up must not take the whole report with it:
            # the Setup page would show no rows at all, hiding every other
            # verdict behind a single unexpected failure.
            result = CheckResult(check.__name__.removeprefix("check_"),
                                 Status.FAIL, f"check crashed: {exc!r}")
        result.group = group
        results.append(result)
    return results


def by_group(results: list[CheckResult]) -> list[tuple[str, list[CheckResult]]]:
    """``results`` bucketed in GROUP_ORDER, empty groups dropped."""
    return [(g, [r for r in results if r.group == g])
            for g in GROUP_ORDER if any(r.group == g for r in results)]
