"""Steam-side areas: vdf_splice (CompatToolMapping mirror, default and
set), shortcuts (steamsync.sync) and provision (provisioner.ensure_all)."""

from __future__ import annotations

import dataclasses
from pathlib import Path

from fixtures import FIX, Case
from steamfix import (ACCOUNT, HOST_STEAM, SANDBOX, SB_STEAM, block, config_vdf,
                      libraryfolders, loginusers, manifest)

_HOST_CFG = f"{HOST_STEAM}/config/config.vdf"
_SB_CFG = f"{SB_STEAM}/config/config.vdf"
_BASELINE = f"{SANDBOX}/.cache/podstage/compat-baseline.vdf"
_GE = "GE-Proton9-20"
_EXP = "proton_experimental"


def _host_tools(env, names=(_GE,)) -> None:
    for n in names:
        env.root.write(f"{HOST_STEAM}/compatibilitytools.d/{n}/proton", "#!/bin/sh\n",
                       mode=0o755)
        env.root.link(f"{SB_STEAM}/compatibilitytools.d/{n}",
                      f"{HOST_STEAM}/compatibilitytools.d/{n}")


def _crlf(s: str) -> str:
    return s.replace("\n", "\r\n")


_HOST_BLOCK = block([("0", _EXP, "75"), ("1001", _GE, "250"), ("1002", "GE-Proton8-1", "250")])

# name -> (host config.vdf or None, sandbox config.vdf, baseline or None, description)
_SPLICE = {
    "tabs": (config_vdf(_HOST_BLOCK), config_vdf(block([("0", _EXP, "75")])), None,
             "host block with a usable custom tool, a missing one and the default; "
             "sandbox block with the default only; no baseline"),
    "crlf": (_crlf(config_vdf(_HOST_BLOCK)),
             _crlf(config_vdf(block([("0", _EXP, "75"), ("1003", "proton_9", "250")]))),
             None, "both files with CRLF line ends; the sandbox holds a session entry"),
    "first-mirror": (config_vdf(_HOST_BLOCK), config_vdf(), None,
                     "sandbox config.vdf without CompatToolMapping"),
    "nested": (
        config_vdf(block([("0", _EXP, "75"), ("1001", _EXP, "250")]),
                   before='\t\t\t\t"Accounts"\n\t\t\t\t{\n\t\t\t\t\t"player1"\n\t\t\t\t\t{\n'
                          '\t\t\t\t\t\t"SteamID"\t\t"1"\n\t\t\t\t\t}\n\t\t\t\t}\n'),
        config_vdf(block([("0", _EXP, "75"), ("1001", _GE, "250"), ("1003", "proton_9", "250")]),
                   after='\t\t\t\t"ShaderCacheManager"\n\t\t\t\t{\n\t\t\t\t\t"HasCurrentBucket"'
                         '\t\t"1"\n\t\t\t\t}\n'),
        "\t\t\t\t" + block([("0", _EXP, "75"), ("1001", _GE, "250")]).lstrip("\t"),
        "nested sections around the blocks; baseline = the host block before the host "
        "changed 1001; the session added 1003"),
    "missing-block": (config_vdf(), config_vdf(), None,
                      "neither side has CompatToolMapping"),
    "foreign-entries": (
        config_vdf(_HOST_BLOCK),
        config_vdf(block([("0", _EXP, "75"), ("1001", "GE-Proton7-55", "250"),
                          ("4001", "Custom-Tool", "250")]),
                   after='\t\t\t\t"CompatToolMappingNote"\t\t"x"\n'),
        "\t\t\t\t" + block([("0", _EXP, "75"), ("1001", _GE, "250")]).lstrip("\t"),
        "session entries naming tools the sandbox lacks, a key that starts like the "
        "block after it"),
    "unparsable": ('"InstallConfigStore"\n{\n\t"Software"\n\t{\n\t\t"CompatToolMapping"\n'
                   '\t\t{\n\t\t\t"0"\n\t\t\t{\n', '"InstallConfigStore"\n{\n}\n', None,
                   "host block without closing braces; sandbox without a Steam section"),
}

