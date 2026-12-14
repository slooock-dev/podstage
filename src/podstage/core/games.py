"""Non-Steam games of a sandbox: shortcuts, launchers, art, mounts, locks.

:func:`sync` writes a profile's :class:`config.GameEntry` list into the
sandbox Steam before the container starts: ``shortcuts.vdf`` entries tagged
``podstage``, launcher scripts, grid art and compat-tool mappings. It must
run while the sandbox Steam is not running, Steam rewrites
``shortcuts.vdf`` from memory on exit and would drop the change silently.
"""

from __future__ import annotations

import json
import os
import re
import shlex
import shutil
import stat
import zlib
from dataclasses import dataclass, field
from pathlib import Path, PurePosixPath

from .. import config
from . import binvdf, provisioner, savesync

# Where the runtime mounts the sandbox home (runtime.podman_run_args).
CONTAINER_HOME = "/home/player"
LAUNCHER_DIR = ".local/share/podstage/launchers"
# Last shortcut appid per game id, to carry a prefix across an id change.
APPIDS_FILE = ".local/share/podstage/game-appids.json"
STEAM_DIR = ".local/share/Steam"
TAG = "podstage"
UMU_RUN = "umu-run"
ART_EXTS = (".png", ".jpg", ".jpeg")
# Steam's grid file stem per art slot; the icon is ours, the shortcut's
# ``icon`` field points at it.
_ART_STEM = {"grid": "{}p", "wide": "{}", "hero": "{}_hero",
             "logo": "{}_logo", "icon": "{}_icon"}
_DEFAULT_TOOL = "proton_experimental"
# Save sync (core.savesync). Host save folders mount at
# STAGING_ROOT/<game id>/<pair index>, never at their own path, so only the
# engine writes into them. The engine runs from its copy in the sandbox.
PREFIX_TOKEN = "${PREFIX}"
STAGING_ROOT = "/run/podstage-saves"
ENGINE_FILE = ".local/share/podstage/savesync.py"
ENGINE_PATH = f"{CONTAINER_HOME}/{ENGINE_FILE}"

# A mount over one of these would hide the session's own system. Exact
# matches only for the roots that also hold user data (/var/home on
# image-based distros, /mnt, /media, /tmp).
_SYSTEM_TREES = ("/usr", "/etc", "/bin", "/sbin", "/lib", "/lib32", "/lib64",
                 "/proc", "/sys", "/dev", "/run", "/boot", CONTAINER_HOME)
_SYSTEM_ROOTS = ("/", "/home", "/var", "/opt", "/mnt", "/media", "/srv", "/tmp")


# -- values -------------------------------------------------------------------

def host_home() -> Path:
    """The host home with symlinks resolved.

    Image-based distros link /home to /var/home, and the session has only the
    spelling it was given: Steam's library paths and most scripts use the
    resolved one, so ``~`` must too, or a game's paths miss their mounts.
    """
    return Path.home().resolve()


def expand(value: str, home: Path | None = None) -> str:
    """Resolve ``~``, ``${HOST_HOME}`` and ``${SANDBOX_HOME}``."""
    host = str(home or host_home())
    if value == "~" or value.startswith("~/"):
        value = host + value[1:]
    return value.replace("${HOST_HOME}", host).replace("${SANDBOX_HOME}",
                                                       CONTAINER_HOME)


def target(g: config.GameEntry) -> str:
    return expand(g.target.strip())


def workdir(g: config.GameEntry) -> str:
    """The game's working directory: ``workdir`` or the target's folder."""
    if g.workdir.strip():
        return expand(g.workdir.strip())
    t = target(g)
    return str(Path(t).parent) if "/" in t else CONTAINER_HOME


def launcher_path(g: config.GameEntry) -> str:
    """Session path of the generated launcher (native and umu kinds)."""
    return f"{CONTAINER_HOME}/{LAUNCHER_DIR}/{g.id}.sh"


def shortcut_exe(g: config.GameEntry) -> str:
    """The shortcut's ``Exe`` field, quoted the way Steam stores it."""
    exe = target(g) if g.kind == "proton" else launcher_path(g)
    return f'"{exe}"'


def shortcut_appid(g: config.GameEntry) -> int:
    """Steam's shortcut app id: crc32 over Exe and name, top bit set.

    Stable while the name and (for proton) the exe stay the same; play time,
    Steam Input layout and compat choice hang off it.
    """
    return zlib.crc32((shortcut_exe(g) + g.name).encode()) | 0x80000000


def game_id64(g: config.GameEntry) -> int:
    """The id ``steam://rungameid/`` takes for a shortcut."""
    return (shortcut_appid(g) << 32) | 0x02000000


# -- mounts -------------------------------------------------------------------

def is_system_path(path: Path) -> bool:
    s = str(path)
    if s in _SYSTEM_ROOTS:
        return True
    return any(s == t or s.startswith(t + "/") for t in _SYSTEM_TREES)


@dataclass
class MountRow:
    """One folder a game needs in the session."""

    path: Path
    writable: bool
    origin: str  # "target", "workdir", "prefix" or "added"


