#!/usr/bin/env python3
"""Reference recorder: runs the frozen Python tree of 0.10 (commit
f3d965a) on synthetic fixtures and writes what it computes to
``tests/golden/<area>/<case>/``. The Rust port tests against these files.

    record.py --ref-tree PATH --out tests/golden [--area NAME ...]
    record.py --ref-tree PATH --self-check
    record.py --ref-tree PATH --verify [--out tests/golden]

The reference is imported from ``PATH/src`` (``PATH/src`` first on
``sys.path``) and refused unless ``src``, ``host``, ``assets``,
``pyproject.toml`` and the folders of ``containers`` at f3d965a (what it
imports and reads) equal f3d965a. Before the
import HOME, the XDG folders, the user name, PATH and TZ point at a
temporary fixture root; after it every path global of the reference is
pointed there too (``Env.paths``), every process spawn raises, and the
wall clock reads :data:`fixtures.EPOCH`. Nothing outside the fixture root
and the output folder is read or written, apart from the reference
sources. ``MANIFEST`` lists the sha256 of every recorded file
(``xtask golden`` checks it). ``--self-check`` records twice into two
folders under different hash seeds and compares them byte for byte;
``--verify`` records once and compares with the committed folder.
"""

from __future__ import annotations

import argparse
import datetime as _dt
import filecmp
import getpass
import hashlib
import importlib
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import fixtures  # noqa: E402
from fixtures import EPOCH, FIX, Root  # noqa: E402

REF = "f3d965a"
AREAS = ("overlay_keys", "appids", "slugs", "vdf_splice", "shortcuts", "data_files",
         "saves", "game_mounts", "manifest", "mount_rows", "provision", "seccomp",
         "udev", "firewall")
# area -> module that records it (tools/golden/area_<group>.py)
_AREA_MODULE = {
    "overlay_keys": "area_pure", "appids": "area_pure", "slugs": "area_pure",
    "seccomp": "area_pure", "udev": "area_pure", "mount_rows": "area_pure",
    "vdf_splice": "area_steam", "shortcuts": "area_steam", "provision": "area_steam",
    "game_mounts": "area_games", "manifest": "area_games",
    "saves": "area_saves", "data_files": "area_data", "firewall": "area_doctor",
}


# What the reference imports or reads below the ref tree (resources.ROOT);
# below containers/ only the folders the reference has (others are new).
_REF_PATHS = ("src", "host", "assets", "pyproject.toml")


def _check_ref(ref: Path) -> str:
    """The full hash of REF; exits unless the ref tree's :data:`_REF_PATHS`
    equal it."""
    def git(*args: str) -> subprocess.CompletedProcess:
        return subprocess.run(["git", "-C", str(ref), *args], capture_output=True,
                              text=True, check=False)
    full = git("rev-parse", "--verify", f"{REF}^{{commit}}")
    if full.returncode != 0:
        sys.exit(f"record: {ref} has no commit {REF}")
    paths = [*_REF_PATHS, *git("ls-tree", "--name-only", REF, "containers/").stdout.split()]
    if git("diff", "--quiet", REF, "--", *paths).returncode != 0:
        sys.exit(f"record: {ref} differs from {REF} in {' '.join(paths)}; "
                 "the reference is frozen")
    if git("status", "--porcelain", "--ignored", "--", *paths).stdout.strip():
        sys.exit(f"record: {ref} has untracked, ignored or changed files in "
                 f"{' '.join(paths)}")
    return full.stdout.strip()


