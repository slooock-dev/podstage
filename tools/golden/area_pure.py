"""Areas without a fixture tree, or with a small one: overlay_keys,
appids, slugs, udev, seccomp, mount_rows."""

from __future__ import annotations

import json
import os
from pathlib import Path

from fixtures import FIX, Case

HOME = f"{FIX}/home/player1"
STEAM = f"{HOME}/.local/share/Steam"


# -- overlay_keys --------------------------------------------------------------

_OVERLAY_HOMES = [
    f"{FIX}/sessions/stream-a",
    f"{FIX}/sessions/stream-b",
    f"{FIX}/sessions/stream-c/",
    f"{FIX}/sessions/stream-x/../stream-a",
    f"{FIX}/sessions/Spiele Ä",
]
_OVERLAY_LIBS = [
    f"{FIX}/lib-a/steamapps",
    f"{FIX}/lib-b/SteamLibrary/steamapps",
    f"{STEAM}/steamapps",
    f"{STEAM}/compatibilitytools.d",
    f"{FIX}/lib-a/steamapps/",
    f"{FIX}/games/Example Game",
    f"{FIX}/Bibliothek Ü/steamapps",
    f"{FIX}/extra:mount",
]


def record_overlay_keys(env) -> list[Case]:
    env.reset(real=False)
    c = env.m["config"]
    rows_in, rows_out = [], []
    for home in _OVERLAY_HOMES:
        for lib in _OVERLAY_LIBS:
            upper, work = c.overlay_dirs(Path(home), Path(lib))
            root = c.overlay_root(Path(home))
            rows_in.append({"home": home, "library": lib})
            rows_out.append({"key": root.name, "slot": upper.parent.name,
                             "overlay_root": str(root), "upper": str(upper),
                             "work": str(work)})
    case = Case("overlay_keys", "table", "podstage.config.overlay_dirs",
                "every pair of five sandbox homes and eight library paths; "
                "DATA_DIR is /fix/data; no path exists on disk",
                ids=["R-CFG-16", "F-CFG-11"],
                notes=["home spellings are never created, so resolving one only "
                       "normalises it lexically"])
    case.put_json("input/args.json", {"data_dir": f"{FIX}/data", "rows": rows_in})
    case.put_json("expected/result.json", rows_out)
    return [case]


# -- appids --------------------------------------------------------------------

_RAW_IDS = [
    ("/games/SomeGame/game.exe", "Some Game"),
    ('"/fix/games/Example Game/game.exe"', "Example Game"),
    ('"/fix/games/Demo Racer/racer.exe"', "Demo Racer"),
    ("", ""),
    ("", "Sample Quest"),
    ('"/home/player/.local/share/podstage/launchers/sample-quest.sh"', "Sample Quest"),
]

