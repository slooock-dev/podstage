"""Single source of truth for the ``podman run`` invocation.

CLI, GUI and ``containers/runtime/run.sh`` all build the container command
here. What differs between the two backends lives in
:mod:`podstage.core.backends`; the pipelines themselves are documented in
containers/runtime/ and containers/moonshine/.

The container is rootless (``--userns=keep-id``), so the kernel delivers no
udev uevents into it. Three mechanisms cover that, each set where it belongs:
``PS_FAKE_UDEV`` for labwc (seat-shim.c), ``SDL_JOYSTICK_DISABLE_UDEV`` for
Steam's gamepads, and a per-user udev OWNER rule for device access
(core/udev.py).
"""

import copy
import glob
import hashlib
import json
import os
import re
import shutil
import socket
import subprocess
import time
import uuid
from collections import deque
from collections.abc import Callable
from contextlib import ExitStack
from dataclasses import dataclass, field
from pathlib import Path

from .. import config, resources
from . import backends, games, locks, provisioner, steam, udev
from . import log as _logmod

_log = _logmod.get("runtime")

CONTAINER_NAME = "podstage-runtime"
DEFAULT_IMAGE = backends.SUNSHINE.image
DEFAULT_STREAM_PORT = 47989
STATE_FILE = config.DATA_DIR / "runtime" / "state.json"
# Host folder mounted at /home when the host home is a /home symlink
# (games.home_link): the mount point player/ for the sandbox home and the
# link <user> -> resolved home, so /home/<user>/... spellings resolve in the
# session. /home/player is bound on top of it.
HOME_ROOT = config.DATA_DIR / "runtime" / "home-root"

# The CDI GPU device injects only 64-bit NVIDIA userspace. Steam's client UI is
# 32-bit and uses GLX/EGL, so without 32-bit NVIDIA libs it fails with
# `glx: failed to create dri3 screen` / `failed to load driver: nvidia-drm`.
# Inject the host's 32-bit NVIDIA GL stack at runtime (host-matched, not baked)
# into the container's /usr/lib32. Discovered dynamically so it tracks the host
# driver version.
_NV32_LIB_NAMES = [
    "libGLX_nvidia.so.*", "libEGL_nvidia.so.*", "libnvidia-glcore.so.*",
    "libnvidia-glsi.so.*", "libnvidia-tls.so.*", "libnvidia-glvkspirv.so.*",
    "libnvidia-eglcore.so.*", "libnvidia-gpucomp.so.*",
]
# 32-bit NVIDIA userspace lives in /usr/lib32 on Arch, under the i386
# multiarch dir on Debian/Ubuntu and in /usr/lib on Fedora/Bazzite. Glob all
# three in that order and keep only ELFCLASS32 files: on Arch /usr/lib holds
# the 64-bit libraries under the same names, and binding one into /usr/lib32
# breaks 32-bit GL silently. The mount builder dedupes by basename so only one
# copy of each lib is bound.
_NV32_DIRS = ["/usr/lib32", "/usr/lib/i386-linux-gnu", "/usr/lib"]
_NV32_GLOBS = [f"{d}/{name}" for d in _NV32_DIRS for name in _NV32_LIB_NAMES]

_ELF_MAGIC = b"\x7fELF"
_ELFCLASS32 = 1


def _is_elf32(path: Path) -> bool:
    """True when ``path`` starts with a 32-bit ELF identification header.

    Only the first five bytes are checked, not the complete ELF structure.
    Unreadable files, short idents and non-ELF or 64-bit candidates are skipped.
    """
    try:
        with open(path, "rb") as fh:
            ident = fh.read(5)
    except OSError:  # missing, permission denied, a directory, ...
        return False
    return (len(ident) == 5 and ident[:4] == _ELF_MAGIC
            and ident[4] == _ELFCLASS32)

# Xwayland's server-side GLX for NVIDIA is also NOT in the CDI spec. Without it
# the Xwayland gamescope spawns for Steam's X11 UI falls back to Mesa GLX and
# the client UI has no HW GL. Its location varies by distro — take the first
# that exists.
_GLXSERVER_CANDIDATES = [
    Path("/usr/lib64/xorg/modules/extensions/libglxserver_nvidia.so"),     # Fedora/Bazzite
    Path("/usr/lib/xorg/modules/extensions/libglxserver_nvidia.so"),       # Arch/generic
    Path("/usr/lib/nvidia/xorg/libglxserver_nvidia.so"),                   # Arch nvidia-utils
    Path("/usr/lib/x86_64-linux-gnu/nvidia/xorg/libglxserver_nvidia.so"),  # Debian/Ubuntu
]


def _glxserver() -> Path | None:
    return next((p for p in _GLXSERVER_CANDIDATES if p.exists()), None)

# Environment variables forwarded from the caller into the container (with
# defaults where the pipeline needs one).
#
# _COMMON_ENV applies to both backends: everything here is either about Steam
# itself or about the NESTED gamescope, which survives the compositor swap.
_COMMON_ENV: dict[str, str | None] = {
    "PS_STEAM_FLAGS": "-gamepadui",
    # gamescope touch_click_mode pin (touch-pin.sh default 1, see there).
    "PS_TOUCH_CLICK_MODE": None,
    "PS_PERF_METRICS": None,
    # In-container thumbnail loop (both entrypoints default to enabled, every
    # 10s). The capture differs per backend (wf-recorder on labwc for
    # sunshine, a gamescope screenshot for moonshine), but the setting, the
    # interval and the file the GUI reads do not.
    "PS_THUMBNAIL": None,
    "PS_THUMBNAIL_INTERVAL": None,
    # Render at the connecting client's mode. Both entrypoints default to
    # enabled, so this is forwarded only to opt out (=disabled). sunshine locks
    # the mode at the first client, moonshine re-sizes on every reconnect.
    "PS_DYNAMIC_RES": None,
    # Hold Select/Back this long (ms) to press Guide; both entrypoints
    # default to 2000, 0 disables (sunshine: back_button_timeout, moonshine:
    # home_button.hold_ms). session.py always sets it from AppConfig.
    "PS_GUIDE_HOLD_MS": None,
    # Experimental feature (config.EXPERIMENTAL_FEATURES), "enabled".
    "PS_HDR": None,
    # Save sync vault root of the sandbox; set, the entrypoint starts the
    # game-end watcher (core.savesync watch). session._options sets it.
    "PS_SAVES_VAULT": None,
}

# sunshine-backend only: labwc, the seat-shim and sunshine itself. PS_MOUSE_INPUT
# is driven by the mouse & keyboard setting; gamepad stays the default input path.
_SUNSHINE_ENV: dict[str, str | None] = {
    "PS_NATIVE_TOUCH": "disabled",
    "PS_MOUSE_INPUT": "disabled",
    "PS_SHOW_CURSOR": "",
    # Desktop-mode launch target (entrypoint default: Steam desktop UI).
    "PS_DESKTOP_CMD": None,
    # Pointer accel profile for the seat-shim ("flat" is the desktop-mode
    # entrypoint default; only forwarded when the caller pins it).
    "PS_POINTER_ACCEL": None,
    # Web-UI login: no fixed default — container_env() fills these from the
    # per-install random credentials (config.sunshine_web_credentials) unless
    # the caller/environment sets them explicitly.
    "PS_WEB_USER": None,
    "PS_WEB_PASS": None,
    "PS_SEAT_NAME": None,  # only forwarded when set (entrypoint defaults seat9)
    # Advertised session name; container_env fills it from the profile via
    # Backend.advertised_name, this only lets the caller pin another one.
    "PS_SUNSHINE_NAME": None,
    # ';'-separated extra sunshine.conf lines ("key = value;key2 = value2"),
    # built from the profile's sunshine_extra (quality settings).
    "PS_SUNSHINE_EXTRA": None,
    # sunshine emulates a DualSense instead of an Xbox pad; moonshine's
    # inputtino has its own gamepad model, so this does not carry over.
    "PS_GAMEPAD_DS5": None,
    # The profile pins a PlayStation pad (gamepad = ds4|ds5). Those are kernel
    # HID devices built through /dev/uhid, not uinput ones, so the container
    # needs the whole host /dev (see podman_run_args). Derived from the
    # profile by session._options, never from the ds5 switch alone.
    "PS_NEEDS_UHID": None,
    # Experimental (config.EXPERIMENTAL_FEATURES): symlink-mirrored
    # /dev/input for `session gamepad-reconnect`; drives the mounts below.
    "PS_GAMEPAD_RECONNECT": None,
}