class Env:
    """The imported reference, its redirected globals and the fixture root."""

    def __init__(self, root: Root, ref: Path) -> None:
        self.root, self.ref = root, ref
        self.patches = fixtures.Patches()
        names = ["config", "core.binvdf", "core.gamepaths", "core.gamesaves",
                 "core.sessionfiles", "core.steamsync", "core.provisioner",
                 "core.protonpin", "core.prefixlock", "core.savesync", "core.runtime",
                 "core.udev", "core.doctor", "core.locks", "core.steam", "core.desktop",
                 "core.hostlock", "core.prefixmove", "core.gamerun", "core.fsutil",
                 "core.backends", "core.games"]
        self.m = {n.split(".")[-1]: importlib.import_module(f"podstage.{n}") for n in names}

    def patch(self, obj: object, name: str, value: object) -> None:
        """Replace ``obj.name`` until the end of the area."""
        self.patches.set(obj, name, value)

    def fix(self, fix: str) -> Path:
        """The on-disk path of a ``/fix`` spelling."""
        return self.root.real(fix)

    def paths(self, real: bool) -> None:
        """Point every path global at the fixture: on disk (``real``) or in
        the ``/fix`` spelling only (never opened). Called before each case."""
        def p(fix: str) -> Path:
            return self.root.real(fix) if real else Path(fix)
        c, rt, ud, dr = self.m["config"], self.m["runtime"], self.m["udev"], self.m["doctor"]
        data = p(f"{FIX}/data")
        c.DATA_DIR = data
        c.CONFIG_DIR = p(f"{FIX}/config")
        c.CONFIG_FILE = p(f"{FIX}/config/config.toml")
        c.SAVES_ROOT = data / "saves"
        c.GAMES_DIR = data / "games"
        c.LOCKS_DIR = data / "locks"
        c.OWN_ROOT = data / "own"
        c.ART_DIR = data / "art"
        c.SESSIONS_HOME_ROOT = p(f"{FIX}/sessions")
        c.RUNTIME_SHARE_DIR = p(f"{FIX}/run/podstage")
        c.WEB_CREDENTIALS_FILE = data / "runtime" / "web_credentials.json"
        rt.STATE_FILE = data / "runtime" / "state.json"
        rt.HOME_ROOT = data / "runtime" / "home-root"
        rt.SECCOMP_PROFILE = data / "runtime" / "seccomp-kcmp.json"
        rt.CDI_SPEC_DIR = data / "runtime" / "cdi"
        rt.NTSYNC_DEV = p(f"{FIX}/dev/ntsync")
        rt._NV32_GLOBS = [f"{p(FIX)}/{d}/{name}"
                          for d in ("usr/lib32", "usr/lib/i386-linux-gnu", "usr/lib")
                          for name in rt._NV32_LIB_NAMES]
        rt._GLXSERVER_CANDIDATES = [
            p(f"{FIX}/usr/lib64/xorg/modules/extensions/libglxserver_nvidia.so"),
            p(f"{FIX}/usr/lib/xorg/modules/extensions/libglxserver_nvidia.so")]
        rt._NV_WINE_DIRS = (p(f"{FIX}/usr/lib64/nvidia/wine"), p(f"{FIX}/usr/lib/nvidia/wine"))
        ud.STAGING_DIR = data / "setup"
        dr.UFW_FIX_STATE = data / "ufw-fix.json"
        dr.UFW_CONF = p(f"{FIX}/etc/ufw/ufw.conf")
        dr.UFW_USER_RULES = p(f"{FIX}/etc/ufw/user.rules")
        dr.UFW_PATH_DIRS = (str(p(f"{FIX}/sbin")),)
        self.m["locks"].SESSION_LOCK = data / "runtime" / "session.lock"
        self.m["locks"].JOBS_LOCK = data / "runtime" / "jobs.lock"
        self.m["locks"].SESSION_WAIT = 0.05
        st = self.m["steam"]
        home = p(f"{FIX}/home/player1")
        st.HOME = home
        st._STEAM_ROOT_CANDIDATES = [home / ".steam/steam", home / ".local/share/Steam",
                                     home / ".steam/root"]
        os.environ["HOME"] = str(home)

    def reset(self, real: bool = True) -> None:
        """An empty fixture root with the host home, globals as :meth:`paths`."""
        self.root.clear()
        self.root.mkdir(f"{FIX}/home/player1")
        self.root.mkdir(f"{FIX}/bin")
        self.paths(real)


def _block_spawns() -> None:
    real = subprocess.Popen.__init__

    def refused(self, args, *a, **kw):
        if any(ok(args) for ok in fixtures.ALLOW_SPAWN):
            return real(self, args, *a, **kw)
        raise FileNotFoundError(2, f"process spawn blocked by the recorder: {args!r}")
    subprocess.Popen.__init__ = refused     # type: ignore[method-assign]
    os.system = lambda cmd: (_ for _ in ()).throw(OSError("spawn blocked"))  # type: ignore


