"""``podstage game``: non-Steam games per sandbox, and the folder scan."""

from __future__ import annotations

import argparse
import os
import sys
from datetime import datetime
from pathlib import Path

from . import config
from .config import AppConfig, GameEntry, SavePair, SessionConfig
from .core import games, gamescan, sandbox, savesync
from .core.session import Session


def _load() -> AppConfig:
    # Path passed at call time: the default argument is bound at import.
    return AppConfig.load_or_seed(config.CONFIG_FILE)


def _sandbox(cfg: AppConfig, name: str) -> SessionConfig:
    sc = cfg.get(name)
    if sc is None:
        raise SystemExit(f"No sandbox '{name}'. Known: "
                         + ", ".join(s.name for s in cfg.sessions))
    return sc


def _game(sc: SessionConfig, game_id: str) -> GameEntry:
    g = sc.game(game_id)
    if g is None:
        raise SystemExit(f"No game '{game_id}' in '{sc.name}'. Known: "
                         + (", ".join(x.id for x in sc.games) or "none"))
    return g


def _save(cfg: AppConfig, sc: SessionConfig) -> int:
    try:
        sc.validate_games()
        for g in sc.games:
            games.game_mount_rows(g)
    except ValueError as e:
        print(f"not saved: {e}", file=sys.stderr)
        return 1
    cfg.save(config.CONFIG_FILE)
    print("Applied at the next session start.")
    return 0


def _pairs(values: list[str], what: str) -> dict[str, str]:
    out: dict[str, str] = {}
    for v in values:
        key, sep, val = v.partition("=")
        if not sep or not key:
            raise SystemExit(f"{what} must be KEY=VALUE (got {v!r})")
        out[key] = val
    return out


def _host_key(host: str) -> str:
    return os.path.normpath(games.expand(host.strip()))


def _apply_saves(g: GameEntry, add: list[str], remove: list[str]) -> None:
    """``--save HOST[=SANDBOX]`` adds a pair or, for a known host folder,
    replaces its session path in place; an empty SANDBOX takes the default."""
    for value in add:
        host, _, sandbox = value.partition("=")
        host, sandbox = host.strip(), sandbox.strip()
        if not host:
            raise SystemExit(f"--save must be HOST[=SANDBOX] (got {value!r})")
        sandbox = sandbox or games.default_sandbox_path(g, host)
        for pair in g.saves:
            if _host_key(pair.host) == _host_key(host):
                pair.sandbox = sandbox
                break
        else:
            g.saves.append(SavePair(host=host, sandbox=sandbox))
    for host in remove:
        key = _host_key(host)
        g.saves = [p for p in g.saves if _host_key(p.host) != key]


def _apply(g: GameEntry, args: argparse.Namespace, sc: SessionConfig) -> None:
    for field in ("name", "kind", "target", "args", "workdir", "compat_tool",
                  "prefix", "host_lock"):
        value = getattr(args, field, None)
        if value is not None:
            setattr(g, field, value)
    g.env.update(_pairs(args.env or [], "--env"))
    for key in args.unset_env or []:
        g.env.pop(key, None)
    for m in args.mount or []:
        if m not in g.mounts:
            g.mounts.append(m)
    for m in args.unmount or []:
        if m in g.mounts:
            g.mounts.remove(m)
    _apply_saves(g, args.save or [], getattr(args, "unsave", None) or [])
    for slot, path in _pairs(args.art or [], "--art").items():
        if path:
            g.art[slot] = path
        else:
            g.art.pop(slot, None)
    if args.autostart is not None:
        g.autostart = args.autostart
        if g.autostart:
            for other in sc.games:
                if other is not g and other.autostart:
                    other.autostart = False
                    print(f"'{other.id}' no longer starts with the session.")


def cmd_list(args: argparse.Namespace) -> int:
    sc = _sandbox(_load(), args.sandbox)
    if not sc.games:
        print(f"No non-Steam games in '{sc.name}'.")
        return 0
    logged_in = sandbox.steam_logged_in(sc.home_dir())
    for g in sc.games:
        status = games.entry_status(g, logged_in).replace("_", " ")
        print(f"  {g.id:20} {g.kind:7} {status:13} {g.name}  ({g.target})")
        for pair in g.saves:
            print(f"      save: {pair.host} = {pair.sandbox or '(default)'}")
    return 0


def cmd_add(args: argparse.Namespace) -> int:
    cfg = _load()
    sc = _sandbox(cfg, args.sandbox)
    gid = args.id or config.game_slug(args.name, {g.id for g in sc.games})
    g = GameEntry(id=gid, name=args.name, kind=args.kind or "proton",
                  target=args.target)
    sc.games.append(g)
    _apply(g, args, sc)
    rc = _save(cfg, sc)
    if rc == 0:
        print(f"Added '{g.id}' to '{sc.name}'.")
    return rc