# moonshine-backend only (see containers/moonshine/entrypoint.sh).
_MOONSHINE_ENV: dict[str, str | None] = {
    "PS_MOONSHINE_NAME": None,       # advertised over its built-in mDNS
    "PS_MOONSHINE_LOG": None,        # MOONSHINE_LOG filter
    "PS_MOONSHINE_KEEP_CONFIG": None,  # 1 → do not regenerate config.toml
    # Per-profile settings; unset leaves moonshine's own default in place
    # (see config.SessionConfig).
    "PS_MOONSHINE_FEC": None,        # stream.video.fec_percentage
    "PS_MOONSHINE_TIMEOUT": None,    # stream.timeout, seconds without client
    "PS_MOONSHINE_KB_LAYOUT": None,  # compositor.keyboard.layout
    "PS_MOONSHINE_KB_VARIANT": None,
}


_BACKEND_ENV: dict[str, dict[str, str | None]] = {
    backends.SUNSHINE.name: _SUNSHINE_ENV,
    backends.MOONSHINE.name: _MOONSHINE_ENV,
}


def _forward_env_for(backend: backends.Backend) -> dict[str, str | None]:
    return {**_COMMON_ENV, **_BACKEND_ENV[backend.name]}


def sunshine_extra_env(extra: dict[str, str]) -> str:
    return ";".join(f"{k} = {v}" for k, v in extra.items())


@dataclass
class RuntimeOptions:
    """Everything needed to launch the runtime container for one client."""

    home_dir: Path
    resolution: str = "1280x800@60"
    mode: str = "pipeline"  # pipeline|desktop|steam|probe|shell
    app: str = ""  # Steam AppID → boot straight into the game
    # Streaming backend (config.SessionConfig.backend); see core/backends.py.
    backend: str = backends.DEFAULT
    # Empty → the backend's image. Only set to pin a different tag.
    image: str = ""
    # moonlight base port; the whole port block derives from it
    # (backends.ports). Named per backend inside the container.
    stream_port: int = DEFAULT_STREAM_PORT
    provision: bool = True
    attach: bool = False
    client: str = ""  # profile name (informational, lands in the state file)
    app_ids: list[int] = field(default_factory=list)  # provision only these (empty = all)
    env: dict[str, str] = field(default_factory=dict)  # extra PS_* overrides
    # Profile extra_mounts entries ("/path" overlay, "/path:rw" bind); see
    # config.SessionConfig.extra_mounts.
    extra_mounts: list[str] = field(default_factory=list)
    # Shared libraries plain read/write instead of overlay
    # (config.SessionConfig.library_rw).
    library_rw: bool = False
    # Name moonlight lists and the backend announces; empty derives
    # ``{client}-{backend}`` (see advertised_name).
    stream_name: str = ""
    # Non-Steam games written into the sandbox Steam before it starts
    # (games.sync); their folders are already in extra_mounts.
    games: list[config.GameEntry] = field(default_factory=list)
    # Extra plain binds ``(host path, container path)``: the save sync
    # staging folders and vault root (games.save_binds), own copies over
    # desktop files (games.own_binds), the /home root (HOME_ROOT,
    # Session._options). Save and own-file paths contain no ':'
    # (games.save_problems, games.own_file_problems), so ``-v`` needs no
    # escaping.
    binds: list[tuple[str, str]] = field(default_factory=list)
    # A streamed Steam login (Session.login): lands in the state file, where
    # the front ends read it to offer the regular session once Steam has a
    # login (actions.play.finish_login).
    login: bool = False

    @property
    def spec(self) -> backends.Backend:
        return backends.get(self.backend)

    @property
    def image_name(self) -> str:
        return self.image or self.spec.image

    @property
    def web_port(self) -> int | None:
        """The backend's management web UI port, None if it has none."""
        return self.spec.web_port(self.stream_port)


@dataclass
class RuntimeStatus:
    running: bool
    client: str | None = None  # from the state file, if we started it
    backend: str = backends.DEFAULT  # from the state file
    detail: str = ""


# PCI vendor IDs in /sys/class/drm/card*/device/vendor
_PCI_VENDORS = {"0x10de": "nvidia", "0x1002": "amd", "0x8086": "intel"}

# Vendors that take the Mesa path: plain /dev/dri + VAAPI, userspace baked
# into the image (RADV/ANV Vulkan, Mesa/iHD VAAPI) — no host-version coupling
# and no CDI, unlike NVIDIA.
MESA_VENDORS = ("amd", "intel")

# ntsync: in-kernel NT synchronization primitives (kernel 6.14+, misc device,
# module "ntsync"), which Proton uses instead of its fsync/esync emulation.
# Optional everywhere: no node means the session runs exactly as before.
NTSYNC_DEV = Path("/dev/ntsync")


def ntsync_usable() -> bool:
    """True when the host node exists AND this user can open it read-write.

    Both halves matter. ``--device`` on a missing node aborts `podman run`, and
    the container runs with --userns=keep-id, so a root-only node is
    unreachable inside it and Proton falls back to fsync without a word. The
    kernel publishes the node 0666, a restrictive host policy is the exception.

    The node is all podstage contributes. Which games then use ntsync is the
    Proton build's decision, and the builds disagree: proton-cachyos 10.x
    enables it per appid from a curated list and takes PROTON_USE_NTSYNC as the
    opt in, 11.x switches on the device's presence with PROTON_NO_NTSYNC as the
    opt out, GE sets WINENTSYNC itself, Valve's builds mention none of it.
    Exporting any of those variables session-wide would override that
    per-title curation for every game, so podstage sets none.
    """
    return NTSYNC_DEV.exists() and os.access(NTSYNC_DEV, os.R_OK | os.W_OK)


def gpu_vendor() -> str:
    """"nvidia" | "amd" | "intel" | "unknown" — decides the GPU flag/encoder
    branch.

    PS_GPU_VENDOR overrides detection. With several vendors present, NVIDIA
    wins over AMD over Intel.
    """
    override = os.environ.get("PS_GPU_VENDOR", "").lower()
    if override in ("nvidia",) + MESA_VENDORS:
        return override
    found: set[str] = set()
    for vendor_file in glob.glob("/sys/class/drm/card*/device/vendor"):
        try:
            found.add(_PCI_VENDORS.get(Path(vendor_file).read_text().strip().lower(), ""))
        except OSError:
            continue
    for vendor in ("nvidia", "amd", "intel"):
        if vendor in found:
            return vendor
    return "unknown"


# DLSS: Proton finds the Windows-side NGX DLLs relative to the loaded
# libGLX_nvidia.so.0 (`<its dir>/nvidia/wine/nvngx.dll`, Proton's
# find_nvidia_wine_dll_dir) and copies them into the prefix. CDI injects the
# .so files but not those DLLs, so without this mount DLSS is silently
# unavailable. CDI drops the libs in /usr/lib in this (Arch) image, hence the
# fixed target.
_NV_WINE_DIRS = (
    Path("/usr/lib64/nvidia/wine"),                  # Fedora/Bazzite
    Path("/usr/lib/nvidia/wine"),                    # Arch nvidia-utils
    Path("/usr/lib/x86_64-linux-gnu/nvidia/wine"),   # Debian/Ubuntu
)
NV_WINE_TARGET = "/usr/lib/nvidia/wine"


def nvidia_wine_dll_dir() -> Path | None:
    """Host dir holding nvngx.dll (None if the driver ships none)."""
    for d in _NV_WINE_DIRS:
        if (d / "nvngx.dll").exists():
            return d
    return None


def nvidia_lib32_mounts() -> list[str]:
    """-v flags for the host's 32-bit NVIDIA GL stack + Xwayland GLX module."""
    flags: list[str] = []
    seen: set[str] = set()
    for pattern in _NV32_GLOBS:
        for lib in sorted(glob.glob(pattern)):
            name = Path(lib).name
            if name in seen:  # same lib found under two multiarch dirs
                continue
            # Check the architecture BEFORE claiming the basename: an invalid
            # candidate must not hide a valid duplicate further down.
            if not _is_elf32(Path(lib)):
                continue
            seen.add(name)
            flags += ["-v", f"{lib}:/usr/lib32/{name}:ro"]
    glx = _glxserver()
    if glx is not None:
        flags += ["-v", f"{glx}:/usr/lib/xorg/modules/extensions/{glx.name}:ro"]
    wine = nvidia_wine_dll_dir()
    if wine is not None:
        flags += ["-v", f"{wine}:{NV_WINE_TARGET}:ro"]
    return flags