def _fix_clock() -> None:
    """Wall-clock reads return :data:`EPOCH`; monotonic time and sleeps stay
    real (lock waits poll against them)."""
    real_gmtime, real_localtime, real_strftime = time.gmtime, time.localtime, time.strftime
    time.time = lambda: float(EPOCH)                       # type: ignore[assignment]
    time.time_ns = lambda: EPOCH * 10**9                   # type: ignore[assignment]
    time.gmtime = lambda secs=None: real_gmtime(EPOCH if secs is None else secs)  # type: ignore
    time.localtime = lambda secs=None: real_localtime(EPOCH if secs is None else secs)  # type: ignore
    time.strftime = lambda fmt, t=None: real_strftime(fmt, time.localtime() if t is None else t)  # type: ignore
    real = _dt.datetime

    class FixedDatetime(real):
        @classmethod
        def now(cls, tz=None):
            return real.fromtimestamp(EPOCH, tz)

        @classmethod
        def utcnow(cls):
            return real.fromtimestamp(EPOCH, _dt.UTC).replace(tzinfo=None)

        @classmethod
        def today(cls):
            return real.fromtimestamp(EPOCH)

    _dt.datetime = FixedDatetime                           # type: ignore[misc]
    for name, mod in list(sys.modules.items()):
        if name.startswith("podstage") and getattr(mod, "datetime", None) is real:
            mod.datetime = FixedDatetime


def _private_words(ref: Path) -> tuple[list[str], list[re.Pattern]]:
    home = os.path.expanduser("~")
    words = [getpass.getuser(), home, os.path.realpath(home), socket.gethostname(),
             "/var/home", "/tmp/", str(ref)]
    now = _dt.datetime.now()
    return words, [re.compile(rf"{now:%Y}-{now:%m}|{now:%Y}{now:%m}\d\dT"),
                   re.compile("(?i)sunshine|moonshine")]


def record(ref: Path, out: Path, areas: list[str]) -> None:
    full = _check_ref(ref)
    words, patterns = _private_words(ref)
    base = Path(tempfile.mkdtemp(prefix="golden-"))
    root = Root(base / "root")
    words.append(str(root.path))
    home = root.mkdir(f"{FIX}/home/player1")
    env_keep = {"LANG": "C.UTF-8", "LC_ALL": "C.UTF-8", "PYTHONDONTWRITEBYTECODE": "1"}
    os.environ.clear()
    os.environ.update(env_keep)
    os.environ.update({
        "HOME": str(home), "USER": "player1", "LOGNAME": "player1", "TZ": "UTC",
        "PATH": str(root.mkdir(f"{FIX}/bin")),
        "XDG_CONFIG_HOME": str(home / ".config"), "XDG_DATA_HOME": str(home / ".local/share"),
        "XDG_RUNTIME_DIR": str(root.mkdir(f"{FIX}/run"))})
    time.tzset()
    os.umask(0o022)
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(ref / "src"))
    env = Env(root, ref)
    _block_spawns()
    _fix_clock()
    out.mkdir(parents=True, exist_ok=True)
    environ = dict(os.environ)
    try:
        for area in areas:
            mod = importlib.import_module(_AREA_MODULE[area])
            try:
                cases = getattr(mod, f"record_{area}")(env)
            finally:
                # The next area sees the reference as imported.
                env.patches.restore()
                os.environ.clear()
                os.environ.update(environ)
            for case in cases:
                case.write(out, root)
            print(f"{area}: {len(cases)} cases")
    finally:
        shutil.rmtree(base, ignore_errors=True)
    (out / "SOURCE").write_text(full + "\n")
    _write_manifest(out)
    problems = fixtures.privacy_problems(out, words, patterns)
    if problems:
        sys.exit("record: private or unstable text in the output:\n  " + "\n  ".join(problems))


# Files below tests/golden that MANIFEST does not list.
_UNLISTED = ("README.md", "MANIFEST")