# name -> (sandbox config.vdf, wanted, drop, description)
_SET = {
    "set-add-replace-drop": (
        config_vdf(block([("0", _EXP, "75"), ("1001", "proton_9", "250"),
                          ("1003", _GE, "250")])),
        {"1001": _GE, "2001": _EXP}, ["1003"],
        "replace 1001, add 2001, drop 1003"),
    "set-without-block": (config_vdf(), {"2001": _GE}, [],
                          "no block yet: the default goes in first"),
    "set-unchanged": (config_vdf(block([("0", _EXP, "75"), ("2001", _GE, "250")])),
                      {"2001": _GE}, ["9999"], "wanted equals the file, drop names no entry"),
}


def record_vdf_splice(env) -> list[Case]:
    pv = env.m["provisioner"]
    cases = []
    for name, (host, sb, base, desc) in _SPLICE.items():
        env.reset(real=True)
        env.root.write(_HOST_CFG, host)
        env.root.write(_SB_CFG, sb)
        if base is not None:
            env.root.write(_BASELINE, base)
        _host_tools(env)
        case = Case("vdf_splice", name, "podstage.core.provisioner.mirror_compat_mappings",
                    desc + "; then ensure_compat_default and default_compat_tool",
                    ids=["R-PRV-05", "R-PRV-07", "R-PRV-08", "F-PRV-05", "T-PRV-02"])
        case.put_tree("input", env.root, [f"{FIX}/home", f"{FIX}/sessions"], mtimes=False)
        case.put_json("input/args.json", {"home": SANDBOX, "steam_root": HOST_STEAM})
        home, root = env.fix(SANDBOX), env.fix(HOST_STEAM)
        mirror = pv.mirror_compat_mappings(home, root)
        default = pv.ensure_compat_default(home)
        case.put_tree("expected", env.root, [f"{SB_STEAM}/config", f"{SANDBOX}/.cache"],
                      mtimes=False)
        case.put_json("expected/result.json", {
            "mirror": dataclasses.asdict(mirror), "compat_default_set": default,
            "default_compat_tool": pv.default_compat_tool(home)})
        cases.append(case)
    for name, (sb, wanted, drop, desc) in _SET.items():
        env.reset(real=True)
        env.root.write(_SB_CFG, sb)
        _host_tools(env)
        case = Case("vdf_splice", name, "podstage.core.provisioner.set_compat_mappings",
                    desc, ids=["F-GAM-08", "R-GAM-20"])
        case.put_tree("input", env.root, [f"{FIX}/sessions"], mtimes=False)
        case.put_json("input/args.json", {"home": SANDBOX, "wanted": wanted, "drop": drop})
        changed = pv.set_compat_mappings(env.fix(SANDBOX), dict(wanted), set(drop))
        case.put_tree("expected", env.root, [f"{SB_STEAM}/config"], mtimes=False)
        case.put_json("expected/result.json", {"changed": changed})
        cases.append(case)
    return cases


# -- shortcuts -----------------------------------------------------------------

_USER = f"{SB_STEAM}/userdata/{ACCOUNT}"
_PNG = b"\x89PNG\r\n\x1a\n" + bytes(range(24))
_GAMES = [
    {"id": "example-game", "name": "Example Game", "kind": "proton",
     "target": f"{FIX}/games/Example Game/game.exe", "args": "-windowed",
     "art": {"grid": f"{FIX}/art/example-grid.png", "icon": f"{FIX}/art/example-icon.png"}},
    {"id": "demo-racer", "name": "Demo Racer", "kind": "native",
     "target": f"{FIX}/games/Demo Racer/racer.sh", "workdir": f"{FIX}/games/Demo Racer"},
    {"id": "sample-quest", "name": "Sample Quest", "kind": "umu",
     "target": f"{FIX}/games/Sample Quest/quest.exe", "prefix_per_sandbox": True},
]