def shared_library_paths(home_dir: Path, provision: bool = True,
                         app_ids: list[int] | None = None) -> list[Path]:
    """Provision the sandbox HOME and return every host path that must be
    visible inside the container at its own absolute path.

    The provisioner symlinks shared game files with ABSOLUTE host paths, so
    every host library's steamapps (plus compatibilitytools.d) must be
    bind-mounted at the SAME path inside the container to resolve. The same
    list also goes into STEAM_COMPAT_MOUNTS: pressure-vessel (Steam Linux
    Runtime) binds the compat-tool path only as the symlink found under the
    sandbox HOME — the /var/home/... target is never bound, so exec()ing a
    custom Proton fails with ENOENT without it.
    """
    if provision:
        try:
            res = provisioner.ensure_all(home_dir, app_ids=app_ids)
            _log.info(
                f"[podstage] provisioned: {len(res.games)} games, "
                f"{res.steam_tools} steam tools, {len(res.custom_tools)} custom compat tools"
                + (", compat default set" if res.compat_default_set else "")
                + (f", {res.stale_uppers_purged} stale overlay upper(s) purged"
                   if res.stale_uppers_purged else "")
                + (f", {res.orphan_downloads_purged} orphaned download "
                   "staging dir(s) purged"
                   if res.orphan_downloads_purged else "")
            )
            if res.retracted:
                _log.info("[podstage] removed from the sandbox, uninstalled on the "
                          "host: " + ", ".join(res.retracted))
            if res.dropped_compat_tools:
                # Silence here would look like a game behaving oddly.
                _log.info("[podstage] host compat mappings skipped, not installed: "
                          + ", ".join(res.dropped_compat_tools)
                          + "; those games run on the default Proton")
            if res.kept_compat_mappings:
                _log.info(f"[podstage] {res.kept_compat_mappings} compat mapping(s) "
                          "kept from the streamed session, host value not applied")
        except RuntimeError as exc:
            _log.info(f"[podstage] provisioning skipped: {exc}")
    paths = [lib.steamapps for lib in steam.library_folders() if lib.steamapps.is_dir()]
    root = steam.find_steam_root()
    if root is not None and (root / "compatibilitytools.d").is_dir():
        paths.append(root / "compatibilitytools.d")
    return paths


def lan_ips() -> list[str]:
    """Global-scope IPv4 addresses of the host (for CSRF origins)."""
    rc, out = _run(["ip", "-4", "-o", "addr", "show", "scope", "global"])
    if rc != 0:
        return []
    return [f.split()[3].split("/")[0] for f in out.splitlines() if len(f.split()) > 3]


def csrf_origins(web_port: int) -> str:
    """sunshine's web UI blocks requests whose Origin isn't allow-listed —
    pairing from https://<host-ip>:47990 would otherwise fail. Detect the
    host's LAN IPv4s here (reliable host-side; the in-container fallback via
    ``hostname -I`` can come back empty)."""
    if os.environ.get("PS_CSRF_ORIGINS"):
        return os.environ["PS_CSRF_ORIGINS"]
    origins = [f"https://localhost:{web_port}", f"https://127.0.0.1:{web_port}"]
    origins += [f"https://{ip}:{web_port}" for ip in lan_ips()]
    return ",".join(origins)


def advertised_name(opts: RuntimeOptions) -> str:
    """The name moonlight lists and the backend announces for this session.

    A profile's ``stream_name`` wins (sanitized: integration names reach the
    mDNS service name, where the wrong character makes moonlight-qt drop the
    session without a word — see ``backends.safe_name``). Empty keeps the
    historical ``{profile}-{backend}`` derivation.
    """
    custom = opts.stream_name.strip()
    if custom:
        return backends.safe_name(custom)
    return opts.spec.advertised_name(opts.client)


def _forwarded_env(opts: RuntimeOptions) -> dict[str, str]:
    env: dict[str, str] = {}
    for key, default in _forward_env_for(opts.spec).items():
        val = opts.env.get(key, os.environ.get(key, default))
        if val is not None:
            env[key] = val
    for key, val in opts.env.items():  # explicit overrides win, even novel keys
        env[key] = val
    return env


def container_env(opts: RuntimeOptions, library_paths: list[Path],
                  vendor: str | None = None) -> dict[str, str]:
    """The complete container environment for the profile's backend."""
    vendor = vendor or gpu_vendor()
    backend = opts.spec
    env = {
        "PS_MODE": opts.mode,
        "PS_RESOLUTION": opts.resolution,
        backend.port_env: str(opts.stream_port),
        # What a moonlight client lists this session as. sunshine puts it in
        # sunshine.conf, moonshine in its config.toml and its own mDNS
        # responder; the host-side publisher (sunshine only) announces the
        # same string. See advertised_name.
        backend.name_env: advertised_name(opts),
        "PS_APP": opts.app,
        "STEAM_COMPAT_MOUNTS": ":".join(_compat_mounts(opts, library_paths)),
        # Rootless container: the kernel delivers no udev uevents into this
        # user namespace, so Steam/SDL has to fall back to its own inotify
        # gamepad discovery. The seat-shim cannot cover SDL the way it covers
        # the compositor, because SDL dlopens libudev and a preload shim does
        # not intercept that; this variable is SDL's own escape hatch.
        "SDL_JOYSTICK_DISABLE_UDEV": "1",
    }
    # GE-/CachyOS-Proton pop a BLOCKING Zenity box ("Creating swapchain for
    # non-Gamescope swapchain. Hooking has failed somewhere!") when the
    # gamescope WSI-bypass layer fails to hook inside our nested gamescope —
    # headless nobody can click it, so the launch hangs. Neither backend uses
    # the bypass, so disable the layer. It inherits down gamescope → Steam →
    # pressure-vessel → game. PS_GAMESCOPE_WSI=enabled re-enables it.
    if opts.env.get("PS_GAMESCOPE_WSI", os.environ.get("PS_GAMESCOPE_WSI")) != "enabled":
        env["DISABLE_GAMESCOPE_WSI"] = "1"
    if backend.name == backends.SUNSHINE.name:
        env.update(_sunshine_only_env(opts, vendor))
    env.update(_forwarded_env(opts))
    # Desktop mode is pointer-driven; flip the defaults unless pinned.
    # (sunshine-only: the moonshine entrypoint rejects mode=desktop.)
    if opts.mode == "desktop":
        for key, val in (("PS_MOUSE_INPUT", "enabled"), ("PS_SHOW_CURSOR", "1")):
            if key not in opts.env and not os.environ.get(key):
                env[key] = val
    if backend.name == backends.SUNSHINE.name and (
            "PS_WEB_USER" not in env or "PS_WEB_PASS" not in env):
        user, password = config.sunshine_web_credentials()
        env.setdefault("PS_WEB_USER", user)
        env.setdefault("PS_WEB_PASS", password)
    return env


def _compat_mounts(opts: RuntimeOptions, library_paths: list[Path]) -> list[str]:
    """Library paths for STEAM_COMPAT_MOUNTS, each followed by its
    ``/home/<user>`` spelling while the /home root is mounted: a
    libraryfolders.vdf or a script using that spelling otherwise names a
    path pressure-vessel never binds, and the game finds no files."""
    serves_home = any(dest == "/home" for _, dest in opts.binds)
    paths: list[str] = []
    for p in library_paths:
        alias = games.home_alias(p) if serves_home else None
        paths += [str(p)] + ([str(alias)] if alias else [])
    return paths


def ensure_home_root(link: tuple[str, Path]) -> Path:
    """Prepare HOME_ROOT for ``link`` (games.home_link) and return it.

    Holds ``player/`` (mount point of the sandbox home) and the one link
    ``<user> -> <resolved home>``; a link with another name or target is
    removed, so a renamed or moved host user never keeps a stale spelling.
    """
    user, real = link
    (HOME_ROOT / Path(games.CONTAINER_HOME).name).mkdir(parents=True, exist_ok=True)
    for entry in HOME_ROOT.iterdir():
        if entry.is_symlink() and (entry.name != user
                                   or os.readlink(entry) != str(real)):
            entry.unlink()
    alias = HOME_ROOT / user
    if not alias.is_symlink():
        alias.symlink_to(real)
    return HOME_ROOT


def _sunshine_only_env(opts: RuntimeOptions, vendor: str) -> dict[str, str]:
    """Env the labwc + sunshine pipeline needs and moonshine has no use for:
    moonshine's compositor opens no evdev device (so nothing fakes a udev
    monitor), encodes through Vulkan Video (so there is no encoder to pick)
    and serves no web UI (so there is no origin to allow-list)."""
    return {
        "PS_CSRF_ORIGINS": csrf_origins(opts.web_port or 0),
        # sunshine encoder for the entrypoint's sunshine.conf: NVENC on
        # NVIDIA, VAAPI on AMD/Intel (Mesa userspace is baked into the image).
        "PS_ENCODER": "vaapi" if vendor in MESA_VENDORS else "nvenc",
        # The seat-shim fakes labwc's udev hotplug monitor via inotify on the
        # bind-mounted /dev/input; device enumeration works through the
        # mounted /run/udev DB either way.
        "PS_FAKE_UDEV": "1",
    }


