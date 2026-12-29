"""saves: the save sync engine (core/savesync.py) on vault, host and
sandbox folders. Each case builds its folders (some with engine calls,
listed as ``setup`` in input/steps.json), records them as input, runs the
listed ``calls`` and records the folders and each call's outcome."""

from __future__ import annotations

import fcntl
import json
import os

from fixtures import FIX, MTIME_NS, Case

V = f"{FIX}/data/saves/stream-a/example-game"
H0, S0 = f"{FIX}/host/saves-0", f"{FIX}/sandbox/saves-0"
H1, S1 = f"{FIX}/host/saves-1", f"{FIX}/sandbox/saves-1"
PROC = f"{FIX}/proc"
PID = 4242
GAME = "example-game"
NS = "pid:[4026531836]"
_SEC = 10**9


class World:
    def __init__(self, env) -> None:
        self.env, self.root = env, env.root
        self.sv = env.m["savesync"]
        self.setup: list[dict] = []
        self.held: list[str] = []
        self._fds: list[int] = []

    def hold(self, lock: str) -> None:
        """Hold ``lock`` exclusively during the calls, as a running game's
        runner does (flock on an own open file description)."""
        fd = os.open(self.root.real(lock), os.O_RDONLY | os.O_CLOEXEC)
        fcntl.flock(fd, fcntl.LOCK_EX)
        self._fds.append(fd)
        self.held.append(lock)

    def release(self) -> None:
        while self._fds:
            os.close(self._fds.pop())

    def files(self, side: str, files: dict[str, str], at: int = 0) -> None:
        self.root.mkdir(side)
        for rel, text in files.items():
            self.root.write(f"{side}/{rel}", text, mtime_ns=MTIME_NS + at * _SEC)

    def pairs(self, rows: list[tuple[str, str]], lock: str = "") -> None:
        out = [{"host": h, "sandbox": s, "host_real": h.replace("/host/", "/real/")}
               for h, s in rows]
        if lock:
            for p in out:
                p["lock"] = lock
        self.root.write(f"{V}/pairs.json", json.dumps(out, indent=1) + "\n")

    def proc(self, *, ns: bool = True, stat: bool = True, marker: str = "") -> None:
        if ns:
            self.root.link(f"{PROC}/self/ns/pid", NS)
        if stat:
            fields = " ".join(["S", "1"] + ["0"] * 17 + ["777000"] + ["0"] * 10)
            self.root.write(f"{PROC}/{PID}/stat", f"{PID} (python3 run) {fields}\n")
        if marker:
            self.root.write(f"{PROC}/{PID + 1}/environ",
                            f"HOME=/home/player\0PODSTAGE_SAVES_GAME={marker}\0")
            self.root.write(f"{PROC}/{PID + 1}/cmdline", "wine\0game.exe\0")

    def call(self, name: str, **kw) -> dict:
        """Run one engine function; its outcome as recorded."""
        real = {k: (str(self.root.path) + v[len(FIX):] if isinstance(v, str)
                    and v.startswith(FIX + "/") else v) for k, v in kw.items()}
        sv, vault = self.sv, self.root.real(V)
        proc = self.root.real(PROC)
        fns = {
            "pre": lambda: sv.pre(vault, PID, GAME, proc),
            "post": lambda: sv.post(vault, proc),
            "resolve": lambda: sv.resolve(vault, real["keep"], proc),
            "restore": lambda: sv.restore(vault, real["snapshot"], proc),
            "request": lambda: sv.request(vault, real["keep"]),
            "status": lambda: sv.status(vault),
            "rebase_identities": lambda: sv.rebase_identities(vault, real["old"],
                                                              real["new"]),
            "names_root": lambda: sv.names_root(vault, real["root"]),
            # The watcher's pass; never final (final signals processes).
            "reconcile": lambda: sv.reconcile(str(vault), proc=proc),
        }
        try:
            out = {"returned": fns[name]()}
        except (OSError, ValueError, RuntimeError) as e:
            out = {"error": type(e).__name__, "message": str(e)}
        return {"call": name, "args": kw, **out}

    def run(self, name: str, **kw) -> None:
        """A setup call: its outcome is part of the input."""
        self.setup.append(self.call(name, **kw))

    def agreed(self, rows=((H0, S0),), host=None, sandbox=None) -> None:
        """Pairs, a proc view and an agreed state from a pre and post."""
        self.pairs(list(rows))
        self.proc()
        for h, s in rows:
            self.files(h, host or {"save.dat": "v1"})
            self.files(s, sandbox or {"save.dat": "v1"}, at=1)
        self.run("pre")
        self.run("post")


