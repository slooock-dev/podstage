"""Save sync for non-Steam games: host folder <-> sandbox folder.

Stdlib only and free of podstage imports: the same file runs on the host and,
copied into the sandbox, inside the session container (Python 3.11+).

Vault layout (one per sandbox and game):

    pairs.json    [{"host": "<staging path>", "sandbox": "<path in session>",
                    "host_real": "<host folder on the host>"}]
    state.json    per pair: last agreed manifest, status, conflict details,
                  ``identity`` [host_real, sandbox]; plus the ``running``
                  marker and ``pending_resolution``
    log.txt       one line per action
    snapshots/    <UTC timestamp>-<side>-<reason>/<pair index>/...
                  plus <pair index>.json, the pair identity at snapshot time
    lock          flock target serialising pre, post, resolve and restore

A side that cannot be read (missing host folder) is never treated as empty:
the pair is left untouched, because mirroring "nothing" would wipe the other
side without any sign of failure.
"""

from __future__ import annotations

import argparse
import contextlib
import fcntl
import hashlib
import json
import os
import shutil
import signal
import sys
import time
from collections.abc import Set as AbstractSet
from datetime import UTC, datetime, timedelta
from pathlib import Path

Manifest = dict[str, tuple[int, int, str]]

KEEP_SNAPSHOTS = 10
TMP_SUFFIX = ".podstage-tmp"
_TS_FORMAT = "%Y%m%dT%H%M%SZ"


def _snapshot_stamp(name: str) -> datetime | None:
    """Timestamp of a snapshot folder name, None for any other entry.

    Entries under ``snapshots/`` that podstage did not name (a copy renamed
    by hand, a note) are neither listed, pruned nor used for naming.
    """
    parts = name.split("-", 2)
    if len(parts) < 3 or parts[1] not in ("host", "sandbox"):
        return None
    try:
        return datetime.strptime(parts[0], _TS_FORMAT).replace(tzinfo=UTC)
    except ValueError:
        return None


def _snapshot_names(vault: Path) -> list[str]:
    snaps = vault / "snapshots"
    try:
        return [p.name for p in snaps.iterdir()
                if p.is_dir() and _snapshot_stamp(p.name) is not None]
    except OSError:
        return []