def podman_run_args(opts: RuntimeOptions, library_paths: list[Path] | None = None) -> list[str]:
    """The full ``podman run`` argument list (everything after the binary).

    Pure builder: with ``library_paths`` omitted it only *discovers* the
    already-provisioned shared libraries — it does not provision as a side
    effect. The run path (:func:`start`) provisions explicitly first and passes
    the result in.
    """
    if library_paths is None:
        library_paths = shared_library_paths(opts.home_dir, provision=False, app_ids=opts.app_ids)

    vendor = gpu_vendor()
    env = container_env(opts, library_paths, vendor=vendor)
    args = []
    if opts.spec.nested_procfs and vendor not in MESA_VENDORS \
            and (CDI_SPEC_DIR / CDI_SPEC_NAME).is_file():
        # Global flag, before the subcommand. Replaces podman's spec search
        # path for this one container.
        args += ["--cdi-spec-dir", str(CDI_SPEC_DIR)]
    args += ["run", "--rm", "--name", CONTAINER_NAME]
    args += ["-it"] if opts.attach else ["-d"]
    # sunshine needs the whole host /dev for the PlayStation pads (kernel HID
    # through uhid: the ds5 switch or a profile pinning ds4/ds5) and moonshine
    # always. Read off the env actually handed to the container, so the flag
    # and the variable can never disagree.
    full_dev = opts.spec.full_dev or env.get("PS_NEEDS_UHID") == "enabled" \
        or env.get("PS_GAMEPAD_DS5") == "enabled"
    args += container_flags(library_paths, opts.home_dir, vendor=vendor,
                            extra_mounts=opts.extra_mounts, full_dev=full_dev,
                            seccomp_profile=(SECCOMP_PROFILE if opts.spec.needs_kcmp
                                             else None),
                            library_rw=opts.library_rw,
                            input_mirror=env.get("PS_GAMEPAD_RECONNECT") == "enabled",
                            nested_procfs=opts.spec.nested_procfs)
    for host, dest in opts.binds:
        args += ["-v", f"{host}:{dest}"]
    args += ["-v", f"{opts.home_dir}:/home/player"]
    for key, val in env.items():
        args += ["-e", f"{key}={val}"]
    args += [opts.image_name]
    return args


def ensure_overlay_dirs(home_dir: Path, overlay_paths: list[Path]) -> None:
    for p in overlay_paths:
        upper, work = config.overlay_dirs(home_dir, p)
        upper.mkdir(parents=True, exist_ok=True)
        work.mkdir(parents=True, exist_ok=True)


def extra_mount_paths(extra_mounts: list[str]) -> tuple[list[Path], list[Path]]:
    """``(overlay_paths, rw_paths)`` from profile ``extra_mounts`` entries.
    Raises ValueError for malformed entries."""
    overlay: list[Path] = []
    rw: list[Path] = []
    for entry in extra_mounts:
        p, writable = config.parse_extra_mount(entry)
        (rw if writable else overlay).append(p)
    return overlay, rw


# podman's default seccomp profile gates kcmp(2) on CAP_SYS_PTRACE, which the
# moonshine backend needs (backends.needs_kcmp). The capability is not usable
# for it: podman puts it in the ambient set for a non-root user, bubblewrap
# refuses to run with capabilities it did not expect, and every Steam and
# Proton start goes through bubblewrap ("Steam now requires user namespaces to
# be enabled"). So the container gets that profile with the one syscall
# ungated, and no capability.
SECCOMP_PROFILE = config.DATA_DIR / "runtime" / "seccomp-kcmp.json"


def allow_kcmp(profile: dict) -> dict:
    """``profile`` with kcmp(2) allowed unconditionally.

    A rule left without names is dropped, an empty ``names`` list is invalid.
    """
    out = copy.deepcopy(profile)
    kept = []
    for rule in out.get("syscalls", []):
        names = [n for n in rule.get("names", []) if n != "kcmp"]
        if names:
            rule["names"] = names
            kept.append(rule)
    kept.append({"names": ["kcmp"], "action": "SCMP_ACT_ALLOW"})
    out["syscalls"] = kept
    return out


def podman_seccomp_default() -> Path | None:
    """The profile podman would apply by default. Asked for rather than
    assumed, containers.conf can point elsewhere."""
    rc, out = _run(["podman", "info", "--format", "json"])
    if rc == 0:
        try:
            path = json.loads(out)["host"]["security"]["seccompProfilePath"]
        except (ValueError, KeyError, TypeError):
            path = ""
        if path and Path(path).is_file():
            return Path(path)
    fallback = Path("/usr/share/containers/seccomp.json")
    return fallback if fallback.is_file() else None


def ensure_seccomp_profile() -> Path | None:
    """Write :data:`SECCOMP_PROFILE` from podman's default, return its path.

    Rewritten whenever the derived content differs, so a podman update to the
    default carries over. None when that default cannot be read.
    """
    src = podman_seccomp_default()
    if src is None:
        return None
    try:
        want = json.dumps(allow_kcmp(json.loads(src.read_text())), sort_keys=True)
    except (OSError, ValueError):
        return None
    try:
        if SECCOMP_PROFILE.read_text() == want:
            return SECCOMP_PROFILE
    except OSError:
        pass
    SECCOMP_PROFILE.parent.mkdir(parents=True, exist_ok=True)
    SECCOMP_PROFILE.write_text(want)
    return SECCOMP_PROFILE


# NVIDIA's CDI spec (nvidia-ctk >= 1.17) carries the
# disable-device-node-modification hook, which mounts a file over
# /proc/driver/nvidia/params. bwrap inherits that as a locked mount, and the
# kernel refuses a fresh procfs while a locked mount covers part of /proc, so
# moonshine refuses to start ("Can't mount proc on /proc"). Neither unmask nor
# root inside the container removes it: the mount comes from the parent
# namespace. Binding the existing /proc instead breaks the nested bwrap of
# Steam's games. So backends with nested_procfs get a spec of their own,
# generated without that hook. The hook only stops the driver's userspace
# from creating /dev/nvidia* nodes, which a rootless container cannot do
# anyway.
CDI_SPEC_DIR = config.DATA_DIR / "runtime" / "cdi"
CDI_SPEC_NAME = "nvidia.yaml"
CDI_DROPPED_HOOK = "disable-device-node-modification"


def ensure_cdi_spec() -> Path | None:
    """Generate the hook-free NVIDIA spec into :data:`CDI_SPEC_DIR`.

    Regenerated on every start: it takes a third of a second, and the spec
    names driver-versioned library paths that a driver update removes. On
    failure the old spec is deleted, so the args builder falls back to the
    system spec and moonshine fails loudly at its sandbox check instead of
    running against a stale driver.
    """
    spec = CDI_SPEC_DIR / CDI_SPEC_NAME
    if shutil.which("nvidia-ctk"):
        CDI_SPEC_DIR.mkdir(parents=True, exist_ok=True)
        rc, _ = _run(["nvidia-ctk", "cdi", "generate",
                      "--disable-hook", CDI_DROPPED_HOOK,
                      "--output", str(spec)], timeout=60)
        if rc == 0 and spec.is_file():
            return CDI_SPEC_DIR
    spec.unlink(missing_ok=True)
    return None