def game_mount_rows(g: config.GameEntry) -> list[MountRow]:
    """Folders ``g`` needs: derived ones read-only (the umu prefix
    writable, Wine writes there), then its own ``mounts``.

    Raises ``ValueError`` for an own mount that is relative or a system path.
    Derived folders inside the sandbox or the session's system are skipped,
    they are already there.
    """
    rows: list[MountRow] = []
    derived: list[tuple[str, str]] = []
    t = target(g)
    if t.startswith("/"):
        derived.append((str(Path(t).parent), "target"))
    if g.workdir.strip():
        derived.append((workdir(g), "workdir"))
    if g.kind == "umu" and g.prefix.strip():
        derived.append((expand(g.prefix.strip()), "prefix"))
    for path, origin in derived:
        p = Path(path)
        if p.is_absolute() and not is_system_path(p):
            rows.append(MountRow(p, origin == "prefix", origin))
    for entry in g.mounts:
        p, writable = config.parse_extra_mount(expand(entry))
        if is_system_path(p):
            raise ValueError(f"game {g.id!r}: {p} would hide the session's "
                             "own system")
        rows.append(MountRow(p, writable, "added"))
    return rows


def merge_mounts(entries: list[str]) -> list[str]:
    """``extra_mounts`` entries deduplicated, ``:rw`` winning.

    A folder inside another one is dropped when the outer one already gives
    it the same or more access; a writable folder inside a read-only one
    stays, as its own bind on top of the overlay.
    """
    access: dict[Path, bool] = {}
    for entry in entries:
        p, writable = config.parse_extra_mount(entry)
        access[p] = access.get(p, False) or writable
    kept: list[str] = []
    for p in sorted(access):
        covered = any(p != q and p.is_relative_to(q)
                      and (access[q] or not access[p]) for q in access)
        if not covered:
            kept.append(f"{p}:rw" if access[p] else str(p))
    return kept


def session_mounts(cfg: config.SessionConfig) -> tuple[list[str], list[Path]]:
    """``(mounts, missing)``: the profile's ``extra_mounts`` plus every
    game's folders, and the game folders that do not exist on the host.

    A missing game folder is left out instead of failing the start: that
    one game breaks, the rest of the session does not.
    """
    entries = list(cfg.extra_mounts)
    missing: list[Path] = []
    for g in cfg.games:
        for row in game_mount_rows(g):
            if row.path.is_dir():
                entries.append(f"{row.path}:rw" if row.writable else str(row.path))
            elif row.path not in missing:
                missing.append(row.path)
    return merge_mounts(entries), missing


# -- launchers ----------------------------------------------------------------

_PV_KEYS = ("PRESSURE_VESSEL_FILESYSTEMS_RW", "PRESSURE_VESSEL_FILESYSTEMS_RO")


def runtime_env(g: config.GameEntry) -> dict[str, str]:
    """The game's ``env`` plus its folders for the Steam Runtime container.

    Proton and umu-run start the game in pressure-vessel, which shows only
    ``$HOME`` (``/home/player``) and its own paths: a host folder mounted
    into the session stays invisible there unless listed in
    ``PRESSURE_VESSEL_FILESYSTEMS_RW/RO``. Without it the game fails with
    a bare exit code. A path with ``:`` cannot be listed (the separator)
    and is skipped.
    """
    env = {k: expand(v) for k, v in g.env.items()}
    try:
        rows = game_mount_rows(g)
    except ValueError:
        rows = []
    for key, writable in zip(_PV_KEYS, (True, False), strict=True):
        paths = [str(r.path) for r in rows
                 if r.writable == writable and ":" not in str(r.path)]
        paths = list(dict.fromkeys(paths))
        if paths:
            env[key] = ":".join(([env[key]] if env.get(key) else []) + paths)
    return env


def saves_wrapper_path(g: config.GameEntry) -> str:
    """Session path of a proton game's save sync wrapper."""
    return f"{CONTAINER_HOME}/{LAUNCHER_DIR}/{g.id}-saves.sh"


def _save_hook(g: config.GameEntry, sandbox: str, command: str) -> list[str]:
    """Lines running ``command`` between the engine's ``pre`` and ``post``.

    The game must not be ``exec``ed: ``post`` runs after it. Engine failures
    are ignored, a sync problem must never keep the game from starting.
    """
    if not sandbox:
        raise ValueError(f"game {g.id!r}: save sync needs the sandbox name")
    vault = shlex.quote(str(config.saves_vault(sandbox, g.id)))
    engine = shlex.quote(ENGINE_PATH)
    gid = shlex.quote(g.id)
    return [f"export {savesync.GAME_ENV}={gid}",
            f"python3 {engine} pre {vault} --pid $$ --game {gid} || true",
            command,
            "rc=$?",
            f"python3 {engine} post {vault} || true",
            "exit $rc"]


def saves_wrapper(g: config.GameEntry, *, sandbox: str) -> str:
    """The wrapper a proton game's ``LaunchOptions`` put before ``%command%``."""
    lines = ["#!/bin/sh",
             f"# podstage save sync for game '{g.id}', rewritten at every session start."]
    lines += _save_hook(g, sandbox, '"$@"')
    return "\n".join(lines) + "\n"