_ENTRIES = [
    {"id": "example-game", "name": "Example Game", "kind": "proton",
     "target": f"{FIX}/games/Example Game/game.exe"},
    {"id": "example-game", "name": "Example Game", "kind": "proton",
     "target": f"  {FIX}/games/Example Game/game.exe  "},
    {"id": "demo-racer", "name": "Demo Racer", "kind": "proton",
     "target": "~/Games/Demo Racer/racer.exe"},
    {"id": "demo-racer", "name": "Demo Racer", "kind": "proton",
     "target": "${HOST_HOME}/Games/Demo Racer/racer.exe"},
    {"id": "demo-racer", "name": "Demo Racer", "kind": "proton",
     "target": "${SANDBOX_HOME}/Games/Demo Racer/racer.exe"},
    {"id": "sample-quest", "name": "Sample Quest", "kind": "native",
     "target": f"{FIX}/games/Sample Quest/run.sh"},
    {"id": "sample-quest", "name": "Sample Quest", "kind": "native",
     "target": f"{FIX}/games/Sample Quest/other.sh"},
    {"id": "sample-quest", "name": "Sample Quest", "kind": "umu",
     "target": f"{FIX}/games/Sample Quest/quest.exe"},
    {"id": "sample-quest-2", "name": "Sample Quest", "kind": "umu",
     "target": f"{FIX}/games/Sample Quest/quest.exe"},
    {"id": "example-game", "name": "Example Game ", "kind": "proton",
     "target": f"{FIX}/games/Example Game/game.exe"},
    {"id": "example-game", "name": "example game", "kind": "proton",
     "target": f"{FIX}/games/Example Game/game.exe"},
    {"id": "d-mo-racer", "name": "Démo Racer", "kind": "proton",
     "target": f"{FIX}/games/Démo Racer/racer.exe"},
    {"id": "sample-quest", "name": "サンプル クエスト", "kind": "proton",
     "target": f"{FIX}/games/sample/quest.exe"},
    {"id": "example-game", "name": "Example Game \U0001F3AE", "kind": "proton",
     "target": f"{FIX}/games/Example Game/game.exe"},
    {"id": "example-game", "name": "Example Game\u2122", "kind": "native",
     "target": f"{FIX}/games/Example Game/game.sh"},
    {"id": "demo-racer", "name": "Demo Racer", "kind": "proton",
     "target": "racer.exe"},
    {"id": "demo-racer", "name": "Demo Racer", "kind": "proton", "target": ""},
    {"id": "demo-racer", "name": "", "kind": "proton",
     "target": f"{FIX}/games/Demo Racer/racer.exe"},
    {"id": "example-game", "name": "Example Game", "kind": "proton",
     "target": f'{FIX}/games/Example "Quoted"/game.exe'},
    {"id": "example-game", "name": "Example Game", "kind": "proton",
     "target": f"{FIX}/games/Example Game/Game.EXE"},
    {"id": "example-game", "name": "Example Game", "kind": "proton",
     "target": f"{FIX}/games/Example Game/sub/../game.exe"},
    {"id": "x", "name": "Example Game", "kind": "native", "target": "/usr/bin/true"},
    {"id": "a-very-long-id-for-the-example-game-entry-with-many-words",
     "name": "Example Game", "kind": "umu", "target": "game.exe"},
    {"id": "sample-quest", "name": "Sample\tQuest", "kind": "proton",
     "target": f"{FIX}/games/Sample Quest/quest.exe"},
]


def record_appids(env) -> list[Case]:
    env.reset(real=False)
    gp, bv, c = env.m["gamepaths"], env.m["binvdf"], env.m["config"]
    raw_out = []
    for exe, name in _RAW_IDS:
        n = bv.shortcut_id(exe, name)
        raw_out.append({"appid": n})
    raw = Case("appids", "shortcut-id", "podstage.core.binvdf.shortcut_id",
               "six (exe, name) string pairs, exe as Steam stores it",
               ids=["F-GAM-03", "T-GAM-01"])
    raw.put_json("input/args.json", [{"exe": e, "name": n} for e, n in _RAW_IDS])
    raw.put_json("expected/result.json", raw_out)
    out = []
    for d in _ENTRIES:
        g = c.GameEntry.from_dict(d)
        out.append({"exe": gp.shortcut_exe(g), "appid": gp.shortcut_appid(g),
                    "game_id64": gp.game_id64(g), "stub": gp.stub_path(g)})
    entries = Case("appids", "entries", "podstage.core.gamepaths.shortcut_appid",
                   f"{len(_ENTRIES)} game entries (id, name, kind, target); host home "
                   f"{HOME}; also shortcut_exe, game_id64 and stub_path",
                   ids=["F-GAM-03", "T-GAM-01", "R-GAM-02", "T-GAM-02"])
    entries.put_json("input/args.json", {"host_home": HOME, "entries": _ENTRIES})
    entries.put_json("expected/result.json", out)
    return [raw, entries]


# -- slugs ---------------------------------------------------------------------

_SLUGS = [
    ("Example Game", []), ("Demo Racer", []), ("Sample Quest", []),
    ("Example Game", ["example-game"]), ("Example Game", ["example-game", "example-game-2"]),
    ("Example Game", ["example-game-2"]), ("", []), ("   ", []), ("!!!", []),
    ("", ["game"]), ("", ["game", "game-2", "game-3"]), ("Ünïcode Game", []),
    ("Démo Racer", []), ("サンプル", []), ("サンプル", ["game"]),
    ("Example Game \U0001F3AE", []), ("Example\u200eGame", []), ("  Demo  Racer  ", []),
    ("Demo_Racer", []), ("Demo-Racer", []), ("--Demo--Racer--", []),
    ("Sample Quest 2", []), ("Sample Quest II: Part 3", []), ("SAMPLE QUEST", []),
    ("x" * 60, []), ("Example Game " + "word " * 12, []),
    ("a" * 55 + " b", []), ("Demo Racer", ["demo-racer", "demo-racer-3"]),
    ("Sample.Quest", []), ("Example Game", ["Example Game"]),
]


