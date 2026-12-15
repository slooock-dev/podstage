"""``podstage game``: non-Steam games per sandbox, the folder scan, and
the takeover of desktop shortcuts with their own copies."""

from __future__ import annotations

import argparse
import dataclasses
import os
import sys
from collections.abc import Callable
from datetime import datetime
from pathlib import Path
from typing import TypeVar

from . import config
from .config import AppConfig, GameEntry, SavePair, SessionConfig
from .core import games, gamescan, hostshortcuts, savesync, takeover
from .core.actions import ActionError, FieldErrors
from .core.actions import games as game_actions
from .core.hostshortcuts import HostShortcut

LIBRARY_RW_NEEDED = ("official Proton in an overlay sandbox: pass --library-rw "
                     "to switch the sandbox to library_rw")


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


_T = TypeVar("_T")


def _edit(change: Callable[[AppConfig], tuple[SessionConfig, _T]]) -> tuple[int, _T | None]:
    """Run ``change`` on the config on disk under its lock and write the
    result unless the game list of the sandbox it returns is invalid.
    Returns ``(exit code, change's value)``."""
    def mutate(cfg: AppConfig) -> _T:
        sc, value = change(cfg)
        sc.validate_games()
        for g in sc.games:
            games.game_mount_rows(g)
        return value

    try:
        value = config.update(mutate, config.CONFIG_FILE)
    except ValueError as e:
        print(f"not saved: {e}", file=sys.stderr)
        return 1, None
    print("Applied at the next session start.")
    return 0, value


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


def _apply_own(g: GameEntry, add: list[str], remove: list[str]) -> list[str]:
    """``--own`` / ``--unown``; files compared through
    :func:`games.own_file_path`, the copy key. Returns the host paths
    dropped."""
    have = {games.own_file_path(x) for x in g.own_files}
    for line in takeover.own_entries(add):
        f = games.own_file_path(line)
        if f not in have:
            g.own_files.append(line)
            have.add(f)
    dropped: list[str] = []
    for raw in remove:
        f = games.own_file_path(raw)
        keep = [x for x in g.own_files if games.own_file_path(x) != f]
        if len(keep) == len(g.own_files):
            raise SystemExit(f"{raw} is not an own file of '{g.id}'")
        g.own_files = keep
        dropped.append(f)
    return dropped


def _apply(g: GameEntry, args: argparse.Namespace) -> None:
    for field in ("name", "kind", "target", "args", "workdir", "compat_tool",
                  "prefix", "host_lock", "shared_prefix"):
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


def _entry_data(g: GameEntry) -> dict:
    """``g``'s fields as :func:`game_actions.save_game` takes them, no id."""
    data = dataclasses.asdict(g)
    data["saves"] = [p.to_dict() for p in g.saves]
    data.pop("id")
    return data


def _save(sandbox_name: str, data: dict, original: str | None,
          library_rw: bool) -> dict | None:
    """Save through the action; the CLI answers its questions itself (the
    notes follow), library_rw only with ``--library-rw``. None, with the
    reason printed, when nothing was written."""
    confirm = ["new_shortcut_id", "autostart_moves"] + (["library_rw"] if library_rw else [])
    try:
        result = game_actions.save_game(sandbox_name, data, original, confirm)
    except FieldErrors as e:
        print(f"not saved: {'; '.join(e.fields.values())}", file=sys.stderr)
        return None
    except ActionError as e:
        reason = LIBRARY_RW_NEEDED if e.code == "confirm_needed" else e.detail or e.code
        print(f"not saved: {reason}", file=sys.stderr)
        return None
    if result["autostart_from"]:
        print(f"'{result['autostart_from']}' no longer starts with the session.")
    if result["library_rw"]:
        print(f"Switched '{sandbox_name}' to library_rw.")
    print("Applied at the next session start.")
    return result