def launcher_script(g: config.GameEntry, *, sandbox: str = "") -> str:
    """The script a native or umu shortcut runs. With ``saves`` the game
    runs between the sync hooks (``sandbox`` names the vault)."""
    lines = ["#!/bin/sh",
             f"# podstage game '{g.id}', rewritten at every session start."]
    env = runtime_env(g)
    if g.kind == "umu" and g.prefix.strip():
        env.setdefault("WINEPREFIX", expand(g.prefix.strip()))
    for key, value in env.items():
        if key in _PV_KEYS:
            # Appends to a value inherited from Steam's environment.
            lines.append(f'export {key}="${{{key}:+${key}:}}"{shlex.quote(value)}')
        else:
            lines.append(f"export {key}={shlex.quote(value)}")
    lines.append(f"cd {shlex.quote(workdir(g))} || exit 1")
    argv = [target(g)] + shlex.split(expand(g.args))
    if g.kind == "umu":
        argv = [UMU_RUN] + argv
    command = " ".join(shlex.quote(a) for a in argv)
    if g.saves:
        lines += _save_hook(g, sandbox, command + ' "$@"')
    else:
        lines.append("exec " + command)
    return "\n".join(lines) + "\n"


def launch_options(g: config.GameEntry) -> str:
    """``LaunchOptions`` of a proton shortcut: env, then the save sync
    wrapper, before ``%command%``."""
    if g.kind != "proton":
        return ""
    env = runtime_env(g)
    if not (env or g.args.strip() or g.saves):
        return ""
    parts = [f"{k}={shlex.quote(v)}" for k, v in env.items()]
    if g.saves:
        parts.append(shlex.quote(saves_wrapper_path(g)))
    parts.append("%command%")
    if g.args.strip():
        parts.append(expand(g.args.strip()))
    return " ".join(parts)


def write_launchers(home: Path, games: list[config.GameEntry], *,
                    sandbox: str = "") -> None:
    """Write the launcher of every native/umu game and the save wrapper of
    every proton game with ``saves``, drop the rest."""
    d = home / LAUNCHER_DIR
    wanted = {f"{g.id}.sh": launcher_script(g, sandbox=sandbox)
              for g in games if g.kind in ("native", "umu")}
    wanted.update({f"{g.id}-saves.sh": saves_wrapper(g, sandbox=sandbox)
                   for g in games if g.kind == "proton" and g.saves})
    if wanted:
        d.mkdir(parents=True, exist_ok=True)
    for name, text in wanted.items():
        p = d / name
        if not p.exists() or p.read_text() != text:
            p.write_text(text)
        p.chmod(0o755)
    if d.is_dir():
        for p in d.glob("*.sh"):
            if p.name not in wanted:
                p.unlink()


# -- save sync ----------------------------------------------------------------

def prefix_root(g: config.GameEntry) -> str:
    """The game's Wine prefix root (the ``pfx`` dir) as the session sees it;
    "" for native. umu without ``prefix`` uses umu-run's own default."""
    if g.kind == "proton":
        return (f"{CONTAINER_HOME}/{STEAM_DIR}/steamapps/compatdata/"
                f"{shortcut_appid(g)}/pfx")
    if g.kind == "umu":
        if g.prefix.strip():
            return expand(g.prefix.strip())
        return f"{CONTAINER_HOME}/Games/umu/{g.env.get('GAMEID') or 'umu-default'}"
    return ""


def _wine_user_path(path: str) -> tuple[str, str] | None:
    """``(prefix root, rest)`` for a path below ``drive_c/users/<name>``."""
    parts = PurePosixPath(path).parts
    for i in range(len(parts) - 2):
        if parts[i] == "drive_c" and parts[i + 1] == "users":
            return str(PurePosixPath(*parts[:i])), "/".join(parts[i + 3:])
    return None


def default_sandbox_path(g: config.GameEntry, host: str) -> str:
    """The session path a host save folder maps to when none is given.

    Inside a Wine prefix (proton, umu): the same folder of the game's own
    prefix, user ``steamuser``. Inside one of the game's folders (target,
    workdir, own mounts): the same path, the game sees that folder there.
    Below the host home: the same place below the sandbox home. Anything
    else keeps its path.
    """
    p = os.path.normpath(expand(host.strip()))
    inside = _wine_user_path(p)
    if inside and g.kind in ("proton", "umu"):
        rest = inside[1]
        return f"{PREFIX_TOKEN}/drive_c/users/steamuser" + (f"/{rest}" if rest else "")
    path = Path(p)
    try:
        rows = game_mount_rows(g)
    except ValueError:
        rows = []
    if any(path.is_relative_to(r.path) for r in rows if r.origin != "prefix"):
        return p
    for home in (host_home(), Path.home()):
        if path.is_absolute() and path.is_relative_to(home):
            rel = path.relative_to(home).as_posix()
            return "${SANDBOX_HOME}" + ("" if rel == "." else f"/{rel}")
    return p


