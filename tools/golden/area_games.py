"""Game areas: game_mounts (mount rows, merge and pressure-vessel lists)
and manifest (sessionfiles.write_session_files)."""

from __future__ import annotations

import os
from pathlib import Path

from fixtures import EPOCH, FIX, Case
from steamfix import HOST_HOME, HOST_STEAM, SANDBOX, block, config_vdf

_G = f"{FIX}/games"

_MOUNT_ENTRIES = [
    {"id": "example-game", "name": "Example Game", "target": f"{_G}/Example Game/game.exe"},
    {"id": "example-game", "name": "Example Game", "target": f"{_G}/Example Game/game.exe",
     "prefix_per_sandbox": True},
    {"id": "example-game", "name": "Example Game", "target": f"{_G}/Example Game/bin/game.exe",
     "workdir": f"{_G}/Example Game", "prefix_per_sandbox": True},
    {"id": "demo-racer", "name": "Demo Racer", "target": f"{_G}/Demo Racer/racer.exe",
     "compat_tool": f"{FIX}/tools/proton-custom"},
    {"id": "demo-racer", "name": "Demo Racer", "target": f"{_G}/Demo Racer/racer.exe",
     "compat_tool": "GE-Proton9-20"},
    {"id": "example-game", "name": "Example Game", "target": f"{_G}/Example Game/game.exe",
     "shared_prefix": "~/.local/share/Steam/steamapps/compatdata/4242", "desktop_appid": 4242},
    {"id": "example-game", "name": "Example Game", "target": f"{_G}/Example Game/game.exe",
     "env": {"STEAM_COMPAT_DATA_PATH": f"{FIX}/prefixes/example"}},
    {"id": "sample-quest", "name": "Sample Quest", "kind": "umu",
     "target": f"{_G}/Sample Quest/quest.exe", "prefix": f"{FIX}/prefixes/quest"},
    {"id": "sample-quest", "name": "Sample Quest", "kind": "umu",
     "target": f"{_G}/Sample Quest/quest.exe"},
    {"id": "sample-quest", "name": "Sample Quest", "kind": "umu",
     "target": f"{_G}/Sample Quest/quest.exe", "prefix_per_sandbox": True,
     "umu_legacy_prefix": True},
    {"id": "demo-racer", "name": "Demo Racer", "kind": "native",
     "target": f"{_G}/Demo Racer/racer.sh"},
    {"id": "demo-racer", "name": "Demo Racer", "kind": "native",
     "target": f"{_G}/Demo Racer/racer.sh", "mounts": [f"{FIX}/data-extra", f"{FIX}/saves:rw"]},
    {"id": "demo-racer", "name": "Demo Racer", "kind": "native",
     "target": "~/Games/Demo Racer/racer.sh", "mounts": ["~/Games/shared:rw"]},
    {"id": "demo-racer", "name": "Demo Racer", "kind": "native",
     "target": f"{_G}/Demo Racer/racer.sh", "mounts": ["games/relative"]},
    {"id": "demo-racer", "name": "Demo Racer", "kind": "native",
     "target": f"{_G}/Demo Racer/racer.sh", "mounts": ["/usr/share/demo"]},
    {"id": "demo-racer", "name": "Demo Racer", "kind": "native", "target": "/usr/bin/true"},
    {"id": "demo-racer", "name": "Demo Racer", "target": "racer.exe"},
    {"id": "demo-racer", "name": "Demo Racer",
     "target": "${SANDBOX_HOME}/Games/Demo Racer/racer.exe"},
    {"id": "example-game", "name": "Example Game", "target": f"{_G}/Example:Game/game.exe",
     "prefix_per_sandbox": True},
    {"id": "sample-quest", "name": "Sample Quest", "kind": "native",
     "target": f"{_G}/Sample Quest/bin/quest.sh", "mounts": [f"{_G}/Sample Quest:rw"]},
    {"id": "sample-quest", "name": "Sample Quest", "kind": "native",
     "target": f"{_G}/Sample Quest/bin/quest.sh",
     "mounts": [f"{_G}/Sample Quest", f"{_G}/Sample Quest/saves:rw"]},
]

_MERGES = [
    [],
    [f"{_G}/a", f"{_G}/a"],
    [f"{_G}/a", f"{_G}/a:rw"],
    [f"{_G}/a:rw", f"{_G}/a/b"],
    [f"{_G}/a", f"{_G}/a/b:rw"],
    [f"{_G}/a", f"{_G}/a/b", f"{_G}/ab"],
    [f"{_G}/b", f"{_G}/a", f"{_G}/c:rw", f"{_G}/c/d:rw"],
    [f"{_G}/a/", f"{_G}/a"],
]