def cmd_list(args: argparse.Namespace) -> int:
    _sandbox(_load(), args.sandbox)
    items = game_actions.list_games(args.sandbox)
    if not items:
        print(f"No non-Steam games in '{args.sandbox}'.")
        return 0
    for g in items:
        status = g["status"].replace("_", " ")
        mark = " (desktop)" if g["takes_over"] else ""
        print(f"  {g['id']:20} {g['kind']:7} {status:13} {g['name']}{mark}  ({g['target']})")
        for pair in g["saves"]:
            print(f"      save: {pair['host']} = {pair.get('sandbox') or '(default)'}")
    return 0


def cmd_add(args: argparse.Namespace) -> int:
    _sandbox(_load(), args.sandbox)
    g = GameEntry(id="", name=args.name, kind=args.kind or "proton", target=args.target)
    _apply(g, args)
    data = _entry_data(g)
    if args.id:
        data["id"] = args.id
    result = _save(args.sandbox, data, None, args.library_rw)
    if result is None:
        return 1
    print(f"Added '{result['game']['id']}' to '{args.sandbox}'.")
    return 0


def cmd_edit(args: argparse.Namespace) -> int:
    sc = _sandbox(_load(), args.sandbox)
    old = _game(sc, args.game)
    g = GameEntry.from_dict(old.to_dict())
    detach = args.shared_prefix == "" and bool(old.shared_prefix.strip())
    _apply(g, args)
    _apply_own(g, args.own or [], args.unown or [])
    before = _entry_data(old)
    data = {k: v for k, v in _entry_data(g).items() if before[k] != v}
    result = _save(args.sandbox, data, args.game, args.library_rw)
    if result is None:
        return 1
    if result["new_shortcut_id"]:
        print("The shortcut id changes with this edit: play time and the "
              "Steam Input layout start over; the Proton prefix moves along "
              "at the next session start.")
    if detach:
        print("The sandbox then starts an empty prefix of its own.")
    for f in result["dropped_own"]:
        print(f"Removed the own copy of {f}.")
    for msg in result["own_errors"]:
        print(f"own copy not removed: {msg}", file=sys.stderr)
    return 0


def cmd_remove(args: argparse.Namespace) -> int:
    _game(_sandbox(_load(), args.sandbox), args.game)
    result = game_actions.delete_game(args.sandbox, args.game)
    print("Applied at the next session start.")
    if result["own_error"]:
        print(f"own copies not removed: {result['own_error']}", file=sys.stderr)
    return 0


def cmd_copy(args: argparse.Namespace) -> int:
    cfg = _load()
    _game(_sandbox(cfg, args.sandbox), args.game)
    _sandbox(cfg, args.to)
    try:
        result = game_actions.copy_games(args.sandbox, [args.game], args.to)
    except FieldErrors as e:
        print(f"not copied: {'; '.join(e.fields.values())}", file=sys.stderr)
        return 1
    for x in result["skipped"]:
        print(f"not copied: {x['id']!r}: {x['detail']}", file=sys.stderr)
    if not result["copied"]:
        return 1
    print("Applied at the next session start.")
    print(f"Copied '{args.game}' to '{args.to}' as '{result['copied'][0]['as']}'.")
    return 0