def _sha256(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def _walk(root: Path, skipped: list[str] | None = None):
    """Yield (relative path, absolute path) of regular files below root."""
    for dirpath, dirnames, filenames in os.walk(root):
        base = Path(dirpath)
        keep = []
        for d in dirnames:
            if (base / d).is_symlink():
                if skipped is not None:
                    skipped.append(str((base / d).relative_to(root)))
            else:
                keep.append(d)
        dirnames[:] = keep
        for name in filenames:
            p = base / name
            if name.endswith(TMP_SUFFIX):
                continue
            if p.is_symlink() or not p.is_file():
                if skipped is not None:
                    skipped.append(str(p.relative_to(root)))
                continue
            yield str(p.relative_to(root)), p


def _scan(
    root: Path, agreed: Manifest | None, skipped: list[str] | None
) -> Manifest | None:
    if not root.is_dir():
        return None
    out: Manifest = {}
    for rel, p in _walk(root, skipped):
        try:
            st = p.stat()
        except OSError:
            continue
        old = agreed.get(rel) if agreed else None
        if old and old[2] and old[0] == st.st_size and old[1] == st.st_mtime_ns:
            digest = old[2]
        else:
            try:
                digest = _sha256(p)
            except OSError:
                continue
        out[rel] = (st.st_size, st.st_mtime_ns, digest)
    return out


def scan(root: Path, agreed: Manifest | None = None) -> Manifest | None:
    """Manifest of regular files below root, None when root does not exist.

    The hash of an entry is reused from ``agreed`` while size and mtime_ns
    match, so an unchanged tree is not read.
    """
    return _scan(Path(root), agreed, None)


def same(a: Manifest | None, b: Manifest | None) -> bool:
    """Content equality: same paths, sizes and hashes (mtime ignored).

    An entry without a hash falls back to comparing mtime_ns.
    """
    a = a or {}
    b = b or {}
    if a.keys() != b.keys():
        return False
    for rel, (sa, ma, ha) in a.items():
        sb, mb, hb = b[rel]
        if sa != sb:
            return False
        if ha and hb:
            if ha != hb:
                return False
        elif ma != mb:
            return False
    return True


def _newest_mtime(m: Manifest | None) -> float | None:
    if not m:
        return None
    return max(v[1] for v in m.values()) / 1e9


# --- vault state -----------------------------------------------------------


def _atomic_write(path: Path, text: str) -> None:
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(text)
    os.replace(tmp, path)


def _load_raw_pairs(vault: Path) -> list[dict]:
    try:
        return json.loads((vault / "pairs.json").read_text())
    except (OSError, ValueError):
        return []


def _pair_count(vault: Path) -> int | None:
    """Number of pairs in pairs.json, None when it cannot be read."""
    try:
        return len(json.loads((vault / "pairs.json").read_text()))
    except (OSError, ValueError, TypeError):
        return None


def _current_entries(vault: Path, state: dict) -> dict:
    """State entries of the pairs in pairs.json.

    Entries at or beyond the pair count belong to removed pairs. They stay
    in state.json (re-adding the pair finds them), but an open conflict
    there must not hold the vault at "conflict" with no pair to resolve.
    """
    count = _pair_count(vault)
    entries = state["pairs"]
    if count is None:
        return entries
    return {k: v for k, v in entries.items() if k.isdigit() and int(k) < count}


def _load_pairs(vault: Path) -> list[tuple[Path, Path]]:
    return [(Path(p["host"]), Path(p["sandbox"])) for p in _load_raw_pairs(vault)]


def pair_identity(host_real: str, sandbox: str) -> list[str]:
    """What a pair index stands for: the real host folder and the session path."""
    return [host_real, sandbox]


def _identities(vault: Path) -> list[list[str]]:
    # host_real is absent in a pairs.json written by hand: the staging
    # path then stands in, it is unique per game and index.
    return [pair_identity(p.get("host_real", p["host"]), p["sandbox"])
            for p in _load_raw_pairs(vault)]


def has_agreed(vault: Path, idx: int, identity: list[str]) -> bool:
    """True when pair ``idx`` has an agreed state recorded for ``identity``."""
    e = _load_state(Path(vault))["pairs"].get(str(idx)) or {}
    recorded = e.get("identity")
    return e.get("manifest") is not None and recorded in (None, identity)


def _load_state(vault: Path) -> dict:
    try:
        state = json.loads((vault / "state.json").read_text())
    except (OSError, ValueError):
        state = {}
    state.setdefault("pairs", {})
    return state


def _save_state(vault: Path, state: dict) -> None:
    _atomic_write(vault / "state.json", json.dumps(state, indent=1, sort_keys=True))


def _manifest_in(entry: dict) -> Manifest | None:
    raw = entry.get("manifest")
    if raw is None:
        return None
    return {k: (v[0], v[1], v[2]) for k, v in raw.items()}


@contextlib.contextmanager
def _locked(vault: Path):
    vault.mkdir(parents=True, exist_ok=True)
    with open(vault / "lock", "a+") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        try:
            yield
        finally:
            fcntl.flock(f, fcntl.LOCK_UN)


class _Run:
    """One locked engine run: state, log lines and per-run snapshot names."""

    def __init__(self, vault: Path, phase: str):
        self.vault = vault
        self.phase = phase
        self.state = _load_state(vault)
        self.pairs = _load_pairs(vault)
        self.lines: list[str] = []
        self._names: dict[tuple[str, str], str] = {}
        self.idents = _identities(vault)
        self._check_identities()

    def _check_identities(self) -> None:
        """Forget the agreed state of an index that now names other folders.

        State is kept per index; an edited or reordered pair list would
        otherwise compare new folders against another pair's manifest and
        mirror over them. Without the agreed state the first-sync rule
        applies: copy into an empty side, conflict when both have content.
        An entry without a recorded identity adopts the current one.
        """
        for idx, ident in enumerate(self.idents):
            e = self.entry(idx)
            recorded = e.get("identity")
            if recorded is not None and recorded != ident:
                e.clear()
                self.log(f"pair {idx}: folders changed, synced as a new pair")
            e["identity"] = ident

    def log(self, msg: str) -> None:
        stamp = datetime.now(UTC).strftime("%Y-%m-%dT%H:%M:%SZ")
        self.lines.append(f"{stamp} {self.phase} {msg}")

    def entry(self, idx: int) -> dict:
        return self.state["pairs"].setdefault(str(idx), {})

    def snapshot(self, idx: int, side: str, reason: str, src: Path) -> str | None:
        """Copy src into snapshots/<name>/<idx>; None when src has nothing.

        ``<idx>.json`` records the pair identity: restore maps the copy back
        by it, an index alone names other folders after a pair is removed
        or reordered.
        """
        if not src.is_dir() or not any(True for _ in _walk(src)):
            return None
        key = (side, reason)
        name = self._names.get(key)
        if name is None:
            name = self._new_name(side, reason)
            self._names[key] = name
        dest = self.vault / "snapshots" / name / str(idx)
        shutil.copytree(src, dest, symlinks=True, dirs_exist_ok=True)
        if idx < len(self.idents):
            _atomic_write(dest.with_name(f"{idx}.json"),
                          json.dumps({"identity": self.idents[idx]}))
        return name

    def _new_name(self, side: str, reason: str) -> str:
        stamp = datetime.now(UTC).replace(microsecond=0)
        stamps = [s for n in _snapshot_names(self.vault)
                  if (s := _snapshot_stamp(n)) is not None]
        last = max(stamps, default=None)
        if last is not None and last >= stamp:
            stamp = last + timedelta(seconds=1)
        return f"{stamp.strftime(_TS_FORMAT)}-{side}-{reason}"

    def finish(self) -> list[str]:
        self.state["last_sync"] = time.time()
        _save_state(self.vault, self.state)
        _prune(self.vault, self.state)
        if self.lines:
            # a log that cannot be written must not fail the sync
            with contextlib.suppress(OSError), open(self.vault / "log.txt", "a") as f:
                f.write("\n".join(self.lines) + "\n")
        return self.lines


def _referenced(state: dict) -> set[str]:
    names: set[str] = set()
    for entry in state["pairs"].values():
        c = entry.get("conflict")
        if c:
            names.update(n for n in (c.get("host_snapshot"), c.get("sandbox_snapshot")) if n)
    return names


def _prune(vault: Path, state: dict) -> None:
    snaps = vault / "snapshots"
    held = _referenced(state)
    names = sorted(_snapshot_names(vault), reverse=True)
    free = [n for n in names if n not in held]
    for name in free[KEEP_SNAPSHOTS:]:
        shutil.rmtree(snaps / name, ignore_errors=True)


# --- mirror ----------------------------------------------------------------


def _mirror(src: Path, dst: Path, skipped: list[str] | None = None) -> None:
    """Make dst's regular files equal to src's: copy changed, delete extra.

    Targets whose parent resolves outside dst (a symlinked directory inside
    dst) are skipped and appended to ``skipped``: writing through the link
    would modify files that no snapshot covers.
    """
    dst.mkdir(parents=True, exist_ok=True)
    real_dst = os.path.realpath(dst)
    wanted: set[str] = set()
    for rel, p in _walk(src):
        wanted.add(rel)
        target = dst / rel
        real_parent = os.path.realpath(target.parent)
        if real_parent != real_dst and not real_parent.startswith(real_dst + os.sep):
            if skipped is not None:
                skipped.append(rel)
            continue
        st = p.stat()
        try:
            tst = target.stat()
            if (
                target.is_file()
                and not target.is_symlink()
                and tst.st_size == st.st_size
                and tst.st_mtime_ns == st.st_mtime_ns
            ):
                continue
        except OSError:
            pass
        target.parent.mkdir(parents=True, exist_ok=True)
        if target.is_dir() and not target.is_symlink():
            shutil.rmtree(target)
        tmp = target.with_name(target.name + TMP_SUFFIX)
        shutil.copy2(p, tmp)
        os.replace(tmp, target)
    for dirpath, dirnames, filenames in os.walk(dst, topdown=False):
        base = Path(dirpath)
        for name in filenames:
            q = base / name
            if q.is_symlink():
                continue
            if str(q.relative_to(dst)) not in wanted:
                q.unlink()
        if base != dst:
            with contextlib.suppress(OSError):
                base.rmdir()


# --- decisions -------------------------------------------------------------


def _agree(run: _Run, idx: int, manifest: Manifest | None) -> None:
    e = run.entry(idx)
    e["manifest"] = {k: list(v) for k, v in (manifest or {}).items()}
    e["status"] = "synced"
    e["synced_at"] = time.time()
    e.pop("conflict", None)


def _conflict(run: _Run, idx: int, host: Path, sandbox: Path, hn, sn) -> None:
    e = run.entry(idx)
    e["status"] = "conflict"
    e["conflict"] = {
        "host_snapshot": run.snapshot(idx, "host", "conflict", host),
        "sandbox_snapshot": run.snapshot(idx, "sandbox", "conflict", sandbox),
        "host_mtime": _newest_mtime(hn),
        "sandbox_mtime": _newest_mtime(sn),
    }
    run.log(f"pair {idx}: conflict, both sides changed")


def _mirror_logged(run: _Run, idx: int, src: Path, dst: Path) -> None:
    skipped: list[str] = []
    _mirror(src, dst, skipped)
    for rel in skipped:
        run.log(f"pair {idx}: not written, target is behind a symlinked directory: {rel}")


def _push(run: _Run, idx: int, to: str, host: Path, sandbox: Path) -> Manifest | None:
    """Snapshot the target side, mirror the source onto it, return the manifest."""
    src, dst = (host, sandbox) if to == "sandbox" else (sandbox, host)
    run.snapshot(idx, to, "sync", dst)
    _mirror_logged(run, idx, src, dst)
    return scan(src)


def _first_sync(run, idx, host, sandbox, hn, sn) -> None:
    if not hn and not sn:
        _agree(run, idx, {})
        run.log(f"pair {idx}: first sync, both sides empty")
    elif hn and not sn:
        _agree(run, idx, _push(run, idx, "sandbox", host, sandbox))
        run.log(f"pair {idx}: first sync, host -> sandbox")
    elif sn and not hn:
        _agree(run, idx, _push(run, idx, "host", host, sandbox))
        run.log(f"pair {idx}: first sync, sandbox -> host")
    elif same(hn, sn):
        _agree(run, idx, hn)
        run.log(f"pair {idx}: first sync, sides equal")
    else:
        _conflict(run, idx, host, sandbox, hn, sn)


def _sides(run: _Run, idx: int, host: Path, sandbox: Path, agreed):
    skipped: list[str] = []
    hn = _scan(host, agreed, skipped)
    sn = _scan(sandbox, agreed, skipped)
    for rel in sorted(set(skipped)):
        run.log(f"pair {idx}: skipped symlink or special file {rel}")
    return hn, sn


def _pair_pre(run: _Run, idx: int, host: Path, sandbox: Path) -> None:
    e = run.entry(idx)
    if e.get("status") == "conflict":
        run.log(f"pair {idx}: conflict open, nothing changed")
        return
    agreed = _manifest_in(e)
    hn, sn = _sides(run, idx, host, sandbox, agreed)
    if hn is None:
        run.log(f"pair {idx}: host unavailable, nothing changed")
        return
    if agreed is None:
        _first_sync(run, idx, host, sandbox, hn, sn)
        return
    if sn is None:
        _agree(run, idx, _push(run, idx, "sandbox", host, sandbox))
        run.log(f"pair {idx}: sandbox missing, host -> sandbox")
        return
    hc = not same(hn, agreed)
    sc = not same(sn, agreed)
    if not hc and not sc:
        run.log(f"pair {idx}: unchanged")
    elif hc and not sc:
        _agree(run, idx, _push(run, idx, "sandbox", host, sandbox))
        run.log(f"pair {idx}: host changed, host -> sandbox")
    elif sc and not hc:
        _agree(run, idx, _push(run, idx, "host", host, sandbox))
        run.log(f"pair {idx}: sandbox changed, sandbox -> host")
    elif same(hn, sn):
        _agree(run, idx, hn)
        run.log(f"pair {idx}: both changed identically")
    else:
        _conflict(run, idx, host, sandbox, hn, sn)


def _pair_post(run: _Run, idx: int, host: Path, sandbox: Path) -> None:
    e = run.entry(idx)
    if e.get("status") == "conflict":
        run.log(f"pair {idx}: conflict open, nothing changed")
        return
    agreed = _manifest_in(e)
    hn, sn = _sides(run, idx, host, sandbox, agreed)
    if hn is None:
        run.log(f"pair {idx}: host unavailable, nothing changed")
        return
    if sn is None:
        run.log(f"pair {idx}: sandbox unavailable, nothing changed")
        return
    if agreed is None:
        _first_sync(run, idx, host, sandbox, hn, sn)
        return
    hc = not same(hn, agreed)
    sc = not same(sn, agreed)
    if not sc:
        run.log(f"pair {idx}: sandbox unchanged" + (", host changed" if hc else ""))
    elif not hc:
        _agree(run, idx, _push(run, idx, "host", host, sandbox))
        run.log(f"pair {idx}: sandbox -> host")
    elif same(hn, sn):
        _agree(run, idx, hn)
        run.log(f"pair {idx}: both changed identically")
    else:
        _conflict(run, idx, host, sandbox, hn, sn)
        run.log(f"pair {idx}: parallel play")


# --- public API ------------------------------------------------------------


def _pid_ns(proc: Path) -> str | None:
    """Identity of the pid namespace seen through ``proc``, None if unreadable."""
    try:
        return os.readlink(Path(proc) / "self" / "ns" / "pid")
    except OSError:
        return None


def _start_time(proc: Path, pid: int) -> str | None:
    """Start time of ``pid`` (field 22 of its stat), None if unreadable.

    Parsed after the last ')': the command name may hold spaces and parens.
    """
    try:
        text = (Path(proc) / str(pid) / "stat").read_text()
        return text[text.rindex(")") + 1:].split()[19]
    except (OSError, ValueError, IndexError):
        return None


def pre(vault: Path, pid: int, game: str, proc: Path = Path("/proc")) -> list[str]:
    """Game start: reconcile each pair, then set the running marker.

    The marker carries the pid namespace and the pid's start time: namespace
    inode numbers are reused across containers, a pid is the same process
    only while both match.
    """
    vault = Path(vault)
    with _locked(vault):
        run = _Run(vault, "pre")
        for idx, (host, sandbox) in enumerate(run.pairs):
            _pair_pre(run, idx, host, sandbox)
        run.state["running"] = {
            "pid": pid,
            "game": game,
            "since": time.time(),
            "ns": _pid_ns(proc),
            "start": _start_time(proc, pid),
        }
        return run.finish()


def _post_unlocked(vault: Path) -> list[str]:
    run = _Run(vault, "post")
    for idx, (host, sandbox) in enumerate(run.pairs):
        _pair_post(run, idx, host, sandbox)
    run.state.pop("running", None)
    return run.finish()


def post(vault: Path, proc: Path = Path("/proc")) -> list[str]:
    """Game end: push the sandbox to the host unless the host moved on.

    While processes with the game's env marker still run (a launcher that
    forked the game and returned) nothing is synced and the running marker
    stays: the watcher runs post once they are gone, the final reconcile at
    session stop ends them first. Syncing now would copy a save the game
    is still writing and leave no marker for its real end.
    """
    vault = Path(vault)
    with _locked(vault):
        running = _load_state(vault).get("running") or {}
        game = str(running.get("game", ""))
        if game and _marker_pids(game, Path(proc)):
            run = _Run(vault, "post")
            run.log(f"game {game!r} still running (the launcher returned), "
                    "synced when it ends")
            with contextlib.suppress(OSError), open(vault / "log.txt", "a") as f:
                f.write("\n".join(run.lines) + "\n")
            return run.lines
        return _post_unlocked(vault)


class GameRunning(RuntimeError):
    """The vault's game still runs: its folders are a moving target."""


def _refuse_if_running(state: dict, proc: Path) -> None:
    """Raise GameRunning while the running marker's game is alive.

    Checked under the vault lock by every writer outside pre and post: a
    host-side check before the call can race a game start.
    """
    running = state.get("running")
    if running and _marker_alive(running, proc):
        raise GameRunning(f"game {running.get('game')!r} is running; "
                          "quit it first")


def resolve(vault: Path, keep: str, proc: Path = Path("/proc")) -> None:
    """Settle every open conflict: the kept side wins on both sides.

    Raises GameRunning while the game runs.
    """
    if keep not in ("host", "sandbox"):
        raise ValueError(f"keep must be 'host' or 'sandbox', not {keep!r}")
    vault = Path(vault)
    with _locked(vault):
        _refuse_if_running(_load_state(vault), Path(proc))
        run = _Run(vault, "resolve")
        for idx, (host, sandbox) in enumerate(run.pairs):
            if run.entry(idx).get("status") != "conflict":
                continue
            kept = host if keep == "host" else sandbox
            if not kept.is_dir():
                raise FileNotFoundError(f"cannot keep {keep}: {kept} does not exist")
            # The host side is a bind of the host folder: missing, it is not
            # mounted (unavailable or host-locked), and creating it would
            # write into the container while the host keeps its saves.
            if not host.is_dir():
                raise FileNotFoundError(f"host unavailable: {host} does not exist")
        for idx, (host, sandbox) in enumerate(run.pairs):
            if run.entry(idx).get("status") != "conflict":
                continue
            to = "sandbox" if keep == "host" else "host"
            _agree(run, idx, _push(run, idx, to, host, sandbox))
            run.log(f"pair {idx}: kept {keep}")
        run.state.pop("pending_resolution", None)
        run.finish()


def _snapshot_identity(snap: Path, idx: int) -> list[str] | None:
    try:
        ident = json.loads((snap / f"{idx}.json").read_text())["identity"]
    except (OSError, ValueError, KeyError, TypeError):
        return None
    return ident if isinstance(ident, list) else None


def _restore_target(run: _Run, snap: Path, idx: int) -> int | None:
    """Current pair index that snapshot index ``idx`` restores into.

    By recorded identity: the same index when it still names those folders,
    else the pair that does now, else none. A snapshot without a recorded
    identity restores by index only while no pair was removed (no state
    entry beyond the pair list); a reorder then goes unnoticed.
    """
    recorded = _snapshot_identity(snap, idx)
    if recorded is None:
        if any(int(k) >= len(run.pairs) for k in run.state["pairs"] if k.isdigit()):
            run.log(f"pair {idx}: snapshot has no recorded folders and the "
                    "pair list changed, skipped")
            return None
        if idx >= len(run.pairs):
            return None
        run.log(f"pair {idx}: snapshot has no recorded folders, restored by index")
        return idx
    if idx < len(run.idents) and run.idents[idx] == recorded:
        return idx
    if recorded in run.idents:
        return run.idents.index(recorded)
    run.log(f"pair {idx}: snapshot folders {recorded} are no longer a pair, skipped")
    return None


def restore(vault: Path, snapshot: str, proc: Path = Path("/proc")) -> list[str]:
    """Restore a snapshot into the side it was taken from.

    Each snapshot index goes to the pair it was taken of (see
    :func:`_restore_target`); an index whose folders are no longer a pair
    is skipped and logged. The current state of a target is snapshotted
    first. The agreed state is left alone, so the next pre or post syncs
    the restored side onward. Raises GameRunning while the game runs.
    """
    vault = Path(vault)
    snap = vault / "snapshots" / snapshot
    if not snap.is_dir():
        raise FileNotFoundError(f"no such snapshot: {snapshot}")
    if _snapshot_stamp(snapshot) is None:
        raise ValueError(f"unrecognised snapshot name: {snapshot}")
    side = snapshot.split("-", 2)[1]
    with _locked(vault):
        _refuse_if_running(_load_state(vault), Path(proc))
        run = _Run(vault, "restore")
        indices = sorted(int(d.name) for d in snap.iterdir()
                         if d.is_dir() and d.name.isdigit())
        for idx in indices:
            target = _restore_target(run, snap, idx)
            if target is None:
                continue
            host, sandbox = run.pairs[target]
            if side == "host" and not host.is_dir():
                run.log(f"pair {target}: host unavailable, {snapshot} not restored")
                continue
            dst = host if side == "host" else sandbox
            run.snapshot(target, side, "restore", dst)
            _mirror_logged(run, target, snap / str(idx), dst)
            run.log(f"pair {target}: restored {snapshot} into {side}")
        return run.finish()


def request(vault: Path, keep: str) -> None:
    """Record a resolution to apply once the session runs again."""
    if keep not in ("host", "sandbox"):
        raise ValueError(f"keep must be 'host' or 'sandbox', not {keep!r}")
    vault = Path(vault)
    with _locked(vault):
        state = _load_state(vault)
        state["pending_resolution"] = keep
        _save_state(vault, state)


def status(vault: Path) -> dict:
    """Parsed state plus defaults; ``status`` is synced, conflict or new.

    Entries of removed pairs do not count (:func:`_current_entries`).
    """
    vault = Path(vault)
    state = _load_state(vault)
    entries = _current_entries(vault, state)
    conflicts = {k: v["conflict"] for k, v in entries.items() if v.get("conflict")}
    if any(v.get("status") == "conflict" for v in entries.values()):
        overall = "conflict"
    elif any(v.get("manifest") is not None for v in entries.values()):
        overall = "synced"
    else:
        overall = "new"
    state["status"] = overall
    state["conflicts"] = conflicts
    state.setdefault("running", None)
    state.setdefault("pending_resolution", None)
    state.setdefault("last_sync", None)
    state["snapshots"] = sorted(_snapshot_names(vault))
    return state


# --- game-end watcher ------------------------------------------------------

GAME_ENV = "PODSTAGE_SAVES_GAME"


_UNCHECKED = object()


def _pid_counts(proc: Path, pid: int, ns: object, start: object) -> bool:
    """The recorded pid still names the recorded process: same pid
    namespace and same start time. A None or mismatching value does not
    count (namespace inodes and pids are reused; a reused pid must not keep
    a dead game alive). Left out (``_UNCHECKED``): not checked."""
    if not (proc / str(pid)).exists():
        return False
    if ns is not _UNCHECKED and (ns is None or ns != _pid_ns(proc)):
        return False
    return start is _UNCHECKED or (start is not None and start == _start_time(proc, pid))


_ENGINE_NAMES = (Path(__file__).name, "savesync.py")
_ENGINE_MODULES = ("savesync", "podstage.core.savesync")


def _is_engine(proc: Path, pid: int) -> bool:
    """``pid`` runs this engine (the hooks' pre and post inherit the game's
    env marker): a python whose arguments name the engine file or module."""
    try:
        argv = (proc / str(pid) / "cmdline").read_bytes().split(b"\0")
    except OSError:
        return False
    args = [a.decode(errors="replace") for a in argv if a]
    if not args or not Path(args[0]).name.startswith("python"):
        return False
    return any(Path(a).name in _ENGINE_NAMES or a in _ENGINE_MODULES for a in args[1:])


def _marker_pids(game: str, proc: Path) -> list[int]:
    """Processes carrying exactly the game's env marker, engine runs excluded."""
    needle = f"{GAME_ENV}={game}".encode()
    try:
        entries = list(proc.iterdir())
    except OSError:
        return []
    out = []
    for d in entries:
        if not d.name.isdigit():
            continue
        try:
            data = (d / "environ").read_bytes()
        except OSError:
            continue
        if needle in data.split(b"\0") and not _is_engine(proc, int(d.name)):
            out.append(int(d.name))
    return out


def game_alive(
    game: str,
    pid: int,
    proc: Path = Path("/proc"),
    ns: object = _UNCHECKED,
    start: object = _UNCHECKED,
) -> bool:
    """True while the recorded pid still runs (:func:`_pid_counts`) or a
    process other than the engine carries the game's env marker."""
    proc = Path(proc)
    return _pid_counts(proc, pid, ns, start) or bool(_marker_pids(game, proc))


def _marker_alive(running: dict, proc: Path) -> bool:
    """:func:`game_alive` for a running marker. A marker without a start
    time counts no pid, only the env-marker scan."""
    return game_alive(str(running.get("game", "")), int(running.get("pid", 0)),
                      proc, running.get("ns"), running.get("start"))


def game_pids(game: str, proc: Path = Path("/proc")) -> set[int]:
    """The processes a final reconcile may signal: env-marker processes of
    ``game`` that are not the engine, never pid 1 or this process. The
    recorded pid is not among them: it is the hook shell, which runs post
    after the game, and after a container restart it may be any process."""
    pids = set(_marker_pids(game, Path(proc)))
    pids.discard(1)
    pids.discard(os.getpid())
    return pids


def _vaults(root: Path) -> list[Path]:
    root = Path(root)
    try:
        return sorted(d for d in root.iterdir() if (d / "pairs.json").is_file())
    except OSError:
        return []


# Last message logged per vault and source ("pending", "post", ...): a
# persistent condition is logged once, not once per watcher tick. A source
# clears only its own entry, when its condition ends.
_last_msg: dict[tuple[Path, str], str] = {}


def _log_line(vault: Path, msg: str, out: list[str], source: str = "post") -> None:
    """Append to log.txt and ``out`` unless it repeats the source's last message."""
    if _last_msg.get((vault, source)) == msg:
        return
    _last_msg[(vault, source)] = msg
    stamp = datetime.now(UTC).strftime("%Y-%m-%dT%H:%M:%SZ")
    line = f"{stamp} reconcile {msg}"
    out.append(line)
    with contextlib.suppress(OSError), open(vault / "log.txt", "a") as f:
        f.write(line + "\n")


def _apply_pending(vault: Path, proc: Path, out: list[str]) -> None:
    """Apply a recorded resolution; while the game runs it stays pending."""
    keep = _load_state(vault).get("pending_resolution")
    if not keep:
        _last_msg.pop((vault, "pending"), None)
        return
    try:
        resolve(vault, keep, proc)
    except GameRunning:
        _log_line(vault, f"pending resolution ({keep}) waits until the game ends",
                  out, "pending")
        return
    except (OSError, ValueError) as e:
        _log_line(vault, f"pending resolution ({keep}) not applied: {e}", out, "pending")
        return
    _last_msg.pop((vault, "pending"), None)
    with _locked(vault):
        state = _load_state(vault)
        if state.pop("pending_resolution", None) is not None:
            _save_state(vault, state)


def _fingerprint(vault: Path) -> str:
    """Cheap digest of both sides (paths, sizes, mtimes), no file reads."""
    h = hashlib.sha256()
    for host, sandbox in _load_pairs(vault):
        for root in (host, sandbox):
            h.update(b"|" + str(root).encode())
            if not root.is_dir():
                continue
            for rel, p in sorted(_walk(root)):
                try:
                    st = p.stat()
                except OSError:
                    continue
                h.update(f"{rel}:{st.st_size}:{st.st_mtime_ns};".encode())
    return h.hexdigest()


def _post_if_dead(vault: Path, proc: Path, retry_failed: bool, out: list[str],
                  dead: bool = False) -> None:
    """Run post when the running marker is set and its game is gone.

    Marker check and post share one lock hold, so a concurrent reconcile or
    the hook's own post sees the cleared marker and does nothing. A failed
    post is recorded on the marker with a fingerprint of both sides and is
    not retried (each try would snapshot again) until a side changes or
    ``retry_failed`` is set. ``dead``: the game was killed (final
    reconcile), a zombie or a process stuck in the kernel still has a /proc
    entry but writes nothing more.
    """
    with _locked(vault):
        state = _load_state(vault)
        running = state.get("running")
        if not running:
            _last_msg.pop((vault, "post"), None)
            return
        if not dead and _marker_alive(running, proc):
            _last_msg.pop((vault, "post"), None)
            return
        if (
            running.get("failed_at")
            and not retry_failed
            and running.get("fingerprint") == _fingerprint(vault)
        ):
            return
        try:
            out.extend(_post_unlocked(vault))
            _last_msg.pop((vault, "post"), None)
        except Exception as e:  # noqa: BLE001 - any failure: record, no retry per tick
            state = _load_state(vault)
            marker = state.get("running") or running
            marker["failed_at"] = time.time()
            marker["error"] = str(e)
            marker["fingerprint"] = _fingerprint(vault)
            state["running"] = marker
            _save_state(vault, state)
            _log_line(vault, f"post failed, not retried until a side changes: {e}", out)


def _terminate(vault: Path, proc: Path, kill, grace: float, out: list[str]) -> bool:
    """End the marked game of ``vault``: SIGTERM, up to ``grace`` seconds,
    then SIGKILL. True when a process was signalled.

    Only :func:`game_pids` are signalled, recomputed per round: a hook's
    pre or post never is, killing a post halfway leaves both sides changed
    and the next post records a false conflict. Runs without the vault
    lock, so the hook's own post can take it.
    """
    running = _load_state(vault).get("running")
    if not running:
        return False
    game = str(running.get("game", ""))

    def pids() -> set[int]:
        return game_pids(game, proc)

    first = pids()
    if not first:
        return False
    for sig, wait in ((signal.SIGTERM, grace), (signal.SIGKILL, 2.0)):
        for pid in sorted(pids()):
            with contextlib.suppress(OSError):
                kill(pid, sig)
        _log_line(vault, f"session stop: {sig.name} to game {game!r}", out, "final")
        deadline = time.monotonic() + wait
        while pids() and time.monotonic() < deadline:
            time.sleep(0.1)
        if not pids():
            break
    return True


def reconcile(
    root: Path,
    skip: AbstractSet[str] = frozenset(),
    proc: Path = Path("/proc"),
    retry_failed: bool = True,
    final: bool = False,
    kill=os.kill,
    grace: float = 10.0,
) -> list[str]:
    """Per vault below root: apply a pending resolution, then post for dead games.

    The watcher passes ``retry_failed=False``; an explicit reconcile retries.
    ``final`` (session stop): a still running marked game is terminated
    first (:func:`_terminate`) and then posted; the container stop would
    kill it anyway and its saves would wait for the next start. Vaults in
    ``skip`` are neither terminated nor posted.
    """
    out: list[str] = []
    proc = Path(proc)
    for vault in _vaults(root):
        if vault.name in skip:
            continue
        try:
            killed = final and _terminate(vault, proc, kill, grace, out)
            _apply_pending(vault, proc, out)
            _post_if_dead(vault, proc, retry_failed, out, dead=killed)
        except Exception as e:  # noqa: BLE001 - one broken vault must not stop the others
            _log_line(vault, f"failed: {e}", out)
    return out


def watch(root: Path, interval: float = 5.0, proc: Path = Path("/proc")) -> None:
    """Loop reconcile forever."""
    while True:
        with contextlib.suppress(Exception):
            reconcile(root, proc=proc, retry_failed=False)
        time.sleep(interval)


# --- command line ----------------------------------------------------------


def _parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(prog="savesync")
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("pre")
    p.add_argument("vault", type=Path)
    p.add_argument("--pid", type=int, required=True)
    p.add_argument("--game", required=True)
    sub.add_parser("post").add_argument("vault", type=Path)
    p = sub.add_parser("reconcile")
    p.add_argument("root", type=Path)
    p.add_argument("--skip", default="")
    p.add_argument("--final", action="store_true",
                   help="session stop: terminate running games, then post")
    sub.add_parser("watch").add_argument("root", type=Path)
    p = sub.add_parser("resolve")
    p.add_argument("vault", type=Path)
    p.add_argument("keep", choices=("host", "sandbox"))
    p = sub.add_parser("restore")
    p.add_argument("vault", type=Path)
    p.add_argument("snapshot")
    return ap


def main(argv: list[str]) -> int:
    """Exit 0 for every handled condition, 1 when an error was logged."""
    args = _parser().parse_args(argv)
    vault = getattr(args, "vault", None)
    try:
        if args.cmd == "pre":
            lines = pre(args.vault, args.pid, args.game)
        elif args.cmd == "post":
            lines = post(args.vault)
        elif args.cmd == "reconcile":
            skip = {s for s in args.skip.split(",") if s}
            lines = reconcile(args.root, skip, final=args.final)
        elif args.cmd == "watch":
            watch(args.root)
            lines = []
        elif args.cmd == "resolve":
            resolve(args.vault, args.keep)
            lines = []
        else:
            lines = restore(args.vault, args.snapshot)
    except Exception as e:  # noqa: BLE001 - a hook failure must never stop the game
        print(f"savesync {args.cmd}: {e}", file=sys.stderr)
        if vault is not None and Path(vault).is_dir():
            _log_line(Path(vault), f"{args.cmd} failed: {e}", [])
        return 1
    for line in lines:
        print(line)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