def sandbox_save_path(g: config.GameEntry, pair: config.SavePair) -> str:
    """The pair's session path, placeholders and ``${PREFIX}`` resolved."""
    raw = pair.sandbox.strip() or default_sandbox_path(g, pair.host)
    return os.path.normpath(expand(raw.replace(PREFIX_TOKEN, prefix_root(g))))


def staging_path(g: config.GameEntry, index: int) -> str:
    """Where pair ``index``'s host folder is mounted in the session."""
    return f"{STAGING_ROOT}/{g.id}/{index}"


@dataclass
class SaveCandidate:
    """A folder of a Wine prefix that may hold a game's saves."""

    path: Path
    rel: str  # relative to drive_c/users/<name>
    files: int
    size: int
    newest: float


_SAVE_BASES = ("Documents", "Documents/My Games", "Saved Games",
               "AppData/Roaming", "AppData/Local", "AppData/LocalLow")
# Windows and Wine defaults, caches; "my games" is a base of its own.
_NOT_SAVES = {"microsoft", "temp", "dxvk", "nvidia", "nvidia corporation",
              "d3dscache", "shadercache", "shader cache", "vkd3d-proton",
              "mesa_shader_cache", "my games", "my music", "my pictures",
              "my videos"}


def _tree_stats(root: Path) -> tuple[int, int, float]:
    """``(files, bytes, newest mtime)`` of the regular files below ``root``;
    symlinks are not followed."""
    files = size = 0
    newest = 0.0
    for dirpath, _dirs, names in os.walk(root):
        for name in names:
            try:
                st = os.lstat(os.path.join(dirpath, name))
            except OSError:
                continue
            if stat.S_ISREG(st.st_mode):
                files += 1
                size += st.st_size
                newest = max(newest, st.st_mtime)
    return files, size, newest


def prefix_save_candidates(pfx: Path) -> list[SaveCandidate]:
    """Folders below the user folders of prefix ``pfx`` that hold files,
    newest first, Windows defaults and caches left out.

    Symlinks are skipped: Wine links ``Documents`` and others to the host
    user's folders, which hold no save of this prefix's game.
    """
    out: list[SaveCandidate] = []
    try:
        users = sorted(d for d in (pfx / "drive_c/users").iterdir()
                       if d.is_dir() and not d.is_symlink())
    except OSError:
        return out
    for user in users:
        for base in _SAVE_BASES:
            parts = base.split("/")
            b = user.joinpath(*parts)
            if (any(user.joinpath(*parts[:i + 1]).is_symlink()
                    for i in range(len(parts))) or not b.is_dir()):
                continue
            try:
                dirs = sorted(b.iterdir())
            except OSError:
                continue
            for d in dirs:
                name = d.name.lower()
                if (d.is_symlink() or not d.is_dir() or name in _NOT_SAVES
                        or name.startswith("wine")):
                    continue
                files, size, newest = _tree_stats(d)
                if files:
                    out.append(SaveCandidate(d, d.relative_to(user).as_posix(),
                                             files, size, newest))
    out.sort(key=lambda c: c.newest, reverse=True)
    return out


def _overlaps(a: Path, b: Path) -> bool:
    return a.is_relative_to(b) or b.is_relative_to(a)


# Folders of the sandbox home a pair must neither hold nor lie in: Steam's
# data (logged-in credentials) and podstage's engine copy and launchers.
_SANDBOX_OWN = (STEAM_DIR, ".steam", ".local/share/podstage")


def _session_path_problem(p: Path) -> str:
    """Why ``p`` cannot be a pair's session side, "" when it can.

    The engine hashes and mirrors the whole folder: the sandbox home, or a
    folder at or above Steam's data, would copy the logged-in Steam to the
    host; Steam's tree is Steam's, podstage's sandbox folder and the
    staging and vault folders are the engine's. A Proton prefix below
    ``compatdata/<appid>/pfx`` is allowed. Lexical only: a symlink inside
    the folder is skipped by the engine, not followed.
    """
    home = Path(CONTAINER_HOME)
    if home.is_relative_to(p):
        return "holds the whole sandbox home"
    steam = home / STEAM_DIR
    if p.is_relative_to(steam):
        parts = p.relative_to(steam).parts
        if not (len(parts) > 4 and parts[:2] == ("steamapps", "compatdata")
                and parts[3] == "pfx"):
            return "lies in the sandbox Steam (only below a Proton prefix)"
    else:
        for own in _SANDBOX_OWN:
            if _overlaps(p, home / own):
                return f"overlaps the sandbox's {own}"
    if p.is_relative_to(STAGING_ROOT):
        return f"lies in the save sync staging folder {STAGING_ROOT}"
    if _overlaps(p, config.SAVES_ROOT):
        return f"overlaps the save sync vaults ({config.SAVES_ROOT})"
    if is_system_path(p) and not p.is_relative_to(home):
        return "is a system path"
    return ""