def _rows(rows) -> list[dict]:
    return [{"path": str(r.path), "writable": r.writable, "origin": r.origin} for r in rows]


def _opt_str(p) -> str | None:
    return None if p is None else str(p)


def record_game_mounts(env) -> list[Case]:
    gp, sf, c = env.m["gamepaths"], env.m["sessionfiles"], env.m["config"]
    cases = []
    for name, link in (("entries", None), ("entries-home-link", ("player1", Path(HOST_HOME)))):
        env.reset(real=False)
        env.patches.restore()
        if link is not None:
            env.patch(gp, "home_link", lambda link=link: link)
        out = []
        for d in _MOUNT_ENTRIES:
            g = c.GameEntry.from_dict(d)
            rec: dict = {}
            for key, fn in (("rows", gp.game_mount_rows), ("entry_rows", gp.entry_rows)):
                try:
                    rec[key] = _rows(fn(g))
                except ValueError as e:
                    rec[key] = {"error": str(e)}
            rw, ro = sf._pv_lists(g)
            rec.update(pv_rw=rw, pv_ro=ro, prefix_mode=g.prefix_mode(),
                       outside_prefix_dir=_opt_str(gp.outside_prefix_dir(g)),
                       compat_dir=gp.compat_dir(g), prefix_root=gp.prefix_root(g))
            out.append(rec)
        env.patches.restore()
        inputs = (f"{len(_MOUNT_ENTRIES)} game entries; host home {HOST_HOME}; GAMES_DIR "
                  f"{FIX}/data/games, LOCKS_DIR {FIX}/data/locks; no path exists")
        case = Case("game_mounts", name, "podstage.core.gamepaths.game_mount_rows",
                    inputs + ("; the host home has the /home link player1 -> "
                              f"{HOST_HOME} (gamepaths.home_link)" if link else ""),
                    ids=["F-GAM-05", "R-GAM-13", "R-GRN-02"],
                    notes=["also entry_rows, sessionfiles._pv_lists, prefix_mode, "
                           "outside_prefix_dir, compat_dir and prefix_root per entry"])
        case.put_json("input/args.json", {
            "host_home": HOST_HOME, "home_link": [link[0], str(link[1])] if link else None,
            "games_dir": f"{FIX}/data/games", "locks_dir": f"{FIX}/data/locks",
            "entries": _MOUNT_ENTRIES})
        case.put_json("expected/result.json", out)
        cases.append(case)
    env.reset(real=False)
    merge = Case("game_mounts", "merge", "podstage.core.gamepaths.merge_mounts",
                 f"{len(_MERGES)} extra_mounts lists", ids=["T-GAM-07", "R-GAM-13"])
    merge.put_json("input/args.json", _MERGES)
    merge.put_json("expected/result.json", [gp.merge_mounts(m) for m in _MERGES])
    cases.append(merge)
    return cases


# -- manifest ------------------------------------------------------------------

_PNG = b"\x89PNG\r\n\x1a\n" + bytes(range(16))
_KEPT = [
    {"id": "example-game", "name": "Example Game", "target": f"{_G}/Example Game/game.exe",
     "args": "-windowed --fps 60", "art": {"grid": f"{FIX}/art/example-grid.png",
                                           "hero": f"{FIX}/art/missing.png",
                                           "logo": f"{FIX}/art/logo.gif"},
     "saves": [{"host": "~/Documents/Example Game",
                "sandbox": "${PREFIX}/drive_c/users/steamuser/Documents/Example Game"}],
     "source": "manual"},
    {"id": "demo-racer", "name": "Demo Racer", "kind": "native",
     "target": f"{_G}/Demo Racer/racer.sh", "workdir": f"{_G}/Demo Racer",
     "env": {"DEMO_MODE": "1", "DATA": "${HOST_HOME}/demo"},
     "saves": [{"host": "~/.local/share/demo-racer"}]},
    {"id": "sample-quest", "name": "Sample Quest", "kind": "umu",
     "target": f"{_G}/Sample Quest/quest.exe", "prefix_per_sandbox": True,
     "env": {"PROTONPATH": "GE-Proton", "GAMEID": "umu-1234", "WINEPREFIX": ""}},
    {"id": "example-game-2", "name": "Example Game 2", "target": f"{_G}/Example Game 2/game.exe",
     "shared_prefix": f"{HOST_STEAM}/steamapps/compatdata/4242", "desktop_appid": 4242,
     "compat_tool": "proton_experimental",
     "own_files": [f"{_G}/Example Game 2/settings.ini"]},
    {"id": "demo-racer-2", "name": "Demo Racer 2", "target": f"{_G}/Demo Racer 2/racer.exe",
     "compat_tool": f"{FIX}/tools/proton-custom", "save_sync": False,
     "saves": [{"host": "~/demo2"}]},
    {"id": "sample-quest-2", "name": "Sample Quest 2", "kind": "umu",
     "target": f"{_G}/Sample Quest 2/quest.exe", "prefix": f"{FIX}/prefixes/quest",
     "args": "--name 'unbalanced", "compat_tool": "GE-Proton9-20",
     "saves": [{"host": "${PREFIX}/drive_c/saves"}]},
]
_LEFT = {"id": "left-game", "name": "Left Game", "kind": "native",
         "target": f"{_G}/Left Game/run.sh"}