def _write_manifest(out: Path) -> None:
    """``MANIFEST``: ``<sha256>  <path>`` for every file below ``out``
    except :data:`_UNLISTED`, sorted by the path's bytes."""
    rows = []
    for p in out.rglob("*"):
        rel = p.relative_to(out).as_posix()
        if p.is_file() and rel not in _UNLISTED:
            rows.append((rel.encode(), f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {rel}"))
    (out / "MANIFEST").write_text("".join(line + "\n" for _key, line in sorted(rows)))


def _same_trees(a: Path, b: Path, skip: tuple[str, ...] = ()) -> list[str]:
    """Differences between two folders; ``skip``: names left out at the top."""
    diffs: list[str] = []
    cmp = filecmp.dircmp(a, b, ignore=list(skip), hide=[])
    diffs += [f"only in {a}: {x}" for x in cmp.left_only]
    diffs += [f"only in {b}: {x}" for x in cmp.right_only]
    diffs += [f"not comparable: {a / x}" for x in cmp.common_funny + cmp.funny_files]
    for name in cmp.common_files:
        if (a / name).read_bytes() != (b / name).read_bytes():
            diffs.append(f"differs: {a / name}")
    for name in cmp.common_dirs:
        diffs += _same_trees(a / name, b / name)
    return diffs


def _run_recorder(ref: Path, out: Path, areas: list[str], seed: str) -> None:
    """One recording in a fresh process (record() changes the process)."""
    cmd = [sys.executable, str(Path(__file__).resolve()), "--ref-tree", str(ref),
           "--out", str(out)] + [x for a in areas for x in ("--area", a)]
    env = {**os.environ, "PYTHONHASHSEED": seed, "PYTHONDONTWRITEBYTECODE": "1"}
    if subprocess.run(cmd, check=False, env=env, stdout=subprocess.DEVNULL).returncode != 0:
        sys.exit(f"recording into {out} failed")


def self_check(ref: Path, areas: list[str]) -> None:
    runs = Path(tempfile.mkdtemp(prefix="golden-check-"))
    for n, seed in (("a", "1"), ("b", "2")):
        # Another hash seed per run: an output that follows set order differs.
        _run_recorder(ref, runs / n, areas, seed)
    diffs = _same_trees(runs / "a", runs / "b")
    if diffs:
        sys.exit(f"self-check: the two runs in {runs} differ:\n  " + "\n  ".join(diffs))
    shutil.rmtree(runs)
    print("self-check: two runs byte-equal")


def verify(ref: Path, committed: Path) -> None:
    """Record every area afresh and compare with ``committed`` (all files,
    MANIFEST included; README.md is not recorded)."""
    run = Path(tempfile.mkdtemp(prefix="golden-verify-"))
    _run_recorder(ref, run / "out", list(AREAS), "3")
    diffs = _same_trees(run / "out", committed, skip=("README.md",))
    if diffs:
        print(f"verify: {committed} differs from a fresh recording ({run / 'out'}):",
              *diffs[:20], sep="\n  ")
        sys.exit(1)
    shutil.rmtree(run)
    files = sum(1 for p in committed.rglob("*") if p.is_file())
    print(f"verify: {committed} equals a fresh recording ({files} files)")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--ref-tree", type=Path, required=True)
    ap.add_argument("--out", type=Path)
    ap.add_argument("--area", action="append", choices=AREAS)
    ap.add_argument("--self-check", action="store_true")
    ap.add_argument("--verify", action="store_true")
    a = ap.parse_args()
    ref = Path(os.path.realpath(a.ref_tree))
    areas = a.area or list(AREAS)
    if a.self_check:
        self_check(ref, areas)
    elif a.verify:
        verify(ref, (a.out or Path("tests/golden")).resolve())
    elif a.out is None:
        ap.error("--out is required unless --self-check")
    else:
        out = a.out.resolve()
        if out.exists() and any(p.name != "README.md" for p in out.iterdir()):
            sys.exit(f"record: {out} holds recordings; remove them first (README.md stays)")
        record(ref, out, areas)


if __name__ == "__main__":
    main()
