"""data_files: one sample of each data file 0.10 writes and 0.10.5
reads, taken while the reference runs real operations on a fixture world
(two sandboxes, a host Steam, five games). Every write through fsutil is
captured with the bytes it left on disk; each case holds one sample under
expected/ and names the operation that wrote it."""

from __future__ import annotations

import importlib
import json
import os
from pathlib import Path

import fixtures
from fixtures import FIX, MTIME_NS, Case
from steamfix import HOST_HOME, HOST_STEAM, block, config_vdf, manifest

_SAVE = "${PREFIX}/drive_c/users/steamuser/Saved Games/Example"
_REL = "drive_c/users/steamuser/Saved Games/Example"
_GE = "GE-Proton9-20"
_EXP = "proton_experimental"
_EXP_DIR = "Proton - Experimental"
_INO = 1234567
_HOSTLOCK = ("hostlock.prefix_users and hostlock.host_lock_hits return nothing: no host "
             "process holds a prefix")
_COPY_OP = "to_shared-copy"
_RESPELLED = ("stream-a's example-game vault (state.json, pairs.json) was written by "
              "savesync.pre and post on the fixture path, then respelled to the session "
              "home /home/player as a session records it; the snapshots' 0.json likewise")
_FORCED = ("prefixmove.common._same_fs returns False for this operation: the copy branch "
           "(cp -a through the copier) on fixtures that share one file system")
_IDS = ["R-PFX-02", "R-PFX-05", "F-SAV-10", "F-SAV-11", "F-GAM-10", "F-GAM-11",
        "F-GRN-06", "F-GRN-07", "T-SAV-24", "T-SAV-25", "T-SAV-26", "T-GAM-36", "T-PLK-07"]


class World:
    def __init__(self, env) -> None:
        self.env, self.root, self.m, self.c = env, env.root, env.m, env.m["config"]
        self.writes: list[tuple[str, str, bytes]] = []   # (operation, path, bytes)
        self.op = "setup"
        self.log: list[dict] = []

    def spy(self) -> None:
        fs = self.m["fsutil"]
        for name in ("write_json", "write_json_if_changed", "write_bytes", "write_if_changed"):
            orig = getattr(fs, name)

            def wrapped(path, *a, _orig=orig, **kw):
                out = _orig(path, *a, **kw)
                try:
                    item = (self.op, str(path), Path(path).read_bytes())
                except OSError:
                    return out
                if not self.writes or self.writes[-1] != item:
                    self.writes.append(item)
                return out
            setattr(fs, name, wrapped)

    def run(self, label: str, fn, *a, **kw):
        self.op = label
        try:
            got = fn(*a, **kw)
            outcome = got.summary() if hasattr(got, "summary") else got
        except Exception as e:  # noqa: BLE001 - recorded as the outcome
            outcome = f"{type(e).__name__}: {e}"
        self.log.append({"operation": label, "outcome": outcome})
        self.op = "between"
        return outcome

    def prefix(self, base: str, tag: str, at: int, umu: bool = False) -> None:
        """A Wine prefix at ``base`` (proton: ``pfx/`` below it)."""
        pfx = base if umu else f"{base}/pfx"
        mt = MTIME_NS + at * 10**9
        w = self.root.write
        w(f"{pfx}/{_REL}/save.dat", f"save {tag}\n", mtime_ns=mt)
        w(f"{pfx}/drive_c/windows/win.ini", f"win {tag}\n", mtime_ns=mt)
        w(f"{pfx}/system.reg", f"reg {tag}\n", mtime_ns=mt)
        if not umu:
            w(f"{base}/pfx.lock", "", mtime_ns=mt)
            w(f"{base}/version", "1700000000 GE-Proton9-20\n", mtime_ns=mt)