def container_flags(library_paths: list[Path], home_dir: Path,
                    vendor: str | None = None,
                    extra_mounts: list[str] | None = None,
                    full_dev: bool = False,
                    seccomp_profile: Path | None = None,
                    library_rw: bool = False,
                    input_mirror: bool = False,
                    nested_procfs: bool = False) -> list[str]:
    """Devices, isolation and mounts of the rootless runtime container.
    Excludes: container name/detach, the client HOME volume, env, image.

    ``full_dev`` binds the host /dev wholesale, see the branch below.
    ``seccomp_profile`` replaces podman's default, see
    :func:`ensure_seccomp_profile`. ``library_rw`` mounts the shared libraries
    plain read/write, so sandbox-side game updates persist to the host.
    ``input_mirror`` (gamepad_reconnect) mounts the real /dev/input at
    /dev/input-real plus a tmpfs at /dev/input, which the entrypoint's mirror
    daemon fills with symlinks. ``nested_procfs`` lifts podman's /proc masks,
    see ``backends.Backend.nested_procfs``."""
    vendor = vendor or gpu_vendor()
    if vendor in MESA_VENDORS:
        # AMD/Intel: plain DRI nodes; Mesa Vulkan (RADV/ANV) + VAAPI userspace
        # is baked into the image (no host-version coupling like NVIDIA).
        args = [
            "--device", "/dev/dri",
            "--security-opt", "label=disable",
        ]
    else:
        # --device /dev/nvidia-modeset is REQUIRED and NOT injected by the CDI
        # `nvidia.com/gpu=all` spec: without it gamescope's nested-wayland
        # Vulkan output fails with VK_ERROR_UNKNOWN / `vulkan_make_output failed`.
        args = [
            "--device", "nvidia.com/gpu=all",
            "--device", "/dev/nvidia-modeset",
            "--security-opt", "label=disable",
        ]
    # --userns=keep-id: the container user IS this host user, which is the
    # whole access model — the mounted HOME stays writable and the udev OWNER
    # rule's chown on /dev/uinput + the streaming devices applies to the
    # container's processes. No --group-add/--device-cgroup-rule: rootless
    # podman has no devices cgroup, and groups don't map anyway.
    # --shm-size: podman's default /dev/shm is 64M — far too small for Steam's
    # CEF. Once it fills, every Chromium renderer crashes in a ~2.5s loop
    # (visible as a black Big Picture UI with a white flash per reload).
    args += [
        "--userns=keep-id",
        "--network", "host",
        # Follow the host timezone; without this the container runs on UTC
        # and in-game/Steam clocks are off for non-UTC hosts.
        "--tz", "local",
        "--shm-size=1g",
    ]
    # ntsync for Proton, when the host has it. full_dev binds /dev wholesale
    # and already carries the node. Conditional: --device on a missing node
    # fails container creation, which would break every pre-6.14 host.
    if not full_dev and ntsync_usable():
        args += ["--device", str(NTSYNC_DEV)]
    if seccomp_profile is not None:
        args += ["--security-opt", f"seccomp={seccomp_profile}"]
    if nested_procfs:
        # Without it moonshine refuses to start ("bubblewrap cannot create a
        # sandbox ... Can't mount proc on /proc"): the kernel mounts a new
        # procfs in a child user namespace only when no part of the existing
        # one is covered. /proc/* is the narrowest set that passes; /sys stays
        # masked. NVIDIA additionally needs CDI_SPEC_DIR.
        args += ["--security-opt", "unmask=/proc/*"]
    if full_dev:
        # A kernel HID device created via /dev/uhid brings a dynamically
        # appearing /dev/hidraw* node that Steam Input needs and that cannot
        # be pre-mounted. Access control is unchanged: rootless podman has no
        # device cgroup, so this is the file permissions the user already has.
        args += ["-v", "/dev:/dev"]
        if input_mirror:
            args += ["-v", "/dev/input:/dev/input-real"]
    else:
        args += ["--device", "/dev/uinput",
                 "-v", "/dev/input:"
                       + ("/dev/input-real" if input_mirror else "/dev/input")]
    if input_mirror:
        # User-writable so the mirror (running as this uid via keep-id) can
        # create and remove the symlinks.
        args += ["--tmpfs", "/dev/input:rw,mode=1777"]
    args += [
        # seatd binds /run/seatd.sock unconditionally → /run must be writable;
        # libinput needs /run/udev for device enumeration (the udev DB is
        # readable through the mount even rootless — only uevents are not).
        "--tmpfs", "/run:rw,mode=1777",
        "-v", "/run/udev:/run/udev:ro",
        # Host tmpfs for volatile container→host data (the perf probe's fps
        # sample): keeps a per-second rewrite off the disk, unlike the mounted
        # HOME. The entrypoint only uses it when the mount is present.
        "-v", f"{config.RUNTIME_SHARE_DIR}:/run/podstage",
    ]
    if vendor not in MESA_VENDORS:
        args += nvidia_lib32_mounts()
    # :ro breaks pending updates ("Disk write failure"). The default overlay
    # gives Steam a writable view while the host library stays untouched;
    # library_rw mounts plain rw so updates persist to the host instead.
    for p in library_paths:
        if library_rw:
            args += ["-v", f"{p}:{p}"]
        else:
            upper, work = config.overlay_dirs(home_dir, p)
            args += ["-v", f"{p}:{p}:O,upperdir={upper},workdir={work}"]
    # Profile extra_mounts (non-Steam games/launchers, launched from Big
    # Picture via non-Steam shortcuts): overlay by default like the
    # libraries; ":rw" mounts plain and writable for launchers that update
    # themselves in place. Container path = host path so shortcut paths
    # keep working.
    overlay_extra, rw_extra = extra_mount_paths(extra_mounts or [])
    for p in overlay_extra:
        upper, work = config.overlay_dirs(home_dir, p)
        args += ["-v", f"{p}:{p}:O,upperdir={upper},workdir={work}"]
    for p in rw_extra:
        args += ["-v", f"{p}:{p}"]
    return args


# -- image build + staleness ------------------------------------------------

# sha256 of the image's source dir baked in at build time; doctor and start()
# compare it against the sources to flag a forgotten rebuild. Each backend
# hashes its own containers/<x>/ (backends.Backend.src_subdir).
SRC_HASH_LABEL = "io.podstage.src-hash"


def runtime_src_dir(backend: str = backends.DEFAULT) -> Path:
    return resources.ROOT / backends.get(backend).src_subdir


# Docs are not image inputs: a README edit must not flag the image
# stale (moonshine rebuilds from source on a stale hash).
_SRC_HASH_SKIP_SUFFIXES = (".md",)


def runtime_src_hash(backend: str = backends.DEFAULT) -> str | None:
    """sha256 over the backend's image sources (relative names + contents),
    the identity of those sources. None when this install carries none.
    Documentation is excluded, see ``_SRC_HASH_SKIP_SUFFIXES``.

    A derived image is only as current as the image it is built FROM, so the
    base's hash is folded in: a change under containers/runtime/ marks the
    moonshine image stale too, instead of leaving it silently layered on
    outdated sources while its own label still matches.
    """
    spec = backends.get(backend)
    src = runtime_src_dir(backend)
    if not src.is_dir():
        return None
    h = hashlib.sha256()
    base = backends.base_of(spec)
    if base is not None:
        base_hash = runtime_src_hash(base.name)
        if base_hash is None:
            return None
        h.update(base_hash.encode() + b"\0")
    for p in sorted(src.rglob("*")):
        if p.is_file() and p.suffix not in _SRC_HASH_SKIP_SUFFIXES:
            h.update(str(p.relative_to(src)).encode() + b"\0" + p.read_bytes())
    return h.hexdigest()


# Untagged AND carrying podstage's own build label: the current images are
# tagged, and other projects' build-cache layers have no label. Dropping
# either filter would sweep foreign images off the machine. Intermediate
# layers inherit the label too, so this must NOT be run with `-a`.
STALE_IMAGE_FILTERS = ["--filter", "dangling=true",
                       "--filter", f"label={SRC_HASH_LABEL}"]
# Removing one generation exposes the labelled image below it, so the prune
# repeats. The cap is what keeps a podman that keeps reporting the same id
# from spinning; in practice this converges in two rounds.
STALE_IMAGE_ROUNDS = 8


def stale_images() -> list[tuple[str, int]]:
    """(id, bytes) of images left over from earlier builds of this project."""
    rc, out = _run(["podman", "images", *STALE_IMAGE_FILTERS,
                    "--format", "{{.ID}} {{.VirtualSize}}"])
    if rc != 0:
        return []
    found = []
    for line in out.splitlines():
        parts = line.split()
        if len(parts) != 2:
            continue
        try:
            found.append((parts[0], int(parts[1])))
        except ValueError:
            continue
    return found


def prune_stale_images() -> tuple[int, int]:
    """Remove superseded build images. Returns (count, bytes).

    ``-f`` is required, not a convenience: an interrupted build leaves a
    buildah working container behind that pins the image, `podman image rm`
    then fails with "image is in use by a container", and those containers do
    not show up in `podman ps -a` at all (only ``--external``). ``-f`` also
    stops containers using the image, so the CALLER must ensure no session is
    running: rebuilding during a session leaves that session's image untagged
    and labelled, which puts it in this very set.
    """
    removed = freed = 0
    for _ in range(STALE_IMAGE_ROUNDS):
        batch = stale_images()
        if not batch:
            break
        rc, _out = _run(["podman", "image", "rm", "-f",
                         *(i for i, _ in batch)], timeout=300)
        removed += len(batch)
        freed += sum(b for _, b in batch)
        if rc != 0:
            break
    return removed, freed


def image_label(image: str, label: str) -> str:
    """A label of a local image, "" when it or the image is missing."""
    rc, out = _run(["podman", "image", "inspect", "--format",
                    f'{{{{index .Config.Labels "{label}"}}}}', image])
    out = out.strip()
    return out if rc == 0 and out != "<no value>" else ""


def image_src_hash(image: str = "", backend: str = backends.DEFAULT) -> str | None:
    """The image's source-hash label (None: no image or unlabeled build)."""
    return image_label(image or backends.get(backend).image, SRC_HASH_LABEL) or None


def image_is_stale(image: str = "", backend: str = backends.DEFAULT) -> bool | None:
    """True: image older than the sources (or unlabeled). False: matches.
    None: nothing to compare (no checkout or no image)."""
    current = runtime_src_hash(backend)
    if current is None:
        return None
    image = image or backends.get(backend).image
    rc, _ = _run(["podman", "image", "exists", image])
    if rc != 0:
        return None
    return image_src_hash(image, backend) != current


def image_exists(image: str) -> bool:
    return _run(["podman", "image", "exists", image])[0] == 0