def cmd_edit(args: argparse.Namespace) -> int:
    cfg = _load()
    sc = _sandbox(cfg, args.sandbox)
    g = _game(sc, args.game)
    old_id = games.shortcut_appid(g)
    _apply(g, args, sc)
    if games.shortcut_appid(g) != old_id:
        print("The shortcut id changes with this edit: play time and the "
              "Steam Input layout start over; the Proton prefix moves along "
              "at the next session start.")
    return _save(cfg, sc)


def cmd_remove(args: argparse.Namespace) -> int:
    cfg = _load()
    sc = _sandbox(cfg, args.sandbox)
    sc.games.remove(_game(sc, args.game))
    return _save(cfg, sc)


def cmd_copy(args: argparse.Namespace) -> int:
    cfg = _load()
    src = _game(_sandbox(cfg, args.sandbox), args.game)
    dst = _sandbox(cfg, args.to)
    g = GameEntry.from_dict(src.to_dict())
    g.id = config.game_slug(g.id, {x.id for x in dst.games})
    # Only one game may start with a session; the copy never takes it over.
    g.autostart = False
    dst.games.append(g)
    rc = _save(cfg, dst)
    if rc == 0:
        print(f"Copied '{src.id}' to '{dst.name}' as '{g.id}'.")
    return rc


def cmd_scan(args: argparse.Namespace) -> int:
    cfg = _load()
    dirs = [Path(d) for d in (args.dirs or cfg.game_dirs)]
    if not dirs:
        print("No folders to scan: pass some, or add them with "
              "'podstage game dirs add <dir>'.", file=sys.stderr)
        return 1
    sc = _sandbox(cfg, args.sandbox) if args.sandbox else None
    found = [s for s in gamescan.scan(dirs, sc.games if sc else [])
             if args.show_ignored or not s.ignored]
    for i, s in enumerate(found, 1):
        best = s.best
        what = (f"{best.kind:7} {gamescan.home_relative(best.path)}" if best
                else "nothing to start")
        mark = " (already added)" if s.present else ""
        hints = f"  [{', '.join(s.hints())}]" if s.hints() else ""
        print(f"  {i:3}  {s.name}{mark}\n       {what}{hints}")
    if not args.add:
        if found and sc is None:
            print("\nAdd with: podstage game scan --sandbox <name> --add <nr>...")
        elif found:
            print(f"\nAdd with: podstage game scan --sandbox {sc.name} --add <nr>...")
        return 0
    if sc is None:
        print("--add needs --sandbox", file=sys.stderr)
        return 1
    taken = {g.id for g in sc.games}
    for nr in args.add:
        if not 1 <= nr <= len(found):
            print(f"no suggestion {nr}", file=sys.stderr)
            return 1
        s = found[nr - 1]
        if s.present or s.ignored:
            print(f"skipped {nr} ({s.name}): "
                  + ("already added" if s.present else "nothing to start"))
            continue
        g = s.to_entry(taken)
        taken.add(g.id)
        sc.games.append(g)
        print(f"added {nr}: {g.name} as '{g.id}'")
    return _save(cfg, sc)


def cmd_dirs(args: argparse.Namespace) -> int:
    cfg = _load()
    if args.dirs_action == "list":
        for d in cfg.game_dirs:
            print(f"  {d}")
        return 0
    d = gamescan.home_relative(Path(args.dir).expanduser().resolve())
    if args.dirs_action == "add":
        if d not in cfg.game_dirs:
            cfg.game_dirs.append(d)
    elif d in cfg.game_dirs:
        cfg.game_dirs.remove(d)
    else:
        print(f"{d} is not in the list", file=sys.stderr)
        return 1
    cfg.save(config.CONFIG_FILE)
    return 0


def _when(ts: float | None) -> str:
    return datetime.fromtimestamp(ts).strftime("%Y-%m-%d %H:%M") if ts else "never"


def _print_saves(sc: SessionConfig, g: GameEntry) -> None:
    vault = config.saves_vault(sc.name, g.id)
    st = savesync.status(vault)
    print(f"{g.name} ({g.id}) in '{sc.name}': {st['status']}, "
          f"last sync {_when(st['last_sync'])}")
    if st["pending_resolution"]:
        print(f"  pending: keep {st['pending_resolution']}, applies at the "
              "next session start")
    if st["running"]:
        print(f"  running in the session since {_when(st['running'].get('since'))}")
    if not g.saves:
        print("  no save folders configured")
    for i, pair in enumerate(g.saves):
        host = games.host_save_path(pair)
        inside = games.sandbox_save_path(g, pair)
        entry = st["pairs"].get(str(i)) or {}
        current = entry.get("identity") in (None, savesync.pair_identity(str(host), inside))
        state = (entry.get("status") if current else None) or "new"
        print(f"  {i + 1}: {host} -> {inside}  [{state}]")
        c = entry.get("conflict") if current and state == "conflict" else None
        if c:
            print(f"     host {_when(c.get('host_mtime'))}, "
                  f"sandbox {_when(c.get('sandbox_mtime'))}")
    if st["snapshots"]:
        print("  snapshots (newest last):")
        for name in st["snapshots"]:
            print(f"    {name}")
    if st["status"] == "conflict" and not st["pending_resolution"]:
        print(f"Resolve: podstage game saves {sc.name} {g.id} resolve "
              "--keep host|sandbox")