def _games(w: World) -> list[dict]:
    real = lambda fix: str(w.root.real(fix))  # noqa: E731 - opened paths, never hashed
    return [
        {"id": "example-game", "name": "Example Game", "kind": "proton",
         "target": f"{FIX}/games/Example Game/game.exe", "compat_tool": _GE,
         "prefix_per_sandbox": True, "saves": [{"host": "~/Saved/Example", "sandbox": _SAVE}]},
        {"id": "demo-racer", "name": "Demo Racer", "kind": "proton",
         "target": f"{FIX}/games/Demo Racer/racer.exe", "compat_tool": _GE,
         "shared_prefix": real(f"{HOST_STEAM}/steamapps/compatdata/4242"),
         "desktop_appid": 4242, "source": "desktop-steam",
         "own_files": [real(f"{FIX}/games/Demo Racer/settings.ini")]},
        {"id": "sample-quest", "name": "Sample Quest", "kind": "proton",
         "target": f"{FIX}/games/Sample Quest/quest.exe", "compat_tool": _EXP,
         "prefix_per_sandbox": True},
        {"id": "umu-a", "name": "Example Game Umu", "kind": "umu",
         "target": f"{FIX}/games/Umu A/a.exe", "prefix_per_sandbox": True,
         "umu_legacy_prefix": True},
        {"id": "umu-b", "name": "Demo Racer Umu", "kind": "umu",
         "target": f"{FIX}/games/Umu B/b.exe", "prefix_per_sandbox": True,
         "umu_legacy_prefix": True},
    ]


def _official(w: World, steamapps: str, build: str) -> None:
    w.root.write(f"{steamapps}/appmanifest_1493710.acf",
                 manifest(1493710, "Proton Experimental", _EXP_DIR, 9))
    w.root.write(f"{steamapps}/common/{_EXP_DIR}/version", f"{build}\n")
    w.root.write(f"{steamapps}/common/{_EXP_DIR}/proton", "#!/bin/sh\n", mode=0o755)


def _build(env) -> tuple[World, list[dict]]:
    w = World(env)
    c, gp, wr = w.c, env.m["gamepaths"], w.root.write
    wr(f"{HOST_STEAM}/config/config.vdf", config_vdf(block([("0", _GE, "75"),
                                                             ("1001", _GE, "250")])))
    wr(f"{HOST_STEAM}/compatibilitytools.d/{_GE}/version", "1700000000 GE-Proton9-20\n")
    wr(f"{HOST_STEAM}/compatibilitytools.d/{_GE}/proton", "#!/bin/sh\n", mode=0o755)
    _official(w, f"{HOST_STEAM}/steamapps", "1700000000 proton-10.0-1")
    w.prefix(f"{HOST_STEAM}/steamapps/compatdata/4242", "desk", 1)
    wr(f"{FIX}/games/Demo Racer/settings.ini", "[video]\nwidth=1280\n")
    wr(f"{HOST_HOME}/Saved/Example/save.dat", "host save\n")
    games = _games(w)
    entries = [c.GameEntry.from_dict(d) for d in games]
    c.AppConfig(games=entries, sessions=[c.SessionConfig(name=n) for n in
                                         ("stream-a", "stream-b")]).save(c.CONFIG_FILE)
    ex, sq = entries[0], entries[2]
    for i, sb in enumerate(("stream-a", "stream-b")):
        home = f"{FIX}/sessions/{sb}"
        compat = f"{home}/.local/share/Steam/steamapps/compatdata"
        wr(f"{home}/.local/share/Steam/config/config.vdf", config_vdf())
        w.prefix(f"{compat}/{gp.shortcut_appid(ex)}", sb, 10 - i)
        w.prefix(f"{compat}/{gp.shortcut_appid(sq)}", sb, 10 - i)
        w.prefix(f"{home}/Games/umu/umu-default", sb, 5, umu=True)
        wr(f"{FIX}/data/saves/{sb}/example-game/snapshots/"
           f"2000010{i + 1}T000000Z-host-sync/0/save.dat", sb)
    _official(w, f"{FIX}/sessions/stream-b/.local/share/Steam/steamapps",
              "1690000000 proton-9.0-4")
    w.prefix(f"{FIX}/data/games/example-game/prefix", "old", 0)
    # stream-a's vault of example-game synced once: to_shared merges its
    # state (identities rebased) and retires its pairs.json.
    a_saves = f"{FIX}/sessions/stream-a/.local/share/Steam/steamapps/compatdata/" \
              f"{gp.shortcut_appid(ex)}/pfx/{_REL}"
    wr(f"{a_saves}/save.dat", "host save\n", mtime_ns=MTIME_NS + 10 * 10**9)
    vault = f"{FIX}/data/saves/stream-a/example-game"
    wr(f"{vault}/pairs.json", json.dumps([{
        "host": f"{HOST_HOME}/Saved/Example", "sandbox": a_saves,
        "host_real": f"{HOST_HOME}/Saved/Example"}], indent=1) + "\n")
    w.root.link(f"{FIX}/proc/self/ns/pid", "pid:[4026531836]")
    sv, proc = env.m["savesync"], env.fix(f"{FIX}/proc")
    w.log.append({"operation": "savesync.pre", "outcome": sv.pre(env.fix(vault), 4242,
                                                                 "example-game", proc)})
    w.log.append({"operation": "savesync.post", "outcome": sv.post(env.fix(vault), proc)})
    # The engine runs in the session, where the sandbox home is CONTAINER_HOME:
    # respell its records so (as from a session).
    home_a = str(env.fix(f"{FIX}/sessions/stream-a")).encode()
    for name in ("state.json", "pairs.json"):
        f = env.fix(f"{vault}/{name}")
        f.write_bytes(f.read_bytes().replace(home_a, gp.CONTAINER_HOME.encode()))
    session = a_saves.replace(f"{FIX}/sessions/stream-a", gp.CONTAINER_HOME)
    for i, sb in enumerate(("stream-a", "stream-b")):
        wr(f"{FIX}/data/saves/{sb}/example-game/snapshots/2000010{i + 1}T000000Z-host-sync/"
           "0.json", json.dumps({"identity": [f"{HOST_HOME}/Saved/Example", session]}))
    return w, games