# -- build progress ---------------------------------------------------------
#
# podman prints "STEP n/m: <cmd>" per step and "--> Using cache <sha>" for a
# step it skips, which is everything needed to drive a progress bar.

_STEP_RE = re.compile(r"^STEP (\d+)/(\d+):\s*(.*)$")
_CACHE_RE = re.compile(r"^-->\s+Using cache\b")
_COMMIT_RE = re.compile(r"^COMMIT\b")

# Time weights, not sizes: a RUN compiles or downloads, everything else
# (COPY/ENV/USER/EXPOSE/ENTRYPOINT/FROM off a local base) is near-instant. Two
# classes on purpose — naming the expensive steps would need a weight table
# per Containerfile and would rot on the next edit there.
_WEIGHT_RUN = 10
_WEIGHT_CHEAP = 1


@dataclass(frozen=True)
class BuildStep:
    """One progress update from a running `podman build`."""

    image: str
    index: int
    total: int
    text: str
    cached: bool
    fraction: float


class BuildProgress:
    """Turns podman's build output into monotonic BuildStep updates.

    A step's share of the time is unknown until it runs: finished steps are
    weighted by kind, unseen ones by the running average, and a cache hit
    re-weights its step down so a mostly-cached rebuild runs the bar out fast.
    The fraction never decreases, because the estimate moves both ways as the
    average settles.
    """

    def __init__(self, image: str) -> None:
        self.image = image
        self._weights: dict[int, int] = {}
        self._index = 0
        self._total = 0
        self._text = ""
        self._done_through = 0
        self._fraction = 0.0

    def _emit(self, cached: bool) -> BuildStep:
        return BuildStep(self.image, self._index, self._total, self._text,
                         cached, self._fraction)

    def _advance(self, done_through: int) -> None:
        self._done_through = max(self._done_through, done_through)
        done = sum(self._weights.get(i, _WEIGHT_CHEAP)
                   for i in range(1, self._done_through + 1))
        unseen = max(self._total - self._done_through, 0)
        avg = (sum(self._weights.values()) / len(self._weights)
               if self._weights else _WEIGHT_RUN)
        total = done + unseen * avg
        fraction = done / total if total else 0.0
        self._fraction = min(1.0, max(self._fraction, fraction))

    def feed(self, line: str) -> BuildStep | None:
        """One line of podman output; a BuildStep when it moved the bar."""
        m = _STEP_RE.match(line.strip())
        if m:
            self._index, self._total = int(m.group(1)), int(m.group(2))
            # Kept whole: the GUI elides to its own width and keeps the rest
            # in a tooltip, so truncating here would only lose information.
            text = " ".join(m.group(3).split())
            self._text = text
            self._weights[self._index] = (
                _WEIGHT_RUN if text.upper().startswith("RUN") else _WEIGHT_CHEAP)
            self._advance(self._index - 1)
            return self._emit(cached=False)
        if self._index and _CACHE_RE.match(line.strip()):
            self._weights[self._index] = _WEIGHT_CHEAP
            self._advance(self._index)
            return self._emit(cached=True)
        if self._index and _COMMIT_RE.match(line.strip()):
            self._fraction = 1.0
            self._done_through = self._total
            return self._emit(cached=False)
        return None


def _build_streaming(cmd: list[str], image: str,
                     on_progress: Callable[[BuildStep], None]) -> None:
    """Run the build, reporting each step. Raises RuntimeError on failure.

    stderr is merged into stdout: podman writes the STEP lines to stderr, and
    reading two pipes without a reader thread deadlocks on a full buffer.
    """
    tail: deque[str] = deque(maxlen=12)
    progress = BuildProgress(image)
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE,
                         stderr=subprocess.STDOUT, text=True, bufsize=1)
    # stdout=PIPE means p.stdout is never None; the annotation says otherwise.
    for line in p.stdout or ():
        tail.append(line.rstrip())
        step = progress.feed(line)
        if step is not None:
            on_progress(step)
    if p.wait(timeout=7200) != 0:
        raise RuntimeError("podman build failed:\n" + "\n".join(tail))


def build_image(image: str = "", backend: str = backends.DEFAULT, *,
                quiet: bool = True,
                on_progress: Callable[[BuildStep], None] | None = None) -> str:
    """Build a backend's image with the source-hash label (CLI and GUI both
    come through here). ``quiet=False`` streams podman's output.

    A backend whose image derives from another one (moonshine builds FROM the
    runtime image) brings its base up first when that base is missing OR
    stale. Building on a stale base would be silently wrong: podman layers on
    whatever the tag points at today, while the source hash stamped here
    already covers the newer base sources, so the label would claim a
    currency the image does not have.
    """
    spec = backends.get(backend)
    image = image or spec.image
    src = runtime_src_dir(backend)
    if not src.is_dir():
        raise RuntimeError(f"{src} not found: this install carries no image sources")
    base = backends.base_of(spec)
    if base is not None and (not image_exists(base.image)
                             or image_is_stale(backend=base.name)):
        _log.info(f"[podstage] {base.image} is missing or stale, building it first")
        build_image(backend=base.name, quiet=quiet, on_progress=on_progress)
    cmd = ["podman", "build", "-t", image]
    src_hash = runtime_src_hash(backend)
    if src_hash:
        cmd += ["--label", f"{SRC_HASH_LABEL}={src_hash}"]
    cmd.append(str(src))
    if on_progress is not None:
        _build_streaming(cmd, image, on_progress)
    elif quiet:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=7200,
                           check=False)
        if p.returncode != 0:
            tail = "\n".join((p.stdout + p.stderr).strip().splitlines()[-8:])
            raise RuntimeError(f"podman build failed:\n{tail}")
    else:
        rc = subprocess.call(cmd)
        if rc != 0:
            raise RuntimeError(f"podman build failed (exit {rc})")
    return f"{image} built"


# -- mDNS discovery ---------------------------------------------------------

# Fixed mDNS instance name. The machine's own hostname resolves to
# 127.0.0.1 plus an unreachable link-local here; moonlight then lists
# no host at all, silently.
STREAM_HOSTNAME = "podstage-stream.local"


def _own_scope(argv: list[str]) -> list[str]:
    """``argv`` in its own transient user scope when this process runs in a
    systemd unit (``INVOCATION_ID``), else unchanged. The web service starts
    sessions: a stop or restart of its unit kills every process in the
    unit's cgroup, and ``start_new_session`` does not leave the cgroup.
    Without a scope, conmon stays in the cgroup of the process that ran
    ``podman run`` and a SIGTERM to it stops the container (the session
    ends), and the publishers die while the container streams on (the
    session silently drops out of discovery). ``systemd-run --scope`` execs
    the command, so the pid stays the spawned process's; ``--collect`` drops
    the scope once its last process (conmon, after the container exited) is
    gone."""
    if os.environ.get("INVOCATION_ID") and shutil.which("systemd-run"):
        return ["systemd-run", "--user", "--scope", "--quiet", "--collect", "--", *argv]
    return argv


def start_publisher(name: str = "podstage",
                    port: int = DEFAULT_STREAM_PORT) -> tuple[int | None, int | None]:
    """Announce the sunshine instance via the HOST's avahi (the container has
    no avahi daemon; ports are reachable anyway via --network host). Manual
    add-by-IP in moonlight works without this. Requires mDNS allowed in the
    host firewall (firewalld: ``firewall-cmd --add-service=mdns``).

    Only the sunshine backend needs this (``Backend.host_mdns``); moonshine
    answers mDNS itself from inside the container, under its own host name.

    Returns ``(service_pid, host_pid)``; the caller kills both on stop. The
    host publisher is None when there is no LAN address to announce, in which
    case the service falls back to the machine's own name (see
    ``STREAM_HOSTNAME`` for what that costs a same-machine client).
    """
    if shutil.which("avahi-publish-service") is None:
        return None, None
    host_pid, host_args = None, []
    ips = lan_ips()
    if ips and shutil.which("avahi-publish-address"):
        # -R: no reverse record. The machine's own name already owns the PTR
        # for this address, and a second one is refused as a name collision.
        host_pid = subprocess.Popen(
            _own_scope(["avahi-publish-address", "-R", STREAM_HOSTNAME, ips[0]]),
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            start_new_session=True,
        ).pid
        host_args = ["-H", STREAM_HOSTNAME]
    proc = subprocess.Popen(
        _own_scope(["avahi-publish-service", *host_args, name, "_nvstream._tcp",
                    str(port)]),
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        start_new_session=True,
    )
    return proc.pid, host_pid