def _shortcut_fixture(env, bv, gp, c, *, old: bool) -> None:
    env.root.write(f"{SB_STEAM}/config/loginusers.vdf", loginusers())
    env.root.mkdir(f"{_USER}/config")
    env.root.write(f"{SB_STEAM}/config/config.vdf", config_vdf())
    env.root.write(f"{HOST_STEAM}/config/config.vdf", config_vdf(block([("0", _GE, "75")])))
    env.root.mkdir(f"{HOST_STEAM}/steamapps")
    _host_tools(env)
    env.root.write(f"{FIX}/art/example-grid.png", _PNG)
    env.root.write(f"{FIX}/art/example-icon.png", _PNG[:12])
    if not old:
        return
    racer_old = c.GameEntry.from_dict({**_GAMES[1], "name": "Demo Racer Old"})
    gone = gp.shortcut_appid(c.GameEntry.from_dict(
        {"id": "removed", "name": "Removed Game", "kind": "native", "target": "/x"}))
    ex = c.GameEntry.from_dict(_GAMES[0])
    shortcuts = {"shortcuts": {
        "0": {"appid": 0x9ABCDEF0, "appname": "Demo Racer", "Exe": '"/usr/bin/true"',
              "StartDir": '"/usr/bin"', "icon": "", "LaunchOptions": "", "IsHidden": 0,
              "Scale": bv.Float32(1.5), "Wide": bv.UInt64(2**40 + 7),
              "Signed": bv.Int64(-3), "tags": {"0": "favorite"}},
        "1": {"appid": gp.shortcut_appid(ex), "appname": "Example Game",
              "Exe": gp.shortcut_exe(ex), "StartDir": '"/old"', "icon": "",
              "LaunchOptions": "", "LastPlayTime": 981000000, "AllowOverlay": 0,
              "tags": {"0": "podstage", "1": "favorite"}},
        "2": {"appid": gone, "appname": "Removed Game", "Exe": '"/x"', "tags": {"0": "podstage"}},
        "3": {"appid": gp.shortcut_appid(racer_old), "appname": "Demo Racer Old",
              "Exe": gp.shortcut_exe(racer_old), "tags": {"0": "podstage"}},
    }}
    env.root.write(f"{_USER}/config/shortcuts.vdf", bv.dumps(shortcuts))
    env.root.write(f"{_USER}/config/grid/{gone}p.png", _PNG)
    env.root.write(f"{_USER}/config/grid/{gone}_hero.jpg", b"jpg")
    env.root.write(f"{_USER}/config/grid/{gp.shortcut_appid(ex)}_logo.png", _PNG)
    env.root.write(f"{SB_STEAM}/config/config.vdf",
                   config_vdf(block([("0", _EXP, "75"), (str(gone), _GE, "250")])))
    stamp_ex = c.GameEntry.from_dict(_GAMES[0])
    own = f"{SB_STEAM}/steamapps/compatdata/{gp.shortcut_appid(stamp_ex)}"
    env.root.write(f"{own}/pfx/system.reg", "WINE REGISTRY Version 2\n")
    env.root.write(f"{own}/pfx.lock", "")
    env.root.write(f"{SANDBOX}/.local/share/podstage/own-prefix-stamps.json",
                   '{"sample-quest": {"prefix": "/x", "stamp": null}, '
                   '"left-out": {"prefix": "/y", "stamp": 5}}')


_SHORTCUT_CASES = {
    "fresh": ("no shortcuts.vdf yet; three games, one proton unpinned with art", False,
              _GAMES),
    "foreign-and-update": (
        "a foreign shortcut, a podstage one to update, one to remove (art and "
        "mapping go), a renamed one; one game pinned to a shared custom tool and one "
        "to an absolute path", True,
        [{**_GAMES[0], "compat_tool": _GE}, _GAMES[1], _GAMES[2],
         {"id": "demo-racer-2", "name": "Demo Racer 2", "kind": "proton",
          "target": f"{FIX}/games/Demo Racer 2/racer.exe",
          "compat_tool": f"{FIX}/tools/proton-custom"}]),
    "no-login": ("no loginusers.vdf: nothing written", None, _GAMES),
    "unreadable": ("shortcuts.vdf is not binary KeyValues: left as it is", "bad", _GAMES),
}


