"""Fixture roots, tree listings and the case writer of the reference
recorder (record.py).

Every path the reference code sees lies under one temporary root. The
recorded files spell that root ``/fix``; :class:`Root` converts between the
two spellings and :meth:`Case.write` rewrites every output byte. A path that
only reaches the code as a string (never opened) is handed over in the
``/fix`` spelling directly: a name hashed from it is then already the one
the output needs.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import stat
from pathlib import Path

FIX = "/fix"
# The clock every area runs on (record.py fixes it): 2001-02-03T04:05:06Z.
EPOCH = 981173106
# mtime of every fixture file unless a case sets another one.
MTIME_NS = (EPOCH - 86400) * 10**9

# Predicates on a spawn's argument list that let it through the recorder's
# block (area_data allows the copier's ``cp -a`` between fixture paths).
ALLOW_SPAWN: list = []

_UNSET = object()


class Patches:
    """Attributes an area replaces; :meth:`restore` puts every original back
    (record.py calls it after each area, so ``--area`` and a full run see
    the same reference)."""

    def __init__(self) -> None:
        self._saved: list[tuple[object, str, object]] = []

    def set(self, obj: object, name: str, value: object) -> None:
        self._saved.append((obj, name, getattr(obj, name, _UNSET)))
        setattr(obj, name, value)

    def restore(self) -> None:
        while self._saved:
            obj, name, old = self._saved.pop()
            if old is _UNSET:
                delattr(obj, name)
            else:
                setattr(obj, name, old)

# The two stream implementations of 0.10 never appear under tests/golden:
# a recorded text that names one carries a neutral stand-in instead.
_IMPLS = (("moonshine", "impl-b"), ("sunshine", "impl-a"))


def neutralise(data: bytes) -> tuple[bytes, bool]:
    """``data`` with every spelling of a stream implementation name
    replaced (lower, Title and UPPER case), and whether one was."""
    out = data
    for name, stand_in in _IMPLS:
        for a, b in ((name, stand_in), (name.title(), stand_in.title()),
                     (name.upper(), stand_in.upper())):
            out = out.replace(a.encode(), b.encode())
    return out, out != data


def dump_json(obj: object) -> bytes:
    """The one JSON form of recorded values: indent 2, keys sorted, UTF-8."""
    return (json.dumps(obj, indent=2, sort_keys=True, ensure_ascii=False) + "\n").encode()


class Root:
    """A temporary fixture root that the output spells ``/fix``."""

    def __init__(self, path: Path) -> None:
        path.mkdir(parents=True, exist_ok=True)
        self.path = Path(os.path.realpath(path))
        if FIX in str(self.path) or os.path.lexists(FIX):
            # Texts are respelled by plain replacement in both directions.
            raise ValueError(f"fixture root {self.path} or {FIX} itself is unusable")

    def real(self, fix: str) -> Path:
        """The on-disk path of ``/fix/...`` spelling ``fix``."""
        if fix != FIX and not fix.startswith(FIX + "/"):
            raise ValueError(f"not a fixture path: {fix}")
        return self.path / fix[len(FIX) + 1:] if fix != FIX else self.path

    def with_real_art(self, game: dict) -> dict:
        """``game`` (a GameEntry dict) with its ``art`` paths on disk: the
        code only opens them, no name is derived from them."""
        art = {k: str(self.real(v)) if v.startswith(FIX + "/") else v
               for k, v in game.get("art", {}).items()}
        return {**game, "art": art} if art else dict(game)

    def spell(self, path: Path | str) -> str:
        """The ``/fix`` spelling of an on-disk path below the root."""
        s = os.fspath(path)
        base = str(self.path)
        if s == base:
            return FIX
        if not s.startswith(base + "/"):
            raise ValueError(f"not below the fixture root: {s}")
        return FIX + s[len(base):]

    def mkdir(self, fix: str, mode: int = 0o755) -> Path:
        p = self.real(fix)
        p.mkdir(parents=True, exist_ok=True)
        p.chmod(mode)
        return p

    def write(self, fix: str, data: bytes | str, *, mtime_ns: int = MTIME_NS,
              mode: int = 0o644) -> Path:
        """A file with fixed content, mode and mtime. ``/fix`` inside a
        text written here is spelled on disk as the real root."""
        p = self.real(fix)
        p.parent.mkdir(parents=True, exist_ok=True)
        raw = data.encode() if isinstance(data, str) else data
        p.write_bytes(raw.replace(FIX.encode() + b"/", str(self.path).encode() + b"/"))
        p.chmod(mode)
        os.utime(p, ns=(mtime_ns, mtime_ns))
        return p

    def link(self, fix: str, target: str) -> Path:
        """A symlink; an absolute ``/fix`` target is spelled on disk."""
        p = self.real(fix)
        p.parent.mkdir(parents=True, exist_ok=True)
        if target.startswith(FIX + "/"):
            target = str(self.real(target))
        p.symlink_to(target)
        return p

    def clear(self) -> None:
        """Remove everything below the root (between cases)."""
        for child in self.path.iterdir():
            if child.is_dir() and not child.is_symlink():
                shutil.rmtree(child)
            else:
                child.unlink()


def _entries(root: Root, top: Path, *, mtimes: bool) -> list[tuple[dict, bytes | None]]:
    out: list[tuple[dict, bytes | None]] = []
    if not os.path.lexists(top):
        return out
    paths = [top]
    if top.is_dir() and not top.is_symlink():
        for dirpath, dirnames, filenames in os.walk(top):
            base = Path(dirpath)
            paths += [base / d for d in dirnames] + [base / f for f in filenames]
    for p in paths:
        st = os.lstat(p)
        entry: dict = {"path": root.spell(p)}
        data = None
        if stat.S_ISLNK(st.st_mode):
            target = os.readlink(p)
            if target.startswith(str(root.path) + "/") or target == str(root.path):
                target = root.spell(target)
            entry.update(type="link", target=target)
        elif stat.S_ISDIR(st.st_mode):
            entry.update(type="dir", mode=f"{stat.S_IMODE(st.st_mode):04o}")
        elif stat.S_ISREG(st.st_mode):
            data = p.read_bytes()
            entry.update(type="file", mode=f"{stat.S_IMODE(st.st_mode):04o}")
            if mtimes:
                entry["mtime_ns"] = st.st_mtime_ns
        else:
            raise ValueError(f"special file in a fixture: {p}")
        out.append((entry, data))
    return out


def _settle(top: Path) -> None:
    """Files a call wrote (state, logs, journals) carry the real clock's
    mtime: set it to :data:`EPOCH` before an input listing records it. No
    reference code reads the mtime of a file it wrote itself."""
    limit = EPOCH * 10**9
    for dirpath, _dirs, files in os.walk(top):
        for name in files:
            p = os.path.join(dirpath, name)
            if os.lstat(p).st_mtime_ns > limit:
                os.utime(p, ns=(limit, limit), follow_symlinks=False)


class Case:
    """One recorded call: ``case.toml``, ``input/`` and ``expected/``."""

    def __init__(self, area: str, name: str, function: str, inputs: str,
                 ids: list[str] | None = None, notes: list[str] | None = None) -> None:
        self.area, self.name, self.function, self.inputs = area, name, function, inputs
        self.ids = ids or []
        self.notes = list(notes or [])
        self.files: dict[str, bytes] = {}       # "input/x" or "expected/x" -> bytes
        self.rewrites: list[tuple[str, str]] = []   # applied after the root rewrite

    # -- values ----------------------------------------------------------
    def put(self, rel: str, data: bytes | str) -> None:
        self.files[rel] = data.encode() if isinstance(data, str) else data

    def put_json(self, rel: str, obj: object) -> None:
        self.put(rel, dump_json(obj))

    def rewrite(self, old: str, new: str) -> None:
        """Replace ``old`` by ``new`` in every output, after the root: a
        name hashed from a temporary path becomes the one hashed from its
        ``/fix`` spelling."""
        if old != new:
            self.rewrites.append((old, new))

    # -- trees -----------------------------------------------------------
    def put_tree(self, side: str, root: Root, tops: list[str], *, mtimes: bool,
                 settle: list[str] | None = None) -> None:
        """``<side>/tree.json`` (sorted listing of ``tops``, each a ``/fix``
        path) and every regular file's bytes under ``<side>/tree/``. With
        ``mtimes`` the files in ``settle`` (default: all of ``tops``) that
        carry the real clock's mtime get :data:`EPOCH` first."""
        rows: list[dict] = []
        if mtimes:
            for top in tops if settle is None else settle:
                _settle(root.real(top))
        for top in tops:
            for entry, data in _entries(root, root.real(top), mtimes=mtimes):
                rows.append(entry)
                if data is not None:
                    self.put(f"{side}/tree/{entry['path'][len(FIX) + 1:]}", data)
        rows.sort(key=lambda e: e["path"].encode())
        self.files[f"{side}/tree.json"] = rows   # type: ignore[assignment]

    # -- output ----------------------------------------------------------
    def _fix(self, data: bytes, root: Root) -> bytes:
        out = data.replace(str(root.path).encode(), FIX.encode())
        for old, new in self.rewrites:
            out = out.replace(old.encode(), new.encode())
        return out

    def write(self, out: Path, root: Root) -> list[str]:
        """Write the case below ``out/<area>/<case>``; returns the files."""
        base = out / self.area / self.name
        if base.exists():
            raise FileExistsError(f"case recorded twice: {self.area}/{self.name}")
        written: list[str] = []
        neutralised = False
        payload: dict[str, bytes] = {}
        for rel, data in self.files.items():
            if isinstance(data, list):     # a tree listing: sizes after the rewrite
                rows = []
                for orig in data:
                    e = {k: (self._fix(v.encode(), root).decode() if isinstance(v, str) else v)
                         for k, v in orig.items()}
                    if e["type"] == "file":
                        body = self.files[f"{rel[:-len('.json')]}/{orig['path'][len(FIX) + 1:]}"]
                        body, hit = neutralise(self._fix(body, root))
                        e["size"], e["sha256"] = len(body), hashlib.sha256(body).hexdigest()
                    rows.append(e)
                rows.sort(key=lambda e: e["path"].encode())
                data = dump_json(rows)
            fixed, hit = neutralise(self._fix(data, root))
            neutralised |= hit
            name = self._fix(rel.encode(), root).decode()
            if name in payload:
                raise ValueError(f"{self.area}/{self.name}: two outputs named {name}")
            payload[name] = fixed
        notes = self.notes + (["stream implementation names replaced by impl-a and impl-b"]
                              if neutralised else [])
        payload["case.toml"] = _case_toml(self, notes).encode()
        for side in ("input/", "expected/"):
            # git keeps no empty folder: each side needs a file.
            if not any(rel.startswith(side) for rel in payload):
                raise ValueError(f"{self.area}/{self.name}: nothing under {side}")
        for rel, data in sorted(payload.items()):
            p = base / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(data)
            written.append(str(p))
        return written


def _toml_str(s: str) -> str:
    return json.dumps(s, ensure_ascii=False)


def _case_toml(case: Case, notes: list[str]) -> str:
    lines = [f"area = {_toml_str(case.area)}",
             f"case = {_toml_str(case.name)}",
             f"function = {_toml_str(case.function)}",
             f"inputs = {_toml_str(case.inputs)}",
             "ids = [" + ", ".join(_toml_str(i) for i in case.ids) + "]"]
    if notes:
        lines.append("notes = [" + ", ".join(_toml_str(n) for n in notes) + "]")
    return "\n".join(lines) + "\n"


def privacy_problems(out: Path, forbidden: list[str], patterns: list[re.Pattern]) -> list[str]:
    """Files below ``out`` whose name or bytes hold a forbidden text."""
    found: list[str] = []
    for p in sorted(out.rglob("*")):
        if not p.is_file():
            continue
        body = p.read_bytes()
        name = str(p.relative_to(out))
        for word in forbidden:
            if word and (word.encode() in body or word in name):
                found.append(f"{name}: {word!r}")
        text = body.decode("utf-8", errors="replace")
        for pat in patterns:
            if pat.search(text) or pat.search(name):
                found.append(f"{name}: /{pat.pattern}/")
    return found