def _rewrites(env, case: Case, games: list[dict]) -> None:
    """Names hashed from a path: the ones of its /fix spelling."""
    c, pl = env.m["config"], env.m["prefixlock"]
    for d in games:
        for f in d.get("own_files", []):
            for sb in ("stream-a", "stream-b"):
                case.rewrite(c.own_copy_path(sb, d["id"], f).name,
                             c.own_copy_path(sb, d["id"], env.root.spell(f)).name)
    shared = env.m["prefixmove"].common._as_shared
    entries = [c.GameEntry.from_dict(d) for d in games]
    entries += [shared(g) for g in entries]      # each game after a switch to one prefix
    real = [pl.lock_file(g) for g in entries]
    env.paths(real=False)
    for g, r in zip(entries, real, strict=True):
        fixed = pl.lock_file(g)
        if r is not None and fixed is not None:
            case.rewrite(r.name, fixed.name)
    env.paths(real=True)


def _main_world(env) -> tuple[World, list[dict], dict]:
    m = env.m
    pm, c, gr, pp, ss, sv = (m["prefixmove"], m["config"], m["gamerun"], m["protonpin"],
                             m["steamsync"], m["savesync"])
    w, games = _build(env)
    w.spy()
    extra: dict = {}
    home_a, home_b = env.fix(f"{FIX}/sessions/stream-a"), env.fix(f"{FIX}/sessions/stream-b")
    w.run("to_shared", pm.to_shared, "example-game")
    retired = env.fix(f"{FIX}/data/saves/stream-a/example-game/pairs.json.retired")
    w.writes.append(("to_shared", str(retired), retired.read_bytes()))
    cfg = c.AppConfig.load()
    shared = cfg.game("example-game")
    w.op = "steamsync.stamp_own_prefixes"
    ss.stamp_own_prefixes(home_b, [shared])
    vault_case = Case("data_files", "vault-from-snapshot",
                      "podstage.core.prefixmove.to_shared",
                      "the shared vault right after to_shared merged both sandboxes' vaults",
                      ids=[*_IDS, "R-SAV-27"], notes=[_HOSTLOCK, _RESPELLED])
    vault_case.put_tree("expected", env.root, [env.root.spell(c.shared_vault("example-game"))],
                        mtimes=False)
    extra["vault"] = vault_case
    w.op = "gamesaves.write_save_plans"
    m["gamesaves"].write_save_plans(home_a, "stream-a", [shared])
    w.run("to_parallel", pm.to_parallel, "example-game", keep_sync=True)
    # The copier runs ``sh -c 'cp -a ...'`` between two fixture paths: let
    # exactly that argv through, with the system's sh and cp.
    gate, root = importlib.import_module("podstage.core.prefixmove.copier")._GATE, \
        str(env.root.path)

    def below_root(p: object) -> bool:
        return isinstance(p, str) and os.path.commonpath([root, os.path.realpath(p)]) == root

    local = fixtures.Patches()
    fixtures.ALLOW_SPAWN.append(lambda a: (isinstance(a, list) and len(a) == 6
                                           and a[:4] == ["sh", "-c", gate, "sh"]
                                           and below_root(a[4]) and below_root(a[5])))
    path, os.environ["PATH"] = os.environ["PATH"], "/usr/bin:/bin"
    try:
        w.run("detach", pm.detach, "demo-racer")
        # Both prefixes lie on one file system: force the copy branch.
        local.set(pm.common, "_same_fs", lambda *a: False)
        w.run("to_shared-copy", pm.to_shared, "sample-quest")
    finally:
        local.restore()
        fixtures.ALLOW_SPAWN.clear()
        os.environ["PATH"] = path
    w.run("to_shared-umu-a", pm.to_shared, "umu-a")
    w.run("to_shared-umu-b", pm.to_shared, "umu-b")
    cfg = c.AppConfig.load()
    w.run("protonpin.check", pp.check, cfg.get("stream-b"), cfg.game("sample-quest"))
    w.op = "gamerun._played"
    gr._played(home_a, "example-game")
    w.writes.append(("gamerun._played", str(home_a / gr.PLAYED),
                     (home_a / gr.PLAYED).read_bytes()))
    build = pp.build_record(cfg.game("sample-quest"), cfg.get("stream-a"))
    if build is None:
        raise RuntimeError(f"data_files world went wrong: {json.dumps(w.log, indent=1)}")
    gr._record_build(build, str(env.fix(f"{HOST_STEAM}/steamapps/common/{_EXP_DIR}")))
    w.writes.append(("gamerun._record_build", build["path"],
                     Path(build["path"]).read_bytes()))
    m["provisioner"].mirror_compat_mappings(home_a, env.fix(HOST_STEAM))
    base = home_a / m["provisioner"].COMPAT_BASELINE
    w.writes.append(("provisioner.mirror_compat_mappings", str(base), base.read_bytes()))
    # A vault the engine synced once (state.json beside its pairs.json).
    vault = env.fix(f"{FIX}/data/saves/stream-a/demo-engine")
    env.root.write(f"{FIX}/sync/host/save.dat", "h", mtime_ns=MTIME_NS)
    env.root.mkdir(f"{FIX}/sync/sandbox")
    env.root.write(f"{FIX}/data/saves/stream-a/demo-engine/pairs.json", json.dumps(
        [{"host": f"{FIX}/sync/host", "sandbox": f"{FIX}/sync/sandbox",
          "host_real": f"{HOST_HOME}/Saved/Demo"}], indent=1) + "\n")
    sv.pre(vault, 4242, "demo-engine", env.fix(f"{FIX}/proc"))
    w.writes.append(("savesync.pre", str(vault / "state.json"),
                     (vault / "state.json").read_bytes()))
    return w, games, extra