def save_problems(g: config.GameEntry,
                  extra_mounts: list[str] | tuple[str, ...] = ()) -> list[str]:
    """Why ``g``'s save pairs cannot be synced, one line per broken pair.

    A pair whose session path lies in a folder the session shares live with
    the host (the game's or the profile's ``:rw`` mounts, a umu ``prefix``
    on the host) is rejected: the game would write the host folder directly
    and the sync would act on a moving target. ``extra_mounts`` are the
    profile's own entries.
    """
    if not g.saves:
        return []
    try:
        shared = [r.path for r in game_mount_rows(g) if r.writable]
    except ValueError:
        shared = []
    for entry in extra_mounts:
        try:
            p, writable = config.parse_extra_mount(expand(entry))
        except ValueError:
            continue
        if writable:
            shared.append(p)
    out: list[str] = []
    for i, pair in enumerate(g.saves):
        tag = f"game {g.id!r}, save folder {i + 1}"
        host = os.path.normpath(expand(pair.host.strip())) if pair.host.strip() else ""
        if not host.startswith("/"):
            out.append(f"{tag}: the host folder must be an absolute path "
                       f"(got {pair.host!r})")
            continue
        if ":" in host:
            out.append(f"{tag}: ':' is not allowed in a save folder ({host})")
            continue
        if is_system_path(Path(host)):
            out.append(f"{tag}: {host} is a system path")
            continue
        if any(home.is_relative_to(host) for home in (host_home(), Path.home())):
            out.append(f"{tag}: {host} holds the whole host home")
            continue
        if _overlaps(Path(host), config.SAVES_ROOT):
            out.append(f"{tag}: {host} overlaps the save sync vaults "
                       f"({config.SAVES_ROOT})")
            continue
        if PREFIX_TOKEN in pair.sandbox and g.kind == "native":
            out.append(f"{tag}: {PREFIX_TOKEN} needs a Wine prefix, the game "
                       "is native")
            continue
        sandbox = sandbox_save_path(g, pair)
        if not sandbox.startswith("/"):
            out.append(f"{tag}: the session path must be an absolute path "
                       f"(got {pair.sandbox!r})")
            continue
        if ":" in sandbox:
            out.append(f"{tag}: ':' is not allowed in a save folder ({sandbox})")
            continue
        reason = _session_path_problem(Path(sandbox))
        if reason:
            out.append(f"{tag}: {sandbox} {reason}")
            continue
        for p in shared:
            if Path(sandbox).is_relative_to(p):
                out.append(f"{tag}: {sandbox} lies in {p}, which the session "
                           "shares live with the host; drop that share, save "
                           "sync replaces it")
                break
    return out


def host_save_path(pair: config.SavePair) -> Path:
    """The pair's host folder, placeholders resolved."""
    return Path(os.path.normpath(expand(pair.host.strip())))


def missing_host_folder(host: Path, synced: bool) -> tuple[str, str]:
    """``(verdict, reason)`` for a host save folder that is not a folder.

    ``create``: safe to create at session start. ``pending``: inside a Wine
    prefix without ``drive_c``, a tree created ahead of Wine leaves a half
    prefix; the pair waits. ``problem``: not a folder; missing although
    it synced before (the folder is on an unmounted drive or was moved, and
    an empty one would read as "host changed" and be mirrored over the
    sandbox saves); or its nearest existing parent is no folder or not
    writable. Session start leaves every non-``create`` pair out.
    """
    if host.exists():
        return "problem", "is not a folder"
    if synced:
        return "problem", ("is missing; it synced before, so it is not "
                           "recreated empty (unmounted drive or moved folder?)")
    inside = _wine_user_path(str(host))
    if inside is not None and not (Path(inside[0]) / "drive_c").is_dir():
        return "pending", "lies in a Wine prefix that is not set up yet (no drive_c)"
    base = host.parent
    while not base.exists() and base != base.parent:
        base = base.parent
    if not base.is_dir():
        return "problem", f"cannot be created: {base} is not a folder"
    if not os.access(base, os.W_OK | os.X_OK):
        return "problem", f"cannot be created: {base} is not writable"
    return "create", ""


def _make_host_folder(host: Path, synced: bool) -> str:
    """Create a missing host save folder when that is safe
    (:func:`missing_host_folder`); "" on success, else why the pair waits."""
    verdict, reason = missing_host_folder(host, synced)
    if verdict != "create":
        return reason
    try:
        host.mkdir(parents=True, exist_ok=True)
    except OSError as e:
        return f"cannot be created ({e.strerror})"
    return ""


def pair_synced(sandbox: str, g: config.GameEntry, index: int) -> bool:
    """Pair ``index`` of ``g`` has an agreed state for its current folders."""
    pair = g.saves[index]
    return savesync.has_agreed(
        config.saves_vault(sandbox, g.id), index,
        savesync.pair_identity(str(host_save_path(pair)), sandbox_save_path(g, pair)))