def record_slugs(env) -> list[Case]:
    env.reset(real=False)
    c = env.m["config"]
    rows = [{"name": n, "taken": t} for n, t in _SLUGS]
    case = Case("slugs", "table", "podstage.config.game_slug",
                f"{len(rows)} (name, taken ids) pairs, non-ASCII and over-long names "
                "included", ids=["T-GAM-05"])
    case.put_json("input/args.json", rows)
    case.put_json("expected/result.json",
                  [c.game_slug(n, frozenset(t)) for n, t in _SLUGS])
    return [case]


# -- udev ----------------------------------------------------------------------

def record_udev(env) -> list[Case]:
    env.reset(real=True)
    ud = env.m["udev"]
    staged = ud.stage()
    case = Case("udev", "player1", "podstage.core.udev.stage",
                "user player1; staging folder /fix/data/setup; also install_shell "
                "and install_commands on the staged files",
                ids=["F-SET-01", "R-SET-05"],
                notes=["99-podstage-virtual-inputs.rules is a byte copy of "
                       "host/99-podstage-virtual-inputs.rules at the SOURCE commit "
                       "(udev.STATIC_SRC); the other two files are generated"])
    case.put_json("input/args.json", {"user": "player1", "staging": f"{FIX}/data/setup"})
    case.put_tree("expected", env.root, [f"{FIX}/data/setup"], mtimes=False)
    case.put_json("expected/result.json", {
        "staged": {k: str(v) for k, v in staged.items()},
        "install_shell": ud.install_shell(staged),
        "install_commands": ud.install_commands(staged),
        "owner_rule_text": ud.owner_rule_text("player1")})
    return [case]


# -- seccomp -------------------------------------------------------------------

_CAPS_RULE = {"names": ["kcmp", "process_vm_readv", "process_vm_writev", "ptrace"],
              "action": "SCMP_ACT_ALLOW", "includes": {"caps": ["CAP_SYS_PTRACE"]}}
_PROFILES = {
    "default-shape": {
        "defaultAction": "SCMP_ACT_ERRNO", "defaultErrnoRet": 38,
        "archMap": [{"architecture": "SCMP_ARCH_X86_64",
                     "subArchitectures": ["SCMP_ARCH_X86", "SCMP_ARCH_X32"]}],
        "syscalls": [
            {"names": ["read", "write", "openat", "close"], "action": "SCMP_ACT_ALLOW"},
            _CAPS_RULE,
            {"names": ["personality"], "action": "SCMP_ACT_ALLOW",
             "args": [{"index": 0, "value": 0, "valueTwo": 0, "op": "SCMP_CMP_EQ"}]},
        ]},
    "kcmp-alone": {
        "defaultAction": "SCMP_ACT_ERRNO",
        "syscalls": [{"names": ["kcmp"], "action": "SCMP_ACT_ALLOW",
                      "includes": {"caps": ["CAP_SYS_PTRACE"]}},
                     {"names": ["getpid"], "action": "SCMP_ACT_ALLOW"}]},
    "kcmp-twice": {
        "defaultAction": "SCMP_ACT_ERRNO",
        "syscalls": [{"names": ["kcmp", "getpid"], "action": "SCMP_ACT_ALLOW"},
                     {"names": ["kcmp"], "action": "SCMP_ACT_ERRNO",
                      "excludes": {"caps": ["CAP_SYS_PTRACE"]}}]},
    "no-syscalls": {"defaultAction": "SCMP_ACT_ALLOW"},
    "rule-without-names": {
        "defaultAction": "SCMP_ACT_ERRNO",
        "syscalls": [{"action": "SCMP_ACT_ALLOW"}, {"names": [], "action": "SCMP_ACT_LOG"},
                     {"names": ["getpid", "kcmp"], "action": "SCMP_ACT_ALLOW"}]},
    "unicode-and-order": {
        "z": "letzte", "a": {"y": 1, "b": [3, 2, 1]}, "defaultAction": "SCMP_ACT_ERRNO",
        "syscalls": [{"names": ["write"], "action": "SCMP_ACT_ALLOW", "comment": "Grüße"}]},
}


_SECCOMP_ARGS = {"default_profile": f"{FIX}/share/containers/seccomp.json",
                 "profile": f"{FIX}/data/runtime/seccomp-kcmp.json"}