def _carry_world(env) -> World:
    """A rename moves the sandbox's own prefix to the new shortcut appid; a
    backup listed there is set aside first (a finished carry journal)."""
    m, env_c = env.m, env.m["config"]
    env.reset(real=True)
    w = World(env)
    gp, c = m["gamepaths"], env_c
    old = c.GameEntry(id="example-game", name="Example Game Old", kind="proton",
                      target=f"{FIX}/games/Example Game/game.exe", prefix_per_sandbox=True)
    new = c.GameEntry(id="example-game", name="Example Game", kind="proton",
                      target=f"{FIX}/games/Example Game/game.exe", prefix_per_sandbox=True)
    c.AppConfig(games=[new], sessions=[c.SessionConfig(name="stream-a")]).save(c.CONFIG_FILE)
    home = f"{FIX}/sessions/stream-a"
    compat = f"{home}/.local/share/Steam/steamapps/compatdata"
    a_old, a_new = gp.shortcut_appid(old), gp.shortcut_appid(new)
    w.prefix(f"{compat}/{a_old}", "own", 3)
    w.prefix(f"{compat}/{a_new}", "backup", 1)
    w.root.write(f"{home}/.local/share/podstage/game-appids.json",
                 json.dumps({"example-game": a_old}, indent=1, sort_keys=True) + "\n")
    w.root.write(f"{FIX}/data/games/example-game/backups.json", json.dumps(
        [{"path": str(w.root.real(f"{compat}/{a_new}")), "sandbox": "stream-a",
          "why": "not chosen", "size": 30, "measured": "2001-02-03T04:05:06+00:00"}],
        indent=1) + "\n")
    w.spy()
    w.run("carry_prefixes", m["prefixmove"].carry_prefixes, env.fix(home), [new], [new],
          sandbox="stream-a")
    return w