def _kill_pid(pid: int | None, expect: str = "avahi-publish-service") -> None:
    """Kill ``pid`` only if it still is the process we started: the pid comes
    from a state file that can outlive a crash/reboot, and a recycled pid
    would hit an unrelated process."""
    if not pid:
        return
    try:
        cmdline = Path(f"/proc/{pid}/cmdline").read_bytes()
    except OSError:
        return  # already gone
    if expect and expect.encode() not in cmdline:
        return
    try:
        os.kill(pid, 15)
    except (ProcessLookupError, PermissionError):
        return
    # Reap it: in the long-lived GUI the publishers are children of this
    # process and stay a zombie until waited for. WNOHANG with a short
    # budget avoids blocking; ChildProcessError just means it wasn't ours.
    for _ in range(20):
        try:
            if os.waitpid(pid, os.WNOHANG)[0]:
                return
        except (ChildProcessError, OSError):
            return
        time.sleep(0.05)


# -- state + status ---------------------------------------------------------

def _run(cmd: list[str], timeout: int = 15) -> tuple[int, str]:
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout,
                           check=False)
        return p.returncode, (p.stdout + p.stderr).strip()
    except (OSError, subprocess.SubprocessError) as e:
        return 127, str(e)


def save_state(opts: RuntimeOptions, publisher_pid: int | None,
               host_pid: int | None = None, owner: str = "") -> None:
    """``owner`` names the start that wrote the file, see clear_state."""
    STATE_FILE.parent.mkdir(parents=True, exist_ok=True)
    STATE_FILE.write_text(json.dumps({
        "owner": owner,
        "client": opts.client,
        "home_dir": str(opts.home_dir),
        "resolution": opts.resolution,
        "backend": opts.backend,
        "stream_port": opts.stream_port,
        "publisher_pid": publisher_pid,
        "publisher_host_pid": host_pid,
        "started": int(time.time()),
        "login": opts.login,
        "preview": opts.env.get("PS_THUMBNAIL") != "disabled",
    }))


def load_state() -> dict | None:
    try:
        return json.loads(STATE_FILE.read_text())
    except (OSError, json.JSONDecodeError):
        return None


# Written into the sandbox HOME by the container: the preview frame, and the
# mode the app was launched at (moonshine at every app launch, sunshine with
# dynamic resolution at the first client).
THUMB_FILE = ".cache/podstage/thumb.png"
CLIENT_MODE_FILE = ".cache/podstage/client-mode"


def _since_start(state: dict, name: str) -> bool | None:
    """``name`` under the state's HOME was written since its session
    started; None when the state names neither."""
    home, started = state.get("home_dir"), state.get("started")
    if not isinstance(home, str) or not home or not isinstance(started, int | float):
        return None
    try:
        return (Path(home) / name).stat().st_mtime >= started
    except OSError:
        return False


def first_frame(state: dict | None) -> bool | None:
    """Whether the session of ``state`` has drawn a frame: its preview loop
    captured one since the start. The loop reads the picture the backend
    encodes (moonshine: the nested gamescope's composited output, sunshine:
    the labwc output), so no frame there is no frame for a client either.
    None without a preview loop, or for a state that does not say."""
    if not state or state.get("preview") is not True:
        return None
    return _since_start(state, THUMB_FILE)


def app_launched(state: dict | None) -> bool:
    """A client launched the app of the session of ``state``: the container
    wrote the client mode since the start. Never for sunshine without
    dynamic resolution, whose Steam starts with the container."""
    return bool(state) and _since_start(state or {}, CLIENT_MODE_FILE) is True


def clear_state(owner: str | None = None) -> None:
    """Kill the publishers the state names and delete it. With ``owner``
    given, a file written by another start is left alone: a failing start
    would otherwise delete the running session's state and kill its
    publishers, silently."""
    state = load_state()
    if owner is not None and (state or {}).get("owner", "") != owner:
        return
    if state:
        _kill_pid(state.get("publisher_pid"))
        # Absent in older state files.
        _kill_pid(state.get("publisher_host_pid"), expect="avahi-publish-address")
    STATE_FILE.unlink(missing_ok=True)


# Container states after which nothing runs any more.
_DEAD_STATES = frozenset({"gone", "exited", "stopped", "dead"})


def _container_state() -> str | None:
    """The session container's state from ``podman inspect``, ``gone`` when
    podman knows no such container, None when podman did not answer (a
    timeout, any other error): that says nothing about the container."""
    rc, out = _run(["podman", "container", "inspect", "-f", "{{.State.Status}}", CONTAINER_NAME])
    if rc == 0:
        return out.strip() or None
    return "gone" if "no such" in out.lower() else None


def _container_running() -> bool:
    """One inspect through :func:`_container_state`; an unanswered podman
    reads as not running."""
    return _container_state() == "running"


def container_pid() -> int:
    """Host pid of the session container's init, 0 when none runs."""
    rc, out = _run(["podman", "container", "inspect", "-f", "{{.State.Pid}}",
                    CONTAINER_NAME])
    try:
        return int(out.strip()) if rc == 0 else 0
    except ValueError:
        return 0


def status() -> RuntimeStatus:
    state = load_state() or {}
    if _container_running():
        return RuntimeStatus(True, client=state.get("client"),
                             backend=state.get("backend") or backends.DEFAULT,
                             detail="container running")
    return RuntimeStatus(False, detail="not running")


def is_running() -> bool:
    return status().running


# -- ports and settle ---------------------------------------------------------

# How long a start waits for a held stream port before it refuses. The
# ports sit inside the kernel's ephemeral range (32768-60999), so an
# outbound connection can hold one for a moment.
PORT_WAIT_S = 5.0
PORT_POLL_S = 0.5
# How long a started session is watched for a container that exits on its
# own, and how often. moonshine exits when one of its listeners cannot
# bind, about a second after the start.
SETTLE_S = 5.0
SETTLE_POLL_S = 1.0


class PortBusy(RuntimeError):
    """A port of the session's stream is held on this host."""

    def __init__(self, proto: str, port: int) -> None:
        super().__init__(f"{proto} port {port} of the stream is in use on this host; "
                         "try again in a moment, or move the sandbox's ports")
        self.proto, self.port = proto, port


def session_ports(opts: RuntimeOptions) -> list[tuple[str, int]]:
    """The ports the backend binds for ``opts``: TCP https, http, rtsp and a
    web UI, UDP video, control and audio. Not the UDP extras of
    ``backends.STREAM_UDP_OFFSETS``, which no server binds at its start."""
    p = backends.ports(opts.stream_port)
    tcp = [p["https"], p["http"], p["rtsp"]]
    if opts.web_port is not None:
        tcp.append(opts.web_port)
    return ([("tcp", n) for n in tcp]
            + [("udp", p[k]) for k in ("video", "control", "audio")])


def busy_ports(ports: list[tuple[str, int]]) -> list[tuple[str, int]]:
    """Those of ``ports`` this host holds: a bind on all IPv4 addresses
    fails. TCP binds with SO_REUSEADDR as the servers do, so a connection
    in TIME_WAIT does not count. Binds and closes at once, no listen."""
    held = []
    for proto, port in ports:
        kind = socket.SOCK_STREAM if proto == "tcp" else socket.SOCK_DGRAM
        with socket.socket(socket.AF_INET, kind) as sock:
            if proto == "tcp":
                sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            try:
                sock.bind(("0.0.0.0", port))
            except OSError:
                held.append((proto, port))
    return held


def wait_ports_free(ports: list[tuple[str, int]], wait: float | None = None,
                    poll: float | None = None) -> None:
    """Return once none of ``ports`` is held; raise :class:`PortBusy` for
    the first one still held after ``wait`` seconds. A held port makes
    moonshine exit right after its start, and sunshine stream without the
    listener; neither tells the caller."""
    wait = PORT_WAIT_S if wait is None else wait
    poll = PORT_POLL_S if poll is None else poll
    deadline = time.monotonic() + wait
    while True:
        held = busy_ports(ports)
        if not held:
            return
        if time.monotonic() >= deadline:
            raise PortBusy(*held[0])
        time.sleep(poll)


def settle(owner: str, seconds: float | None = None, poll: float | None = None) -> bool:
    """Watch the session the start ``owner`` (its state file's owner) began
    for ``seconds``. False when its container exited on its own; its state
    is cleared then, publishers included. True while it runs, and once a
    stop or another start took the session over (the state names no longer
    ``owner``, or they hold the session lock): theirs to report. ``podman
    run -d`` returns once the container started, so a server that exits a
    second later would otherwise pass as a running session. Only a
    container podman reports gone or exited counts as dead: a failed
    inspect clearing the state would kill the publishers of a session that
    runs on, silently."""
    seconds = SETTLE_S if seconds is None else seconds
    poll = SETTLE_POLL_S if poll is None else poll
    deadline = time.monotonic() + seconds
    while True:
        if (load_state() or {}).get("owner") != owner:
            return True
        if _container_state() in _DEAD_STATES:
            try:
                with locks.session_lock(wait=locks.SESSION_WAIT):
                    if ((load_state() or {}).get("owner") != owner
                            or _container_state() not in _DEAD_STATES):
                        return True
                    clear_state(owner)
                    return False
            except locks.LockBusy:
                return True
        if time.monotonic() >= deadline:
            return True
        time.sleep(poll)