def save_binds(sandbox: str, sc: config.SessionConfig,
               locked: set[str] | frozenset[str] = frozenset()
               ) -> tuple[list[tuple[Path, str]], list[str]]:
    """``(binds, pending)`` for the session's save pairs.

    ``binds``: ``(host folder, staging path)`` per pair, then the sandbox's
    vault root at its own path; creates a missing host folder when safe
    (:func:`_make_host_folder`). ``pending``: one message per pair left out.
    The engine finds a left-out pair's staging path missing and changes
    nothing on either side, the sandbox keeps its saves. ``locked``: ids of
    games whose ``host_lock`` matched at a forced start; their pairs are
    left out, so nothing in the session (hook, watcher, a pending
    resolution) can reach the host folder while the host game runs.
    """
    binds: list[tuple[Path, str]] = []
    pending: list[str] = []
    for g in sc.games:
        if g.saves and g.id in locked:
            pending.append(f"game {g.id!r} runs on the desktop (host lock): "
                           "save folders not synced in this session, the "
                           "sandbox keeps its saves")
            continue
        for i, pair in enumerate(g.saves):
            host = host_save_path(pair)
            reason = ""
            if not host.is_dir():
                reason = _make_host_folder(host, pair_synced(sandbox, g, i))
            if reason:
                pending.append(f"game {g.id!r}: save folder {host} {reason}; "
                               "not synced, the sandbox keeps its saves")
                continue
            # A host folder inside an overlay-mounted game folder is also
            # that overlay's lowerdir: changes to a lower under a mounted
            # overlay are undefined (stale caches). The session side is the
            # merged view, in-session writes copy up.
            binds.append((host, staging_path(g, i)))
    if any(g.saves for g in sc.games):
        root = config.SAVES_ROOT / sandbox
        root.mkdir(parents=True, exist_ok=True)
        binds.append((root, str(root)))
    return binds, pending


def _write_if_changed(path: Path, data: bytes) -> None:
    if path.exists() and path.read_bytes() == data:
        return
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".podstage-tmp")
    tmp.write_bytes(data)
    os.replace(tmp, path)


def write_save_plans(home: Path, sandbox: str,
                     games: list[config.GameEntry]) -> None:
    """Write ``pairs.json`` of every vault with pairs and copy the engine
    into the sandbox at ``home``.

    The copy keeps host and session on the same engine without an image
    rebuild. Vaults of games without ``saves`` stay as they are: they hold
    the snapshots.
    """
    with_saves = [g for g in games if g.saves]
    if not with_saves:
        return
    _write_if_changed(home / ENGINE_FILE, Path(savesync.__file__).read_bytes())
    for g in with_saves:
        # host_real names the pair (savesync identity); the engine works on
        # the staging path.
        pairs = [{"host": staging_path(g, i), "sandbox": sandbox_save_path(g, p),
                  "host_real": str(host_save_path(p))}
                 for i, p in enumerate(g.saves)]
        _write_if_changed(config.saves_vault(sandbox, g.id) / "pairs.json",
                          (json.dumps(pairs, indent=1) + "\n").encode())


# -- Steam user data ----------------------------------------------------------

_LOGIN_USER = re.compile(r'"(\d{17})"\s*\{([^{}]*)\}')


def active_userdata(home: Path) -> Path | None:
    """The sandbox's ``userdata/<account id>``: the most recent login, else
    the only account there. None before the first login."""
    steam = home / STEAM_DIR
    try:
        text = (steam / "config/loginusers.vdf").read_text(errors="replace")
    except OSError:
        text = ""
    users = _LOGIN_USER.findall(text)
    recent = [sid for sid, body in users
              if re.search(r'"MostRecent"\s*"1"', body)] or [sid for sid, _ in users]
    for sid in recent:
        d = steam / "userdata" / str(int(sid) & 0xFFFFFFFF)
        if d.is_dir():
            return d
    try:
        dirs = [d for d in (steam / "userdata").iterdir()
                if d.is_dir() and d.name.isdigit() and d.name != "0"]
    except OSError:
        return None
    return dirs[0] if len(dirs) == 1 else None


def _container_path(home: Path, p: Path) -> str:
    return f"{CONTAINER_HOME}/{p.relative_to(home)}"


def _is_ours(entry: dict) -> bool:
    tags = entry.get("tags")
    return isinstance(tags, dict) and TAG in tags.values()


def _shortcut(g: config.GameEntry, old: dict | None, icon: str) -> dict:
    """The shortcut record for ``g``, keeping Steam's own fields of ``old``."""
    entry = dict(old or {})
    entry.update({
        "appid": shortcut_appid(g),
        "appname": g.name,
        "Exe": shortcut_exe(g),
        "StartDir": f'"{workdir(g)}"',
        "icon": icon,
        "LaunchOptions": launch_options(g),
    })
    for key, default in (("ShortcutPath", ""), ("IsHidden", 0),
                         ("AllowDesktopConfig", 1), ("AllowOverlay", 1),
                         ("openvr", 0), ("Devkit", 0), ("DevkitGameID", ""),
                         ("DevkitOverrideAppID", 0), ("LastPlayTime", 0),
                         ("FlatpakAppID", ""), ("sortas", "")):
        entry.setdefault(key, default)
    entry["tags"] = {"0": TAG}
    return entry