def record_seccomp(env) -> list[Case]:
    rt = env.m["runtime"]
    cases = []
    for name, profile in _PROFILES.items():
        env.reset(real=True)
        src = env.root.write(f"{FIX}/share/containers/seccomp.json",
                             json.dumps(profile, indent=2) + "\n")
        env.patch(rt, "podman_seccomp_default", lambda src=src: src)
        got = rt.ensure_seccomp_profile()
        case = Case("seccomp", name, "podstage.core.runtime.ensure_seccomp_profile",
                    "podman's default profile given as input/tree (the function reads "
                    "it); writes the derived profile to /fix/data/runtime/seccomp-kcmp.json",
                    ids=["R-RUN-17", "T-RUN-16"])
        case.put_tree("input", env.root, [f"{FIX}/share"], mtimes=False)
        case.put_json("input/args.json", _SECCOMP_ARGS)
        case.put_tree("expected", env.root, [f"{FIX}/data/runtime"], mtimes=False)
        case.put_json("expected/result.json", {"returned": str(got) if got else None})
        cases.append(case)
    env.reset(real=True)
    env.root.write(f"{FIX}/share/containers/seccomp.json", "{not json\n")
    env.patch(rt, "podman_seccomp_default",
              lambda: env.fix(f"{FIX}/share/containers/seccomp.json"))
    got = rt.ensure_seccomp_profile()
    bad = Case("seccomp", "unparsable", "podstage.core.runtime.ensure_seccomp_profile",
               "a default profile that is not JSON: nothing is written",
               ids=["R-RUN-17"])
    bad.put_tree("input", env.root, [f"{FIX}/share"], mtimes=False)
    bad.put_json("input/args.json", _SECCOMP_ARGS)
    bad.put_tree("expected", env.root, [f"{FIX}/data/runtime"], mtimes=False)
    bad.put_json("expected/result.json", {"returned": str(got) if got else None})
    cases.append(bad)
    return cases


# -- mount_rows ----------------------------------------------------------------

_FULL = {"full_dev": True, "needs_kcmp": True, "nested_procfs": True}
_NARROW = {"full_dev": False, "needs_kcmp": False, "nested_procfs": False}
_LIBS = [f"{FIX}/lib-a/steamapps", f"{FIX}/lib-b/SteamLibrary/steamapps",
         f"{STEAM}/compatibilitytools.d"]
_EXTRA = [f"{FIX}/games/Example Game", f"{FIX}/launchers/tool:rw"]
_BINDS = [[f"{FIX}/run/podstage-saves/stream-a", "/run/podstage-saves"],
          [f"{FIX}/data/runtime/home-root", "/home"]]
_ELF32 = b"\x7fELF\x01" + bytes(11)
_ELF64 = b"\x7fELF\x02" + bytes(11)

_MOUNT_CASES = [
    ("full-dev-amd", "amd", _FULL, dict(library_rw=False, extra=_EXTRA, binds=_BINDS,
                                        ntsync=True)),
    ("full-dev-intel-library-rw", "intel", _FULL, dict(library_rw=True, extra=[],
                                                       binds=[], ntsync=False)),
    ("full-dev-nvidia-cdi", "nvidia", _FULL, dict(library_rw=False, extra=_EXTRA,
                                                  binds=_BINDS, ntsync=True, cdi=True,
                                                  nvidia_files=True)),
    ("full-dev-nvidia-library-rw", "nvidia", _FULL, dict(library_rw=True, extra=[],
                                                         binds=[], ntsync=False)),
    ("full-dev-amd-input-mirror", "amd", _FULL, dict(
        library_rw=False, extra=[], binds=[], ntsync=False,
        env={"PS_GAMEPAD_RECONNECT": "enabled"})),
    ("narrow-dev-amd", "amd", _NARROW, dict(library_rw=False, extra=_EXTRA,
                                            binds=_BINDS, ntsync=True)),
    ("narrow-dev-nvidia", "nvidia", _NARROW, dict(library_rw=False, extra=[], binds=[],
                                                  ntsync=False, cdi=True,
                                                  nvidia_files=True)),
    ("narrow-dev-intel-input-mirror", "intel", _NARROW, dict(
        library_rw=True, extra=_EXTRA, binds=[], ntsync=True,
        env={"PS_GAMEPAD_RECONNECT": "enabled"})),
    ("narrow-dev-uhid", "amd", _NARROW, dict(
        library_rw=False, extra=[], binds=[], ntsync=True,
        env={"PS_GAMEPAD_DS5": "enabled"})),
]