def record_data_files(env) -> list[Case]:
    env.reset(real=True)
    m = env.m
    env.patch(m["hostlock"], "prefix_users", lambda paths, *a, **kw: [])
    env.patch(m["hostlock"], "host_lock_hits", lambda gs, *a, **kw: [])
    w, games, extra = _main_world(env)
    cases = _samples(env, w, games)
    vault_case = extra["vault"]
    _rewrites(env, vault_case, games)
    upto = next(i for i, e in enumerate(w.log) if e["operation"] == "to_shared")
    vault_case.put_json("input/world.json", {"games": games, "operations": w.log[:upto + 1]})
    cases.append(vault_case)
    cw = _carry_world(env)
    cases += _samples(env, cw, [], carry=True)
    return cases


def _slug(why: str) -> str:
    return {"not chosen": "not-chosen", "copied source": "copied-source",
            "replaced": "replaced"}.get(why, "shared-umu" if "another" in why else "kept-umu")


def _samples(env, w: World, games: list[dict], carry: bool = False) -> list[Case]:
    picked: dict[str, tuple[str, str, bytes, str]] = {}   # case -> (op, path, data, note)
    steps: dict[str, int] = {}
    for op, path, data in w.writes:
        p, name = Path(path), Path(path).name
        if name == "switch.json":
            n = steps[op] = steps.get(op, 0) + 1
            j = json.loads(data)
            note = ""
            if "copier" in j:   # the cp process the copier ran
                j["copier"].update(pid=4242, start="777000")
                data = (json.dumps(j, indent=1) + "\n").encode()
                note = "copier pid and start replaced by 4242 and 777000"
            picked[f"journal-{op}-{n:02d}-{j['step']}"] = (op, path, data, note)
        elif p.parent.name == "journals":
            picked.setdefault(f"history-{op}-{p.stem.split('-', 2)[-1]}",
                              (op, path, data, ""))
        elif name == "backups.json":
            for e in json.loads(data):
                picked.setdefault(f"backups-{'carry-' if carry else ''}{_slug(e['why'])}",
                                  (op, path, data, ""))
        elif name == "game-appids.json":
            raw = json.loads(data)
            if "~moving" in raw:
                for v in raw["~moving"].values():
                    v[2] = _INO
                data = (json.dumps(raw, indent=1, sort_keys=True) + "\n").encode()
                picked.setdefault("game-appids-moving", (
                    op, path, data, f"the inode number in ~moving is replaced by {_INO}"))
            else:
                picked.setdefault(f"game-appids{'-after-carry' if carry else ''}",
                                  (op, path, data, ""))
        else:
            key = {"own-prefix-stamps.json": "own-prefix-stamps", "pairs.json": "vault-pairs",
                   "pairs.json.retired": "vault-pairs-retired",
                   "state.json": ("vault-state" if op == "savesync.pre"
                                  else "vault-state-merged"),
                   "played.json": "played",
                   "proton-build": ("proton-build-runner" if op == "gamerun._record_build"
                                    else "proton-build-record"),
                   "proton-change": "proton-change",
                   "compat-baseline.vdf": "compat-baseline"}.get(name)
            if key:
                picked.setdefault(key, (op, path, data, ""))
    cases = []
    for key, (op, path, data, note) in sorted(picked.items()):
        notes = ([_HOSTLOCK, _RESPELLED] + ([note] if note else [])
                 + ([_FORCED] if op == _COPY_OP else []))
        ids = _IDS + (["R-SAV-27"] if key in ("vault-state-merged", "vault-pairs-retired")
                      else [])
        case = Case("data_files", key, _writer(op), f"written by {op} in the fixture world "
                    "of input/world.json", ids=ids, notes=notes)
        _rewrites(env, case, games)
        case.put_json("input/world.json", {"games": games, "operations": w.log})
        case.put(f"expected/{Path(path).name}", data)
        case.put_json("expected/result.json", {"path": path, "operation": op})
        cases.append(case)
    return cases


def _writer(op: str) -> str:
    base = op.split("-")[0]
    if "." in base:
        return f"podstage.core.{base}"
    if base == "carry_prefixes":
        return "podstage.core.prefixmove.carry_prefixes"
    return f"podstage.core.prefixmove.{base}"