def record_manifest(env) -> list[Case]:
    sf, c, pl = env.m["sessionfiles"], env.m["config"], env.m["prefixlock"]
    env.reset(real=True)
    w = env.root.write
    w(f"{FIX}/art/example-grid.png", _PNG)
    w(f"{FIX}/art/logo.gif", b"GIF89a")
    w(f"{HOST_STEAM}/config/config.vdf", config_vdf(block([("0", "GE-Proton9-20", "75")])))
    w(f"{HOST_STEAM}/compatibilitytools.d/GE-Proton9-20/proton", "#!/bin/sh\n", mode=0o755)
    env.root.mkdir(f"{HOST_STEAM}/steamapps")
    w(f"{SANDBOX}/.local/share/podstage/launchers/stale.sh", "#!/bin/sh\n", mode=0o755)
    w(f"{SANDBOX}/.local/share/podstage/launchers/notes.txt", "kept\n")
    w(f"{SANDBOX}/.local/share/podstage/art/old-grid.png", _PNG)
    kept = [c.GameEntry.from_dict(env.root.with_real_art(d)) for d in _KEPT]
    left = c.GameEntry.from_dict(_LEFT)
    sc = c.SessionConfig(name="stream-a", games=kept + [left], autostart_game="example-game")
    case = Case("manifest", "six-games", "podstage.core.sessionfiles.write_session_files",
                "six kept games of every kind and prefix mode plus one left out; sandbox "
                "stream-a; started = the recorder's clock; language de; guide hold 3000",
                ids=["F-GAM-09", "R-GRN-02", "F-SAV-10", "F-GRN-06"],
                notes=["run.py and savesync.py (copies of the Python runner and engine) are "
                       "left out of the expected tree",
                       "lock names are the ones derived from the /fix spelling"])
    real_locks = {g.id: pl.lock_file(g) for g in kept + [left]}
    env.paths(real=False)
    for g in kept + [left]:
        fixed = pl.lock_file(g)
        if real_locks[g.id] is not None and fixed is not None:
            case.rewrite(real_locks[g.id].name, fixed.name)
    env.paths(real=True)
    case.put_tree("input", env.root, [f"{FIX}/art", f"{FIX}/home", f"{FIX}/sessions"], mtimes=True)
    case.put_json("input/args.json", {
        "home": SANDBOX, "host_home": HOST_HOME, "data_dir": f"{FIX}/data",
        "sandbox": "stream-a", "autostart_game": "example-game", "kept": _KEPT,
        "left_out": {"left-game": "the prefix is in use on the desktop"},
        "left_out_entry": _LEFT, "started": EPOCH, "language": "de", "guide_hold_ms": 3000})
    lines = sf.write_session_files(env.fix(SANDBOX), sc, kept,
                                   {"left-game": "the prefix is in use on the desktop"},
                                   started=EPOCH, language="de", guide_hold_ms=3000)
    for name in ("run.py", "savesync.py"):
        os.unlink(env.fix(f"{SANDBOX}/.local/share/podstage/{name}"))
    case.put_tree("expected", env.root, [f"{SANDBOX}/.local/share/podstage", f"{FIX}/data"],
                  mtimes=False)
    case.put_json("expected/result.json", {"lines": lines})
    return [case]