def _nvidia_files(env) -> None:
    w = env.root.write
    w(f"{FIX}/usr/lib32/libGLX_nvidia.so.0", _ELF32)
    w(f"{FIX}/usr/lib32/libEGL_nvidia.so.0", _ELF32)
    w(f"{FIX}/usr/lib32/libnvidia-glcore.so.555.1", b"not an elf")
    w(f"{FIX}/usr/lib/i386-linux-gnu/libnvidia-glcore.so.555.1", _ELF32)
    w(f"{FIX}/usr/lib/i386-linux-gnu/libGLX_nvidia.so.0", _ELF32)
    w(f"{FIX}/usr/lib/libnvidia-tls.so.555.1", _ELF64)
    w(f"{FIX}/usr/lib/libnvidia-eglcore.so.555.1", _ELF32)
    w(f"{FIX}/usr/lib/xorg/modules/extensions/libglxserver_nvidia.so", _ELF64)
    w(f"{FIX}/usr/lib/nvidia/wine/nvngx.dll", b"dll")


def record_mount_rows(env) -> list[Case]:
    rt = env.m["runtime"]
    cases = []
    for name, vendor, spec, o in _MOUNT_CASES:
        env.reset(real=True)
        os.environ["PS_GPU_VENDOR"] = vendor
        if o["ntsync"]:
            env.root.write(f"{FIX}/dev/ntsync", b"", mode=0o666)
        if o.get("cdi"):
            env.root.write(f"{FIX}/data/runtime/cdi/nvidia.yaml", "cdiVersion: 0.5.0\n")
        if o.get("nvidia_files"):
            _nvidia_files(env)
        backend = env.m["backends"].MOONSHINE if spec["full_dev"] else env.m["backends"].SUNSHINE
        opts = rt.RuntimeOptions(
            home_dir=Path(f"{FIX}/sessions/stream-a"), backend=backend.name,
            extra_mounts=list(o["extra"]), library_rw=o["library_rw"],
            binds=[tuple(b) for b in o["binds"]], env=dict(o.get("env", {})),
            client="stream-a", stream_name="stream-a")
        case = Case("mount_rows", name, "podstage.core.runtime.podman_run_args",
                    f"GPU {vendor}; stream spec " + ", ".join(f"{k} {v}" for k, v in
                                                            spec.items())
                    + f"; library_rw {o['library_rw']}; library paths, extra mounts, "
                    "binds and env as in input/args.json; host files as in input/tree",
                    ids=["R-RUN-20", "T-RUN-15", "T-RUN-19", "R-RUN-17", "R-CFG-16"],
                    notes=["expected args: the full list without the -e pairs and "
                           "without the image name"])
        case.put_tree("input", env.root, [f"{FIX}/dev", f"{FIX}/usr", f"{FIX}/data"],
                      mtimes=False)
        args = rt.podman_run_args(opts, [Path(p) for p in _LIBS])
        kept, i = [], 0
        while i < len(args) - 1:          # the last item is the image
            if args[i] == "-e":
                i += 2
                continue
            kept.append(args[i])
            i += 1
        os.environ.pop("PS_GPU_VENDOR", None)
        case.put_json("input/args.json", {
            "gpu_vendor": vendor, "spec": spec, "home_dir": f"{FIX}/sessions/stream-a",
            "library_paths": _LIBS, "library_rw": o["library_rw"],
            "extra_mounts": o["extra"], "binds": o["binds"], "env": o.get("env", {}),
            "data_dir": f"{FIX}/data", "runtime_share_dir": f"{FIX}/run/podstage",
            "ntsync_dev": f"{FIX}/dev/ntsync",
            "nvidia_lib32_dirs": [f"{FIX}/usr/lib32", f"{FIX}/usr/lib/i386-linux-gnu",
                                  f"{FIX}/usr/lib"],
            "glxserver_candidates": [f"{FIX}/usr/lib64/xorg/modules/extensions/"
                                     "libglxserver_nvidia.so",
                                     f"{FIX}/usr/lib/xorg/modules/extensions/"
                                     "libglxserver_nvidia.so"],
            "nvidia_wine_dirs": [f"{FIX}/usr/lib64/nvidia/wine", f"{FIX}/usr/lib/nvidia/wine"]})
        case.put_json("expected/result.json", kept)
        cases.append(case)
    return cases