def record_shortcuts(env) -> list[Case]:
    ss, bv, gp, c = env.m["steamsync"], env.m["binvdf"], env.m["gamepaths"], env.m["config"]
    cases = []
    for name, (desc, mode, games) in _SHORTCUT_CASES.items():
        env.reset(real=True)
        if mode is None:
            env.root.mkdir(f"{SB_STEAM}/config")
        else:
            _shortcut_fixture(env, bv, gp, c, old=mode is True)
        if mode == "bad":
            env.root.write(f"{_USER}/config/shortcuts.vdf", b"\x00shortcuts\x00\x00\x01")
        case = Case("shortcuts", name, "podstage.core.steamsync.sync", desc,
                    ids=["F-GAM-08", "R-GAM-20", "T-GAM-08", "T-GAM-10"])
        case.put_tree("input", env.root, [f"{FIX}/home", f"{FIX}/sessions", f"{FIX}/art"],
                      mtimes=True)
        case.put_json("input/args.json", {"home": SANDBOX, "host_home": f"{FIX}/home/player1",
                                          "games_dir": f"{FIX}/data/games", "games": games})
        res = ss.sync(env.fix(SANDBOX),
                      [c.GameEntry.from_dict(env.root.with_real_art(g)) for g in games])
        case.put_tree("expected", env.root, [f"{FIX}/sessions"], mtimes=False)
        case.put_json("expected/result.json", dataclasses.asdict(res))
        cases.append(case)
    return cases


# -- provision -----------------------------------------------------------------

_LIB_A = f"{FIX}/lib-a"
_APPS = [  # (appid, name, installdir, library, buildid, depots, files present)
    (1001, "Example Game", "Example Game", HOST_STEAM, 100, None, True),
    (1002, "Demo Racer", "Demo Racer", _LIB_A, 200, None, True),
    (1003, "Sample Quest", "Sample Quest", _LIB_A, 300, {"1004": "111"}, True),
    (1004, "Sample Quest Demo", "Sample Quest Demo", _LIB_A, 10, None, False),
    (1493710, "Proton Experimental", "Proton - Experimental", HOST_STEAM, 9, None, True),
]


def _provision_host(env) -> None:
    w = env.root.write
    w(f"{HOST_STEAM}/steamapps/libraryfolders.vdf", libraryfolders([HOST_STEAM, _LIB_A]))
    for app, name, inst, lib, build, depots, files in _APPS:
        w(f"{lib}/steamapps/appmanifest_{app}.acf", manifest(app, name, inst, build,
                                                            depots=depots))
        if files:
            w(f"{lib}/steamapps/common/{inst}/data.bin", inst.encode())
    w(f"{HOST_STEAM}/config/config.vdf", config_vdf(_HOST_BLOCK))
    w(f"{HOST_STEAM}/compatibilitytools.d/{_GE}/proton", "#!/bin/sh\n", mode=0o755)
    env.root.mkdir(f"{HOST_STEAM}/compatibilitytools.d/GE-Proton8-1-broken.tmp")
    w(f"{HOST_STEAM}/compatibilitytools.d/readme.txt", "not a tool\n")


def _upper(env, lib: str) -> str:
    c = env.m["config"]
    upper, _ = c.overlay_dirs(env.fix(SANDBOX), env.fix(f"{lib}/steamapps"))
    return env.root.spell(upper)