def cmd_saves(args: argparse.Namespace) -> int:
    sc = _sandbox(_load(), args.sandbox)
    g = _game(sc, args.game)
    action = args.saves_action
    if action is None:
        _print_saves(sc, g)
        return 0
    arg = {"resolve": getattr(args, "keep", ""),
           "restore": getattr(args, "snapshot", "")}.get(action, "")
    try:
        out = Session(sc).save_command(g.id, action, arg)
    except (RuntimeError, ValueError) as e:
        print(f"{action} refused: {e}", file=sys.stderr)
        return 1
    if out:
        print(out)
    return 0


def _entry_options(p: argparse.ArgumentParser, adding: bool) -> None:
    if adding:
        p.add_argument("--name", required=True, help="tile name in Big Picture")
        p.add_argument("--target", required=True,
                       help="exe (proton, umu) or program/script (native)")
        p.add_argument("--id", help="entry id (default: from the name)")
    else:
        p.add_argument("--name")
        p.add_argument("--target")
    p.add_argument("--kind", choices=config.GAME_KINDS)
    p.add_argument("--args", help="arguments, one shell-quoted string")
    p.add_argument("--workdir")
    p.add_argument("--env", action="append", metavar="KEY=VALUE")
    p.add_argument("--unset-env", action="append", metavar="KEY")
    p.add_argument("--compat-tool", dest="compat_tool",
                   help="proton: compat tool (empty: the sandbox default)")
    p.add_argument("--prefix", help="umu: WINEPREFIX")
    p.add_argument("--mount", action="append", metavar="PATH[:rw]",
                   help="extra folder in the session")
    p.add_argument("--unmount", action="append", metavar="PATH[:rw]")
    p.add_argument("--save", action="append", metavar="HOST[=SANDBOX]",
                   help="save folder synced with the host (empty SANDBOX: "
                        "derived from HOST; known HOST: replaces SANDBOX)")
    if not adding:
        p.add_argument("--unsave", action="append", metavar="HOST",
                       help="stop syncing this save folder")
    p.add_argument("--art", action="append", metavar="SLOT=PATH",
                   help=f"picture, SLOT one of {', '.join(config.ART_SLOTS)} "
                        "(empty PATH removes it)")
    p.add_argument("--host-lock", dest="host_lock", metavar="REGEX",
                   help="refuse the session start while a desktop process "
                        "command line matches")
    p.add_argument("--autostart", action=argparse.BooleanOptionalAction,
                   default=None, help="start this game with the session")


def add_parser(sub: argparse._SubParsersAction) -> None:
    gm = sub.add_parser("game", help="non-Steam games per sandbox")
    gs = gm.add_subparsers(dest="game_action", required=True)

    p = gs.add_parser("list", help="the sandbox's games and their state")
    p.add_argument("sandbox")
    p.set_defaults(func=cmd_list)

    p = gs.add_parser("add", help="add a game")
    p.add_argument("sandbox")
    _entry_options(p, adding=True)
    p.set_defaults(func=cmd_add)

    p = gs.add_parser("edit", help="change a game")
    p.add_argument("sandbox")
    p.add_argument("game")
    _entry_options(p, adding=False)
    p.set_defaults(func=cmd_edit)

    p = gs.add_parser("remove", help="remove a game")
    p.add_argument("sandbox")
    p.add_argument("game")
    p.set_defaults(func=cmd_remove)

    p = gs.add_parser("copy", help="copy a game into another sandbox")
    p.add_argument("sandbox")
    p.add_argument("game")
    p.add_argument("to", help="target sandbox")
    p.set_defaults(func=cmd_copy)

    p = gs.add_parser("scan", help="suggest games from folders")
    p.add_argument("dirs", nargs="*", help="folders (default: the game dirs)")
    p.add_argument("--sandbox", help="mark what it has, target of --add")
    p.add_argument("--add", type=int, nargs="+", metavar="NR",
                   help="add these suggestions")
    p.add_argument("--show-ignored", action="store_true",
                   help="also list folders with nothing to start")
    p.set_defaults(func=cmd_scan)

    p = gs.add_parser("saves", help="save sync state of a game; resolve, "
                      "restore, sync")
    p.add_argument("sandbox")
    p.add_argument("game")
    p.set_defaults(func=cmd_saves)
    ss = p.add_subparsers(dest="saves_action")
    sp = ss.add_parser("resolve", help="settle a conflict, the kept side wins")
    sp.add_argument("--keep", required=True, choices=("host", "sandbox"))
    sp = ss.add_parser("restore", help="put a snapshot back into its side")
    sp.add_argument("snapshot")
    ss.add_parser("sync", help="sync now (running session)")

    p = gs.add_parser("dirs", help="the folders the scan looks through")
    ds = p.add_subparsers(dest="dirs_action", required=True)
    ds.add_parser("list").set_defaults(func=cmd_dirs)
    for action in ("add", "remove"):
        dp = ds.add_parser(action)
        dp.add_argument("dir")
        dp.set_defaults(func=cmd_dirs)