def cmd_scan(args: argparse.Namespace) -> int:
    cfg = _load()
    dirs = [Path(d) for d in (args.dirs or cfg.game_dirs)]
    if not dirs:
        print("No folders to scan: pass some, or add them with "
              "'podstage game dirs add <dir>'.", file=sys.stderr)
        return 1
    sc = _sandbox(cfg, args.sandbox) if args.sandbox else None
    # Sandbox HOMEs stay fenced as on the web: they hold Steam's own exes.
    found = [s for s in gamescan.scan(dirs, sc.games if sc else [],
                                      fence=game_actions.fenced(cfg))
             if args.show_ignored or not s.ignored]
    # Only with a sandbox: a takeover needs one to check against.
    shortcuts = hostshortcuts.read_host_shortcuts().items if sc else []
    matches = takeover.match_scan(found, shortcuts) if shortcuts else {}
    for i, s in enumerate(found, 1):
        best = s.best
        what = (f"{best.kind:7} {gamescan.home_relative(best.path)}" if best
                else "nothing to start")
        mark = " (already added)" if s.present else ""
        notes = s.hints()
        if sc is not None and i - 1 in matches and not s.present:
            notes.append(f"desktop shortcut: {_scan_state(sc, matches[i - 1])}")
        hints = f"  [{', '.join(notes)}]" if notes else ""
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
    for nr in args.add:
        if not 1 <= nr <= len(found):
            print(f"no suggestion {nr}", file=sys.stderr)
            return 1

    def change(cfg: AppConfig) -> tuple[SessionConfig, int]:
        sc = _sandbox(cfg, args.sandbox)
        taken = {g.id for g in sc.games}
        rc = 0
        for nr in args.add:
            s = found[nr - 1]
            if s.present or s.ignored:
                print(f"skipped {nr} ({s.name}): "
                      + ("already added" if s.present else "nothing to start"))
                continue
            note = ""
            sh = matches.get(nr - 1)
            if sh is not None:
                t = takeover.build(sc, sh)
                if t.entry is not None and t.needs_library_rw:
                    # Switching library_rw changes every game of the sandbox:
                    # only the explicit takeover flag does it.
                    print(f"skipped {nr} ({s.name}): official Proton in an overlay "
                          "sandbox; take it over with: podstage game takeover "
                          f"{sc.name} {sh.appid} --library-rw", file=sys.stderr)
                    rc = 1
                    continue
                if t.entry is not None:
                    taken.add(t.entry.id)
                    sc.games.append(t.entry)
                    print(f"took over {nr}: {t.entry.name} as '{t.entry.id}'")
                    for line in takeover.dry_run_lines(t)[1:]:
                        print(f"       {line}")
                    continue
                # The explicit pick of a refused match is the user's choice.
                note = f" (plain entry, desktop shortcut not taken over: {t.notes[0]})"
            g = s.to_entry(taken)
            taken.add(g.id)
            sc.games.append(g)
            print(f"added {nr}: {g.name} as '{g.id}'{note}")
        return sc, rc

    rc, skipped = _edit(change)
    return rc or skipped or 0


def _scan_state(sc: SessionConfig, sh: HostShortcut) -> str:
    state, reason = takeover.refusal(sc, sh)
    if state != "ready":
        return reason
    if takeover.needs_library_rw(sc, sh):
        return "take over (needs library_rw)"
    return "take over"


# -- takeover -----------------------------------------------------------------

def _list_state(sc: SessionConfig, sh: HostShortcut) -> str:
    state, reason = takeover.refusal(sc, sh)
    if state != "ready":
        return reason
    return "ready, needs --library-rw" if takeover.needs_library_rw(sc, sh) else "ready"


def _print_shortcuts(sc: SessionConfig, found: hostshortcuts.HostShortcuts) -> int:
    if found.reason:
        print(f"no desktop shortcuts: {found.reason}", file=sys.stderr)
        return 1
    rows = [(sh.name, gamescan.home_relative(sh.exe), sh.tool or "(none)",
             _list_state(sc, sh)) for sh in found.items]
    width = [max((len(r[k]) for r in rows), default=0) for k in range(3)]
    for i, (name, exe, tool, state) in enumerate(rows, 1):
        print(f"  {i:3}  {name:{width[0]}}  {exe:{width[1]}}  {tool:{width[2]}}  {state}")
    if found.other:
        print(f"{found.other} other shortcut"
              + (" is not a Windows game." if found.other == 1
                 else "s are not Windows games."))
    if found.items:
        print(f"\nTake over with: podstage game takeover {sc.name} <nr>")
    return 0