def _art_files(grid: Path, appid: int) -> dict[str, list[Path]]:
    out: dict[str, list[Path]] = {}
    for slot, stem in _ART_STEM.items():
        name = stem.format(appid)
        out[slot] = [grid / f"{name}{ext}" for ext in ART_EXTS
                     if (grid / f"{name}{ext}").exists()]
    return out


def _sync_art(grid: Path, g: config.GameEntry | None, appid: int,
              problems: list[str]) -> str:
    """Bring the grid files of ``appid`` in line with ``g``'s art (None:
    remove them all). Returns the icon file's name, "" for none."""
    icon = ""
    current = _art_files(grid, appid)
    for slot, stem in _ART_STEM.items():
        src_s = (g.art.get(slot, "").strip() if g else "")
        wanted: Path | None = None
        if src_s:
            src = Path(expand(src_s))
            ext = src.suffix.lower()
            if ext not in ART_EXTS:
                problems.append(f"{g.id}: {slot} art must be png or jpg ({src})")
            elif not src.is_file():
                problems.append(f"{g.id}: {slot} art not found ({src})")
            else:
                wanted = grid / f"{stem.format(appid)}{ext}"
                if (not wanted.exists() or wanted.stat().st_size != src.stat().st_size
                        or wanted.read_bytes() != src.read_bytes()):
                    grid.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(src, wanted)
                if slot == "icon":
                    icon = wanted.name
        for p in current[slot]:
            if p != wanted:
                p.unlink()
    return icon


@dataclass
class SyncResult:
    """What :func:`sync` did; ``skipped`` names why nothing was written."""

    skipped: str = ""
    added: list[str] = field(default_factory=list)
    updated: list[str] = field(default_factory=list)
    removed: list[str] = field(default_factory=list)
    moved: list[str] = field(default_factory=list)
    problems: list[str] = field(default_factory=list)


def _move_prefixes(home: Path, games: list[config.GameEntry],
                   res: SyncResult) -> None:
    """Carry each proton game's ``compatdata`` to its current appid.

    The appid hashes start file and name, so a rename gives Steam a new,
    empty prefix and the saves in the old one go silently unused. The last
    appid per game id is kept in the sandbox; a changed one moves the old
    prefix unless the new id already has one (then both stay, reported).
    """
    state = home / APPIDS_FILE
    try:
        last = json.loads(state.read_text())
    except (OSError, ValueError):
        last = {}
    compat = home / STEAM_DIR / "steamapps/compatdata"
    now = {g.id: shortcut_appid(g) for g in games}
    for g in games:
        prev = last.get(g.id)
        if g.kind != "proton" or not isinstance(prev, int) or prev == now[g.id]:
            continue
        src, dst = compat / str(prev), compat / str(now[g.id])
        if not src.is_dir():
            continue
        if dst.exists():
            res.problems.append(f"{g.id}: prefix {src} kept, {dst} already exists")
            continue
        src.rename(dst)
        res.moved.append(g.name)
    if now != last:
        state.parent.mkdir(parents=True, exist_ok=True)
        state.write_text(json.dumps(now, indent=1, sort_keys=True) + "\n")


def sync(home: Path, games: list[config.GameEntry], *,
         sandbox: str = "") -> SyncResult:
    """Write ``games`` into the sandbox Steam at ``home``.

    Shortcuts without the ``podstage`` tag stay as they are, in their order;
    tagged ones are replaced by ``games``, which follow them. Art and compat
    mappings of a dropped shortcut go with it. Without a Steam login there is
    no user to write for: launchers are written, the rest is skipped.
    ``sandbox`` names the save vaults the hooks use (games with ``saves``).
    """
    res = SyncResult()
    write_launchers(home, games, sandbox=sandbox)
    user = active_userdata(home)
    if user is None:
        res.skipped = "no Steam login in the sandbox yet"
        return res
    path = user / "config/shortcuts.vdf"
    try:
        root = binvdf.loads(path.read_bytes()) if path.exists() else {}
    except ValueError as e:
        res.skipped = f"{path} is unreadable ({e}); left as it is"
        return res
    _move_prefixes(home, games, res)
    entries = list((root.get("shortcuts") or {}).values())
    foreign = [e for e in entries if not _is_ours(e)]
    old = {e.get("appid"): e for e in entries if _is_ours(e)}

    grid = user / "config/grid"
    new: dict[int, dict] = {}
    for g in games:
        appid = shortcut_appid(g)
        icon_name = _sync_art(grid, g, appid, res.problems)
        icon = _container_path(home, grid / icon_name) if icon_name else ""
        new[appid] = _shortcut(g, old.get(appid), icon)
        if appid not in old:
            res.added.append(g.name)
        elif new[appid] != old[appid]:
            res.updated.append(g.name)
    for appid, entry in old.items():
        if appid not in new:
            _sync_art(grid, None, appid, res.problems)
            res.removed.append(str(entry.get("appname", appid)))

    merged = foreign + list(new.values())
    out = binvdf.dumps({"shortcuts": {str(i): e for i, e in enumerate(merged)}})
    if not path.exists() or path.read_bytes() != out:
        path.parent.mkdir(parents=True, exist_ok=True)
        tmp = path.with_suffix(".vdf.podstage-tmp")
        tmp.write_bytes(out)
        os.replace(tmp, path)

    default = provisioner.default_compat_tool(home) or _DEFAULT_TOOL
    wanted = {str(shortcut_appid(g)): (g.compat_tool.strip() or default)
              for g in games if g.kind == "proton"}
    drop = {str(a) for a in set(old) | set(new)} - set(wanted)
    provisioner.set_compat_mappings(home, wanted, drop)
    usable = provisioner.usable_compat_tools(home)
    for g in games:
        tool = wanted.get(str(shortcut_appid(g)), "")
        if tool and not provisioner.compat_tool_usable(tool, usable):
            res.problems.append(f"{g.id}: compat tool {tool!r} is not in the "
                                "sandbox, Steam falls back to running the exe")
    return res