def _snap(w: World, name: str, idx: int, files: dict[str, str], ident=None) -> None:
    w.files(f"{V}/snapshots/{name}/{idx}", files)
    if ident is not None:
        w.root.write(f"{V}/snapshots/{name}/{idx}.json", json.dumps({"identity": ident}))


def _state(w: World, state: dict) -> None:
    w.root.write(f"{V}/state.json", json.dumps(state, indent=1, sort_keys=True))


# name -> (description, setup(world), calls)
def _cases() -> dict:
    c: dict = {}

    def case(name, desc, calls):
        def deco(fn):
            c[name] = (desc, fn, calls)
            return fn
        return deco

    @case("pre-first-both-empty", "no state, both folders empty", [("pre", {})])
    def _(w):
        w.pairs([(H0, S0)])
        w.proc()
        w.files(H0, {})
        w.files(S0, {})

    @case("pre-first-host-to-sandbox", "no state, sandbox folder absent", [("pre", {})])
    def _(w):
        w.pairs([(H0, S0)])
        w.proc()
        w.files(H0, {"save.dat": "h", "sub/b.dat": "b"})

    @case("pre-first-sandbox-to-host", "no state, host folder empty", [("pre", {})])
    def _(w):
        w.pairs([(H0, S0)])
        w.proc()
        w.files(H0, {})
        w.files(S0, {"save.dat": "s"})

    @case("pre-first-sides-equal", "no state, equal content, other mtimes", [("pre", {})])
    def _(w):
        w.pairs([(H0, S0)])
        w.proc()
        w.files(H0, {"save.dat": "same"})
        w.files(S0, {"save.dat": "same"}, at=5)

    @case("pre-first-conflict", "no state, both sides hold other content",
          [("pre", {}), ("status", {})])
    def _(w):
        w.pairs([(H0, S0)])
        w.proc()
        w.files(H0, {"save.dat": "host"})
        w.files(S0, {"save.dat": "sandbox"}, at=2)

    @case("pre-host-unavailable", "host folder absent", [("pre", {})])
    def _(w):
        w.pairs([(H0, S0)])
        w.proc()
        w.files(S0, {"save.dat": "s"})

    @case("pre-conflict-open", "an open conflict from an earlier pre", [("pre", {})])
    def _(w):
        _cases()["pre-first-conflict"][1](w)
        w.run("pre")

    @case("pre-sandbox-missing", "agreed, then the sandbox folder is gone", [("pre", {})])
    def _(w):
        w.agreed()
        w.root.real(S0).joinpath("save.dat").unlink()
        w.root.real(S0).rmdir()

    @case("pre-unchanged", "agreed, nothing changed", [("pre", {})])
    def _(w):
        w.agreed()

    @case("pre-host-changed", "agreed, host file changed and one added", [("pre", {})])
    def _(w):
        w.agreed()
        w.files(H0, {"save.dat": "v2", "new.dat": "n"}, at=10)

    @case("pre-sandbox-changed", "agreed, sandbox file changed, one removed", [("pre", {})])
    def _(w):
        w.agreed(sandbox={"save.dat": "v1", "old.dat": "o"}, host={"save.dat": "v1",
                                                                    "old.dat": "o"})
        w.files(S0, {"save.dat": "v2"}, at=10)
        w.root.real(f"{S0}/old.dat").unlink()

    @case("pre-both-identical", "agreed, both changed to the same bytes", [("pre", {})])
    def _(w):
        w.agreed()
        w.files(H0, {"save.dat": "v2"}, at=10)
        w.files(S0, {"save.dat": "v2"}, at=11)

    @case("pre-both-differ", "agreed, both changed differently", [("pre", {}), ("status", {})])
    def _(w):
        w.agreed()
        w.files(H0, {"save.dat": "h2"}, at=10)
        w.files(S0, {"save.dat": "s2"}, at=11)

    @case("pre-no-proc", "a proc view without ns link and pid stat", [("pre", {})])
    def _(w):
        w.pairs([(H0, S0)])
        w.proc(ns=False, stat=False)
        w.files(H0, {"save.dat": "h"})

    @case("post-conflict-open", "an open conflict", [("post", {})])
    def _(w):
        _cases()["pre-first-conflict"][1](w)
        w.run("pre")

    @case("post-host-unavailable", "agreed, host folder gone", [("post", {})])
    def _(w):
        w.agreed()
        w.root.real(f"{H0}/save.dat").unlink()
        w.root.real(H0).rmdir()

    @case("post-sandbox-unavailable", "agreed, sandbox folder gone", [("post", {})])
    def _(w):
        w.agreed()
        w.root.real(f"{S0}/save.dat").unlink()
        w.root.real(S0).rmdir()

    @case("post-first-sync", "no state, host empty, sandbox has saves", [("post", {})])
    def _(w):
        w.pairs([(H0, S0)])
        w.proc()
        w.files(H0, {})
        w.files(S0, {"save.dat": "s"})

    @case("post-sandbox-unchanged", "agreed, nothing changed", [("post", {})])
    def _(w):
        w.agreed()
        w.run("pre")

    @case("post-host-changed", "agreed, only the host changed", [("post", {})])
    def _(w):
        w.agreed()
        w.run("pre")
        w.files(H0, {"save.dat": "h2"}, at=10)

    @case("post-sandbox-changed", "agreed, the game wrote in the sandbox", [("post", {})])
    def _(w):
        w.agreed()
        w.run("pre")
        w.files(S0, {"save.dat": "s2", "slot2.dat": "x"}, at=10)

    @case("post-both-identical", "agreed, both changed to the same bytes", [("post", {})])
    def _(w):
        w.agreed()
        w.run("pre")
        w.files(H0, {"save.dat": "v3"}, at=10)
        w.files(S0, {"save.dat": "v3"}, at=12)

    @case("post-parallel-play", "agreed, both changed differently", [("post", {})])
    def _(w):
        w.agreed()
        w.run("pre")
        w.files(H0, {"save.dat": "h3"}, at=10)
        w.files(S0, {"save.dat": "s3"}, at=12)

    @case("post-still-running", "a process carries the game's env marker",
          [("post", {})])
    def _(w):
        w.agreed()
        w.run("pre")
        w.proc(ns=False, stat=False, marker=GAME)
        w.files(S0, {"save.dat": "s4"}, at=10)

    for keep in ("host", "sandbox"):
        @case(f"resolve-keep-{keep}", f"an open conflict, keep {keep}",
              [("resolve", {"keep": keep}), ("status", {})])
        def _(w):
            _cases()["pre-both-differ"][1](w)
            w.run("pre")
            w.run("post")

    @case("resolve-game-running", "conflict while the marker's pid still runs",
          [("resolve", {"keep": "host"})])
    def _(w):
        _cases()["pre-both-differ"][1](w)
        w.run("pre")

    @case("resolve-kept-side-missing", "conflict, the kept sandbox folder is gone",
          [("resolve", {"keep": "sandbox"})])
    def _(w):
        _cases()["pre-both-differ"][1](w)
        w.run("pre")
        w.run("post")
        w.root.real(f"{S0}/save.dat").unlink()
        w.root.real(S0).rmdir()

    @case("resolve-bad-keep", "keep names no side", [("resolve", {"keep": "both"})])
    def _(w):
        w.agreed()

    @case("request-and-status", "a recorded resolution and the status that shows it",
          [("request", {"keep": "sandbox"}), ("status", {}), ("request", {"keep": "x"})])
    def _(w):
        _cases()["pre-both-differ"][1](w)
        w.run("pre")
        w.run("post")

    @case("restore-host", "restore a host snapshot taken by a sync",
          [("restore", {"snapshot": "20000101T000000Z-host-sync"})])
    def _(w):
        w.agreed()
        _snap(w, "20000101T000000Z-host-sync", 0, {"save.dat": "old"},
                          [f"{FIX}/real/saves-0", S0])

    @case("restore-sandbox", "restore a sandbox snapshot",
          [("restore", {"snapshot": "20000101T000000Z-sandbox-conflict"}), ("pre", {})])
    def _(w):
        w.agreed()
        _snap(w, "20000101T000000Z-sandbox-conflict", 0, {"save.dat": "old"},
                          [f"{FIX}/real/saves-0", S0])

    @case("restore-by-index", "a snapshot without a recorded identity",
          [("restore", {"snapshot": "20000101T000000Z-host-sync"})])
    def _(w):
        w.agreed()
        _snap(w, "20000101T000000Z-host-sync", 0, {"save.dat": "old"})

    @case("restore-by-index-refused", "no identity, a state entry beyond the pair list",
          [("restore", {"snapshot": "20000101T000000Z-host-sync"})])
    def _(w):
        w.agreed()
        _snap(w, "20000101T000000Z-host-sync", 0, {"save.dat": "old"})
        st = json.loads(w.root.real(f"{V}/state.json").read_text())
        st["pairs"]["3"] = {"status": "synced", "manifest": {}}
        _state(w, st)

    @case("restore-reordered", "the snapshot's folders are pair 1 now",
          [("restore", {"snapshot": "20000101T000000Z-host-sync"})])
    def _(w):
        w.agreed(rows=((H1, S1), (H0, S0)))
        _snap(w, "20000101T000000Z-host-sync", 0, {"save.dat": "old"},
              [f"{FIX}/real/saves-0", S0])

    @case("restore-gone", "the snapshot's folders are no pair any more",
          [("restore", {"snapshot": "20000101T000000Z-host-sync"})])
    def _(w):
        w.agreed()
        _snap(w, "20000101T000000Z-host-sync", 0, {"save.dat": "old"},
                          [f"{FIX}/real/elsewhere", f"{FIX}/sandbox/elsewhere"])

    @case("restore-host-unavailable", "host folder gone",
          [("restore", {"snapshot": "20000101T000000Z-host-sync"})])
    def _(w):
        w.agreed()
        _snap(w, "20000101T000000Z-host-sync", 0, {"save.dat": "old"},
                          [f"{FIX}/real/saves-0", S0])
        w.root.real(f"{H0}/save.dat").unlink()
        w.root.real(H0).rmdir()

    @case("restore-unknown", "no such snapshot, and a folder of another name",
          [("restore", {"snapshot": "20000101T000000Z-host-sync"}),
           ("restore", {"snapshot": "copy-by-hand"})])
    def _(w):
        w.agreed()
        w.files(f"{V}/snapshots/copy-by-hand/0", {"save.dat": "x"})

    @case("retention", "eleven sync snapshots, one a conflict holds, one moved in; "
          "a host change adds one", [("pre", {}), ("status", {})])
    def _(w):
        w.agreed()
        for i in range(11):
            _snap(w, f"2000010{i // 10 + 1}T00{i % 10:02d}00Z-sandbox-sync", 0, {"a": str(i)})
        _snap(w, "19990101T000000Z-host-from-stream-b-20000101T000000Z", 0, {"a": "m"})
        _snap(w, "19990102T000000Z-host-conflict", 0, {"a": "c"})
        st = json.loads(w.root.real(f"{V}/state.json").read_text())
        st["pairs"]["1"] = {"status": "conflict", "conflict": {
            "host_snapshot": "19990102T000000Z-host-conflict", "sandbox_snapshot": None,
            "host_mtime": 1.0, "sandbox_mtime": None}}
        _state(w, st)
        w.files(H0, {"save.dat": "v2"}, at=10)

    @case("name-bump", "a snapshot already carries the clock's second", [("pre", {})])
    def _(w):
        w.agreed()
        _snap(w, "20010203T040510Z-host-sync", 0, {"a": "x"})
        w.files(H0, {"save.dat": "v2"}, at=10)

    @case("identity-changed", "the pair now names other folders", [("pre", {})])
    def _(w):
        w.agreed()
        w.pairs([(H1, S0)])
        w.files(H1, {"save.dat": "other"})

    @case("symlinks-skipped", "a symlinked file and folder in the sandbox",
          [("pre", {})])
    def _(w):
        w.pairs([(H0, S0)])
        w.proc()
        w.files(H0, {})
        w.files(S0, {"save.dat": "s"})
        w.root.link(f"{S0}/link.dat", "save.dat")
        w.root.link(f"{S0}/linked", "/fix/elsewhere")

    @case("behind-symlink", "the target folder holds a symlinked directory",
          [("pre", {})])
    def _(w):
        w.agreed()
        w.files(f"{FIX}/outside", {})
        w.root.link(f"{S0}/d", f"{FIX}/outside")
        w.files(H0, {"d/x.dat": "x2"}, at=10)

    @case("tmp-ignored", "files with the engine's temporary suffix", [("pre", {})])
    def _(w):
        w.pairs([(H0, S0)])
        w.proc()
        w.files(H0, {"save.dat": "h", "save.dat.podstage-tmp": "partial"})

    @case("rebase", "identities under one session root move to another",
          [("names_root", {"root": S0}), ("rebase_identities", {"old": f"{FIX}/sandbox",
                                                                "new": f"{FIX}/moved/"}),
           ("names_root", {"root": f"{FIX}/moved"}), ("names_root", {"root": S0})])
    def _(w):
        w.agreed(rows=((H0, S0), (H1, f"{FIX}/sandboxes/saves-1")))
        _snap(w, "20000101T000000Z-host-sync", 0, {"a": "x"}, [f"{FIX}/real/saves-0", S0])
        _snap(w, "20000101T000000Z-host-sync", 1, {"a": "y"}, "not a pair")

    @case("rebase-no-vault", "no vault folder",
          [("rebase_identities", {"old": f"{FIX}/sandbox", "new": f"{FIX}/moved"}),
           ("names_root", {"root": S0}), ("status", {})])
    def _(w):
        w.root.mkdir(f"{FIX}/data/saves")

    @case("removed-pair", "a conflict on a pair no longer listed", [("status", {}),
                                                                     ("post", {})])
    def _(w):
        w.agreed(rows=((H0, S0), (H1, S1)))
        st = json.loads(w.root.real(f"{V}/state.json").read_text())
        st["pairs"]["2"] = {"status": "conflict", "conflict": {}}
        _state(w, st)

    @case("lock-held-free", "pairs name a prefix lock file nobody holds",
          [("resolve", {"keep": "host"})])
    def _(w):
        _cases()["pre-both-differ"][1](w)
        w.pairs([(H0, S0)], lock=f"{FIX}/data/locks/0123456789abcdef.lock")
        w.files(f"{FIX}/data/locks", {"0123456789abcdef.lock": ""})
        w.run("pre")
        w.run("post")

    @case("lock-held", "pairs name a prefix lock file another process holds",
          [("resolve", {"keep": "host"}), ("restore", {"snapshot": "20000101T000000Z-host-sync"}),
           ("request", {"keep": "host"}), ("status", {}), ("pre", {}), ("post", {})])
    def _(w):
        _cases()["lock-held-free"][1](w)
        _snap(w, "20000101T000000Z-host-sync", 0, {"save.dat": "old"},
              [f"{FIX}/real/saves-0", S0])
        w.hold(f"{FIX}/data/locks/0123456789abcdef.lock")

    def dead_marker(w, held: bool) -> None:
        """Agreed with a lock, then a pre whose game is gone (no /proc entry),
        a changed sandbox side and a recorded resolution."""
        w.agreed()
        w.pairs([(H0, S0)], lock=f"{FIX}/data/locks/0123456789abcdef.lock")
        w.files(f"{FIX}/data/locks", {"0123456789abcdef.lock": ""})
        w.run("pre")
        w.run("request", keep="host")
        w.root.real(f"{PROC}/{PID}/stat").unlink()
        w.root.real(f"{PROC}/{PID}").rmdir()
        w.files(S0, {"save.dat": "s2"}, at=20)
        if held:
            w.hold(f"{FIX}/data/locks/0123456789abcdef.lock")

    @case("lock-held-reconcile", "the marked game is gone, its prefix lock is held",
          [("reconcile", {}), ("status", {})])
    def _(w):
        dead_marker(w, held=True)

    @case("lock-free-reconcile", "the marked game is gone, its prefix lock is free",
          [("reconcile", {}), ("status", {})])
    def _(w):
        dead_marker(w, held=False)
    return c