def _provision_earlier(env) -> None:
    w, sa = env.root.write, f"{SB_STEAM}/steamapps"
    w(f"{sa}/appmanifest_1001.acf", manifest(1001, "Example Game", "Example Game", 105))
    env.root.link(f"{sa}/common/Example Game", f"{HOST_STEAM}/steamapps/common/Example Game")
    w(f"{sa}/appmanifest_1002.acf", manifest(1002, "Demo Racer", "Demo Racer", 190))
    env.root.link(f"{sa}/common/Demo Racer", f"{FIX}/old-lib/steamapps/common/Demo Racer")
    w(f"{sa}/appmanifest_1003.acf", manifest(1003, "Sample Quest", "Sample Quest", 300,
                                             flags=1026, depots={"1004": "99"}))
    env.root.link(f"{sa}/common/Sample Quest", f"{_LIB_A}/steamapps/common/Sample Quest")
    w(f"{sa}/appmanifest_1005.acf", manifest(1005, "Old Game", "Old Game", 1))
    env.root.link(f"{sa}/common/Old Game", f"{_LIB_A}/steamapps/common/Old Game")
    w(f"{sa}/appmanifest_1006.acf", manifest(1006, "Own Install", "Own Install", 1))
    w(f"{sa}/common/Own Install/own.bin", b"own")
    w(f"{sa}/compatdata/1001/pfx/user.reg", "WINE REGISTRY Version 2\n")
    for d in ("1001", "1002", "9999"):
        w(f"{sa}/downloading/{d}/chunk.bin", d.encode())
    w(f"{sa}/downloading/depot_1004.delta", b"delta")
    upper = _upper(env, _LIB_A)
    for inst in ("Demo Racer", "Sample Quest", "Old Game"):
        w(f"{upper}/common/{inst}/patched.bin", inst.encode())
    w(f"{_upper(env, HOST_STEAM)}/common/Example Game/patched.bin", b"kept")
    env.root.link(f"{SB_STEAM}/compatibilitytools.d/{_GE}", f"{FIX}/old/{_GE}")
    w(f"{SB_STEAM}/config/config.vdf",
      config_vdf(block([("0", _EXP, "75"), ("1001", _GE, "250"), ("1003", "proton_9", "250")])))
    w(f"{SANDBOX}/.cache/podstage/compat-baseline.vdf",
      "\t\t\t\t" + block([("0", _EXP, "75"), ("1001", _GE, "250")]).lstrip("\t"))


_PROVISION = {
    "fresh": ("sandbox Steam bootstrapped, nothing shared yet", None),
    "fresh-two-apps": ("as fresh, app_ids [1001, 1003]", [1001, 1003]),
    "shared-earlier": ("earlier provisioning: a sandbox-updated manifest, a stale link and "
                       "manifest, a depot update, an app the host uninstalled, an app the "
                       "sandbox installed itself, overlay uppers, download staging, a "
                       "session compat choice", None),
    "not-bootstrapped": ("sandbox HOME without steamapps", None),
}


def record_provision(env) -> list[Case]:
    pv = env.m["provisioner"]
    cases = []
    for name, (desc, app_ids) in _PROVISION.items():
        env.reset(real=True)
        _provision_host(env)
        if name == "not-bootstrapped":
            env.root.mkdir(f"{SANDBOX}")
        else:
            env.root.mkdir(f"{SB_STEAM}/steamapps")
            env.root.write(f"{SB_STEAM}/config/config.vdf", config_vdf())
        if name == "shared-earlier":
            _provision_earlier(env)
        case = Case("provision", name, "podstage.core.provisioner.ensure_all", desc,
                    ids=["F-PRV-04", "F-PRV-05", "F-PRV-06", "R-PRV-02", "R-PRV-05",
                         "R-PRV-07", "R-PRV-08", "T-PRV-01", "T-PRV-02", "R-CFG-16"],
                    notes=["overlay folder names are the ones derived from the /fix "
                           "spelling of the sandbox home and library",
                           "result games sorted; the reference lists them in directory "
                           "order per library"])
        for lib in (HOST_STEAM, _LIB_A):
            real, fixed = _upper(env, lib), _fix_upper(env, lib)
            case.rewrite(real.split("/")[-3], fixed.split("/")[-3])
            case.rewrite(real.split("/")[-2], fixed.split("/")[-2])
        case.put_tree("input", env.root, [f"{FIX}/home", f"{FIX}/sessions", _LIB_A,
                                          f"{FIX}/data"], mtimes=True)
        case.put_json("input/args.json", {"stream_home": SANDBOX, "steam_root": HOST_STEAM,
                                          "app_ids": app_ids, "data_dir": f"{FIX}/data"})
        try:
            res = dataclasses.asdict(pv.ensure_all(env.fix(SANDBOX), env.fix(HOST_STEAM),
                                                   app_ids))
            res["games"] = sorted(res["games"])
        except RuntimeError as e:
            res = {"error": str(e)}
        case.put_tree("expected", env.root, [f"{FIX}/sessions", f"{FIX}/data"], mtimes=False)
        case.put_json("expected/result.json", res)
        cases.append(case)
    return cases


def _fix_upper(env, lib: str) -> str:
    c = env.m["config"]
    upper, _ = c.overlay_dirs(Path(SANDBOX), Path(f"{lib}/steamapps"))
    return str(upper)