# -- host lock ----------------------------------------------------------------

@dataclass
class LockHit:
    game: config.GameEntry
    pid: int
    cmdline: str


def _ppid(proc: Path, pid: int) -> int:
    """Parent of ``pid`` (field 4 of its stat), 0 if unreadable. Parsed
    after the last ')': the command name may hold spaces and parens."""
    try:
        text = (proc / str(pid) / "stat").read_text()
        return int(text[text.rindex(")") + 1:].split()[1])
    except (OSError, ValueError, IndexError):
        return 0


def _pid_ns(proc: Path, pid: int | str) -> str:
    try:
        return os.readlink(proc / str(pid) / "ns" / "pid")
    except OSError:
        return ""


class _SessionTree:
    """Membership in the session container, by its init's host pid.

    A process belongs when the init is among its ancestors (the game and
    its pressure-vessel, which runs in a nested pid namespace) or when it
    shares the init's pid namespace (``podman exec``, a child of conmon).
    A pid-namespace test alone cannot tell: a desktop game under
    pressure-vessel has its own namespace too. Orphans in the container
    are reparented inside it (its init or Steam's subreaper), never out.
    """

    def __init__(self, proc: Path, root: int):
        self.proc = proc
        self.root = root
        self.ns = _pid_ns(proc, root) if root > 0 else ""
        if self.ns == _pid_ns(proc, "self"):
            self.ns = ""  # a container in the host's pid namespace

    def __contains__(self, pid: int) -> bool:
        if self.root <= 0:
            return False
        if self.ns and _pid_ns(self.proc, pid) == self.ns:
            return True
        seen: set[int] = set()
        while pid > 1 and pid not in seen:
            if pid == self.root:
                return True
            seen.add(pid)
            pid = _ppid(self.proc, pid)
        return False


def host_lock_hits(games: list[config.GameEntry],
                   proc: Path = Path("/proc"),
                   session_pid: int | None = None) -> list[LockHit]:
    """Host processes matching a game's ``host_lock``, one per game.

    The host ``/proc`` also lists the running session's processes, with the
    same command lines as on the desktop (host paths keep their place):
    those are left out, or a game open in the sandbox would match its own
    lock and stop, sync and doctor would treat it as a desktop game.
    ``session_pid`` is the container init's host pid, 0 for none; None
    looks it up, only once a process matches. Only what runs now: a game
    started on the desktop after the session started goes unnoticed.
    """
    patterns = [(g, re.compile(g.host_lock)) for g in games if g.host_lock]
    if not patterns:
        return []
    hits: list[LockHit] = []
    found: set[str] = set()
    own = os.getpid()
    tree: _SessionTree | None = None
    for d in proc.iterdir():
        if not d.name.isdigit() or int(d.name) == own:
            continue
        try:
            raw = (d / "cmdline").read_bytes()
        except OSError:
            continue
        cmd = raw.replace(b"\0", b" ").decode(errors="replace").strip()
        if not cmd:
            continue
        for g, rx in patterns:
            if g.id in found or not rx.search(cmd):
                continue
            if tree is None:
                if session_pid is None:
                    from . import runtime  # runtime imports this module
                    session_pid = runtime.container_pid()
                tree = _SessionTree(proc, session_pid)
            if int(d.name) in tree:
                break
            found.add(g.id)
            hits.append(LockHit(g, int(d.name), cmd))
    return hits


def target_missing(g: config.GameEntry) -> bool:
    """The target is a host path that does not exist (inside the sandbox
    or the session's own system there is nothing to check)."""
    p = Path(target(g))
    if not p.is_absolute() or is_system_path(p):
        return False
    return not p.exists()


def entry_status(g: config.GameEntry, logged_in: bool) -> str:
    """One of "path_missing", "needs_login", "autostart", "ready"."""
    if target_missing(g):
        return "path_missing"
    if not logged_in:
        return "needs_login"
    return "autostart" if g.autostart else "ready"


def autostart_app(cfg: config.SessionConfig) -> str:
    """``PS_APP`` for the profile's autostart game, "" without one."""
    g = next((g for g in cfg.games if g.autostart), None)
    return str(game_id64(g)) if g else ""