def record_saves(env) -> list[Case]:
    cases = []
    for name, (desc, setup, calls) in _cases().items():
        env.reset(real=True)
        w = World(env)
        setup(w)
        case = Case("saves", name, f"podstage.core.savesync.{calls[0][0]}", desc,
                    ids=["R-SAV-01", "R-SAV-02", "R-SAV-03", "R-SAV-04", "R-SAV-05",
                         "R-SAV-06", "R-SAV-07", "R-SAV-08", "R-SAV-09", "R-SAV-10"]
                    + (["R-SAV-14"] if name.startswith("lock-") else []))
        case.put_tree("input", env.root, [f"{FIX}/data", f"{FIX}/host", f"{FIX}/sandbox",
                                          f"{FIX}/sandboxes", f"{FIX}/proc",
                                          f"{FIX}/outside"], mtimes=True)
        case.put_json("input/steps.json", {
            "vault": V, "pid": PID, "game": GAME, "proc": PROC, "setup": w.setup,
            "held": w.held, "calls": [{"call": n, "args": a} for n, a in calls]})
        try:
            results = [w.call(n, **a) for n, a in calls]
        finally:
            w.release()
        # Host and sandbox files keep the mtime the engine gave them (copies
        # keep their source's); files the vault wrote with the clock get EPOCH.
        case.put_tree("expected", env.root, [f"{FIX}/data", f"{FIX}/host", f"{FIX}/sandbox",
                                             f"{FIX}/sandboxes", f"{FIX}/moved"],
                      mtimes=True, settle=[f"{FIX}/data"])
        case.put_json("expected/result.json", results)
        cases.append(case)
    return cases