def _pick(items: list[HostShortcut], sel: str) -> HostShortcut | None:
    """``sel`` as list number, appid or name (case ignored); None, with the
    reason printed, for no or several matches."""
    if sel.isdigit():
        n = int(sel)
        if 1 <= n <= len(items):
            return items[n - 1]
        hits = [sh for sh in items if sh.appid == n]
    else:
        key = sel.strip().casefold()
        hits = [sh for sh in items if sh.name.strip().casefold() == key]
    if len(hits) == 1:
        return hits[0]
    if hits:
        print(f"{len(hits)} desktop shortcuts are named {sel!r}: pick one by "
              "number or appid", file=sys.stderr)
    else:
        print(f"no desktop shortcut {sel!r}; list them with: podstage game "
              "takeover <sandbox>", file=sys.stderr)
    return None


def _toml(g: GameEntry) -> str:
    import tomli_w  # a runtime dependency; lazy like AppConfig.save
    return tomli_w.dumps({"games": [g.to_dict()]})


def cmd_takeover(args: argparse.Namespace) -> int:
    cfg = _load()
    sc = _sandbox(cfg, args.sandbox)
    found = hostshortcuts.read_host_shortcuts()
    if args.shortcut is None:
        return _print_shortcuts(sc, found)
    if not found.items:
        print("no desktop shortcut to take over: "
              + (found.reason or "none is a Windows game"), file=sys.stderr)
        return 1
    sh = _pick(found.items, args.shortcut)
    if sh is None:
        return 1
    start = None if args.start is None else ("" if args.start == "window" else args.start)
    own = [] if args.no_own else (args.own or None)
    t = takeover.build(sc, sh, start=start, own=own, name=args.name,
                       game_id=args.id)
    lines = takeover.dry_run_lines(t)
    if t.entry is None:
        for line in lines:
            print(line, file=sys.stderr)
        return 1
    g = t.entry
    if args.start is not None and t.mo2 is None:
        lines.append(f"Note: --start ignored, {sh.name} does not start through MO2")
    switch = t.needs_library_rw and args.library_rw
    if args.dry_run:
        print(_toml(g), end="")
        for line in lines:
            print(line)
        if switch:
            print(f"Switches '{sc.name}' to library_rw.")
    if t.needs_library_rw and not args.library_rw:
        print(LIBRARY_RW_NEEDED, file=sys.stderr)
        return 1
    if args.dry_run:
        return 0
    for line in lines:
        print(line)

    def change(cfg: AppConfig) -> tuple[SessionConfig, None]:
        dst = _sandbox(cfg, args.sandbox)
        dst.games.append(g)
        if switch:
            dst.library_rw = True
        return dst, None

    rc = _edit(change)[0]
    if rc == 0:
        if switch:
            print(f"Switched '{sc.name}' to library_rw.")
        print(f"Took over '{g.name}' into '{sc.name}' as '{g.id}'.")
    return rc


def cmd_own(args: argparse.Namespace) -> int:
    sc = _sandbox(_load(), args.sandbox)
    g = _game(sc, args.game)
    files = games.own_files_state(sc.name, g)
    action = args.own_action or "list"
    if action == "list":
        if not files:
            print(f"No own files in '{g.id}'.")
        for i, f in enumerate(files, 1):
            state = f"copied {_when(f.copied)}" if f.copied else "not copied yet"
            if f.not_regular:
                state += ", a link or a folder on the desktop"
            elif f.desktop_missing:
                state += ", desktop file missing"
            print(f"  {i}: {gamescan.home_relative(f.host)}  [{state}]")
        return 0
    if not 1 <= args.nr <= len(files):
        print(f"no own file {args.nr} in '{g.id}'", file=sys.stderr)
        return 1
    f = files[args.nr - 1]
    make = games.ensure_own_copy if action == "path" else games.reset_own_copy
    try:
        copy = make(sc.name, g, f.host)
    except OSError as e:
        print(f"{action} failed: {f.host}: {e.strerror or e}", file=sys.stderr)
        return 1
    if action == "path":
        print(copy)
    else:
        print(f"Copied {f.host} over {copy}; applies at the next session start.")
    return 0