# -- lifecycle --------------------------------------------------------------

def start(opts: RuntimeOptions) -> RuntimeStatus:
    """Start the runtime container. Raises RuntimeError if one already runs
    (single-client model: games can only run from one Steam instance at a
    time), and for a ``seat_rules`` backend while the installed udev seat
    rule misses a device match (:func:`udev.seat_rule_refusal`). No caller
    passes a force past the latter: the cost is the desktop receiving the
    client's keyboard.

    The session lock is held from the running check through ``podman run``,
    so two starters cannot both pass the check; a second one gets
    :class:`locks.LockBusy`. An attached run releases it once the container
    is seen running (see _run_attached): the container runs for the whole
    session and ``stop`` from another process must get through. The state
    carries a per-start owner, so a failing start never clears the state of
    a session that won the race.

    A stream port held on this host refuses the start with
    :class:`PortBusy` after a short wait (:func:`wait_ports_free`).
    """
    if opts.client:
        config.validate_client_name(opts.client)
    owner = uuid.uuid4().hex
    with ExitStack() as held:
        held.enter_context(locks.session_lock(wait=locks.SESSION_WAIT))
        st = status()
        if st.running:
            who = f" (client '{st.client}')" if st.client else ""
            raise RuntimeError(f"a podstage session is already running{who}; stop it first")

        spec = opts.spec
        if not image_exists(opts.image_name):
            raise RuntimeError(
                f"the {spec.label} image ({opts.image_name}) is not built. Run: "
                f"podstage runtime build --backend {spec.name}")
        if spec.seat_rules and (refusal := udev.seat_rule_refusal()):
            raise RuntimeError(refusal)
        if image_is_stale(opts.image, backend=opts.backend):
            _log.info(f"[podstage] the {spec.label} image is stale, {spec.src_subdir}/ "
                      "changed since it was built; rebuild with: "
                      f"podstage runtime build --backend {spec.name}")

        # Written on the run path, the args builder only names it. Without it
        # moonshine's import cache falls back to comparing inodes.
        if spec.needs_kcmp and ensure_seccomp_profile() is None:
            raise RuntimeError(
                f"the {spec.label} backend needs a seccomp profile derived from "
                "podman's default, and that default could not be read (`podman "
                "info`, host.security.seccompProfilePath)")

        if spec.nested_procfs and gpu_vendor() not in MESA_VENDORS \
                and ensure_cdi_spec() is None:
            _log.info("[podstage] could not generate a CDI spec without the "
                      f"{CDI_DROPPED_HOOK} hook (nvidia-ctk); the {spec.label} "
                      "sandbox will not start on the system spec")

        # Provision here (the one place with the side effect), then hand the
        # discovered libraries to the pure args builder.
        library_paths = shared_library_paths(opts.home_dir, provision=opts.provision,
                                             app_ids=opts.app_ids)
        if opts.provision:
            _sync_games(opts)
        # Extra mounts fail fast on a bad or vanished source: a missing bind
        # source would make podman create it, and a typo would surface only as a
        # broken non-Steam shortcut inside Big Picture.
        overlay_extra, rw_extra = extra_mount_paths(opts.extra_mounts)  # raises on garbage
        missing = [p for p in overlay_extra + rw_extra if not p.is_dir()]
        if missing:
            raise RuntimeError("extra mount source missing: "
                               + ", ".join(str(p) for p in missing))
        ensure_overlay_dirs(opts.home_dir,
                            ([] if opts.library_rw else library_paths) + overlay_extra)
        # Bind source must exist, or podman creates it root-owned in the tmpfs.
        config.RUNTIME_SHARE_DIR.mkdir(parents=True, exist_ok=True)
        if opts.mode in ("pipeline", "desktop"):
            wait_ports_free(session_ports(opts))
        # In its own scope under the web unit: see _own_scope. A deliberate
        # stop goes through ``podman stop`` and is unaffected.
        argv = _own_scope(["podman"] + podman_run_args(opts, library_paths=library_paths))
        publisher_pid = host_pid = None
        if spec.host_mdns and opts.mode in ("pipeline", "desktop"):
            publisher_pid, host_pid = start_publisher(advertised_name(opts),
                                                      port=opts.stream_port)
        save_state(opts, publisher_pid, host_pid, owner=owner)
        try:
            if opts.attach:
                rc = _run_attached(argv, held)
                clear_state(owner)
                if rc != 0:
                    raise RuntimeError(f"container exited with status {rc}")
                return RuntimeStatus(False, detail="attached run finished")
            rc, out = _run(argv, timeout=300)
            if rc != 0:
                raise RuntimeError(f"podman run failed: {out}")
            return status()
        except BaseException:
            clear_state(owner)
            raise


_ATTACH_POLL = 0.1
_ATTACH_SETTLE = 60.0


def _run_attached(argv: list[str], held: ExitStack) -> int:
    """Run ``argv`` in the foreground and return its exit status. ``held``
    (the session lock) is released once the container runs, the process
    exited, or ``_ATTACH_SETTLE`` passed. Released earlier, a second start
    could pass the running check before the container exists and overwrite
    this run's state: its publisher pids would be lost and the publishers
    leak, silently."""
    proc = subprocess.Popen(argv)
    try:
        deadline = time.monotonic() + _ATTACH_SETTLE
        while proc.poll() is None and not _container_running() \
                and time.monotonic() < deadline:
            time.sleep(_ATTACH_POLL)
        held.close()
        return proc.wait()
    except BaseException:
        proc.kill()
        proc.wait()
        raise


def _sync_games(opts: RuntimeOptions) -> None:
    """Write the profile's non-Steam games into the sandbox Steam, which is
    not running yet (games.sync), and the save sync plans of its vaults."""
    res = games.sync(opts.home_dir, opts.games, sandbox=opts.client)
    games.write_save_plans(opts.home_dir, opts.client, opts.games)
    if res.skipped and opts.games:
        _log.info(f"[podstage] non-Steam games not written: {res.skipped}")
    for verb, names in (("added", res.added), ("updated", res.updated),
                        ("removed", res.removed),
                        ("prefix moved", res.moved)):
        if names:
            _log.info(f"[podstage] non-Steam games {verb}: {', '.join(names)}")
    for problem in res.problems:
        _log.info(f"[podstage] non-Steam game: {problem}")


def exec_in(cmd: list[str], timeout: int = 15) -> tuple[int, str]:
    """Run ``cmd`` in the session container as the host user.

    Under keep-id that is the uid Steam and its games run as: files the
    command writes in the sandbox and the vaults keep their owner.
    """
    return _run(["podman", "exec", "-u", f"{os.getuid()}:{os.getgid()}",
                 CONTAINER_NAME, *cmd], timeout=timeout)


def gamepad_reconnect(hold_ms: int = 3000) -> None:
    """Fake an unplug/replug of the connected gamepads in the running
    container: pad-bounce removes and restores their /dev/input symlinks,
    which exist only with the input mirror (gamepad_reconnect experimental
    feature, see containers/runtime/pad-bounce.c). Blocks for the hold.
    Raises RuntimeError with the reason (no session, mirror inactive, no
    gamepad, image predating the helper).
    """
    if not _container_running():
        raise RuntimeError("no streaming session is running")
    rc, out = _run(["podman", "exec", CONTAINER_NAME, "podstage-pad-bounce",
                    str(hold_ms)], timeout=hold_ms // 1000 + 30)
    if rc != 0:
        msg = f"gamepad reconnect failed: {out or f'exit {rc}'}"
        if "podstage-pad-bounce" in out:  # helper missing → image too old
            msg += " (the runtime image predates the helper; rebuild with: podstage runtime build)"
        raise RuntimeError(msg)


class SessionChanged(RuntimeError):
    """The session a caller checked was replaced before its stop."""


def stop(timeout: int = 20, *, started: int | None = None) -> bool:
    """Stop the runtime container if it is running. Raises
    :class:`locks.LockBusy` while another process starts or stops it.
    ``started``: the state file's stamp of the session the caller checked;
    another one raises :class:`SessionChanged` and stops nothing. Read under
    the lock: a start between the caller's check and this stop would
    otherwise be stopped in its place, silently."""
    stopped = False
    with locks.session_lock(wait=locks.SESSION_WAIT):
        if started is not None and (load_state() or {}).get("started") != started:
            raise SessionChanged("the session was replaced since it was checked")
        if status().running:
            rc, out = _run(["podman", "stop", "-t", str(timeout), CONTAINER_NAME],
                           timeout=timeout + 40)
            if rc != 0:
                raise RuntimeError(f"podman stop failed: {out}")
            stopped = True
        clear_state()
    return stopped