def cmd_dirs(args: argparse.Namespace) -> int:
    cfg = _load()
    if args.dirs_action == "list":
        for d in cfg.game_dirs:
            print(f"  {d}")
        return 0
    d = gamescan.home_relative(Path(args.dir).expanduser().resolve())

    def change(cfg: AppConfig) -> None:
        if args.dirs_action == "add":
            if d not in cfg.game_dirs:
                cfg.game_dirs.append(d)
        elif d in cfg.game_dirs:
            cfg.game_dirs.remove(d)
        else:
            raise ValueError(f"{d} is not in the list")

    try:
        config.update(change, config.CONFIG_FILE)
    except ValueError as e:
        print(e, file=sys.stderr)
        return 1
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
        out = game_actions.save_command(sc.name, g.id, action, arg)
    except FieldErrors as e:
        print(f"{action} refused: {'; '.join(e.fields.values())}", file=sys.stderr)
        return 1
    except ActionError as e:
        print(f"{action} refused: {e.detail or e.code}", file=sys.stderr)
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
    if not adding:
        sp = p.add_mutually_exclusive_group()
        sp.add_argument("--shared-prefix", dest="shared_prefix", metavar="PATH",
                        help="proton: the desktop's compat data folder (holds "
                             "pfx/), used in place")
        sp.add_argument("--no-shared-prefix", dest="shared_prefix",
                        action="store_const", const="",
                        help="detach: the sandbox starts an empty prefix of "
                             "its own")
        p.add_argument("--own", action="append", metavar="PATH",
                       help="keep this file per sandbox (in a folder the "
                            "session shares live)")
        p.add_argument("--unown", action="append", metavar="PATH",
                       help="share this file again, its own copy is deleted")
    p.add_argument("--autostart", action=argparse.BooleanOptionalAction,
                   default=None, help="start this game with the session")
    p.add_argument("--library-rw", dest="library_rw", action="store_true",
                   help="switch the sandbox to library_rw when the game shares "
                        "the desktop's official Proton prefix")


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

    p = gs.add_parser("takeover", help="take over a desktop non-Steam "
                      "shortcut (shared install and prefix); no shortcut: "
                      "list them")
    p.add_argument("sandbox")
    p.add_argument("shortcut", nargs="?", metavar="NR|APPID|NAME")
    p.add_argument("--name", help="tile name (default: the shortcut's)")
    p.add_argument("--id", help="entry id (default: from the name)")
    p.add_argument("--start", metavar="TITLE|window",
                   help="MO2: executable title to start directly, 'window' "
                        "for the MO2 window (default: the desktop's)")
    og = p.add_mutually_exclusive_group()
    og.add_argument("--own", action="append", metavar="PATH",
                    help="file kept per sandbox (default: MO2's suggestions)")
    og.add_argument("--no-own", action="store_true", help="no own copies")
    p.add_argument("--library-rw", action="store_true",
                   help="switch the sandbox to library_rw when the shortcut "
                        "runs an official Proton")
    p.add_argument("--dry-run", action="store_true",
                   help="print the entry and what it takes over, change nothing")
    p.set_defaults(func=cmd_takeover)

    p = gs.add_parser("own", help="a game's own copies: list, path (made if "
                      "missing), reset from the desktop")
    p.add_argument("sandbox")
    p.add_argument("game")
    p.set_defaults(func=cmd_own)
    os_ = p.add_subparsers(dest="own_action")
    os_.add_parser("list", help="the own files and their state")
    for action, text in (("path", "print the copy's path, made if missing"),
                         ("reset", "copy the desktop file over the sandbox's")):
        op = os_.add_parser(action, help=text)
        op.add_argument("nr", type=int)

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
