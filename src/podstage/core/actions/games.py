"""Non-Steam games per sandbox: list, save, delete, copy, the folder scan,
save sync, host folder listing and artwork.

Every rule the desktop editor applies at Save runs in :func:`save_game`. A
condition the desktop page asks about raises ``ActionError("confirm_needed")``
(409, ``extra["confirm"]`` the open codes of :data:`CONFIRM_CODES`) until
each code is in ``confirm``; nothing is written before.

Host files: :func:`fs_list` and the folder arguments name folders inside
:func:`fs_roots` only, never inside a sandbox HOME (:func:`fenced`: the homes
root and every sandbox's own ``home``, which may lie anywhere) and never
through a dot component; :func:`art_path` serves only a file the game's
config references, inside the same roots or ``ART_DIR``: a cover the desktop
set elsewhere shows there, not on the web. Names and metadata leave this
module, file contents only for artwork.

Uploaded artwork is staged (``ART_DIR/<sandbox>/staged``) until the entry is
saved: Cancel (:func:`discard_art`) leaves the stored picture as it was. Save
moves it to a name with a content hash, so a copy of the entry in another
sandbox keeps its picture; a stored picture no entry references any more is
deleted. Save and delete drop the entry's other staged uploads.

Own copies (:func:`own_read`, :func:`own_write`) are edited as UTF-8 text of
at most :data:`OWN_TEXT_MAX` bytes: only a file the entry lists, in a folder
the session shares live, never through a link, written to the sandbox's
copy and never to the desktop file.
"""

import dataclasses
import hashlib
import os
import re
import stat
import tempfile
import time
import unicodedata
from datetime import UTC, datetime
from pathlib import Path, PurePosixPath

from ... import config
from .. import games, gamescan, hostshortcuts, mo2, sandbox, savesync, steam, takeover
from ..session import Session
from . import app_config, public
from .types import ActionError, FieldErrors, NotFound

# new_shortcut_id: a name or (proton) start file change gives the Steam
# shortcut a new id: play time and the Steam Input layout start over.
# autostart_moves: another game of the sandbox starts with the session.
# library_rw: a taken-over game on Steam's own Proton in an overlay
# sandbox; without the switch the sandbox's Proton build upgrades the
# desktop's prefix.
CONFIRM_CODES = ("new_shortcut_id", "autostart_moves", "library_rw")
NAME_MAX = 128
FS_MAX_ENTRIES = 2000
# Served and uploaded artwork; a bigger file is neither served (the GET
# reads it whole) nor accepted.
ART_MAX = 16 << 20
ART_UPLOAD_MAX = ART_MAX
ART_STAGED = "staged"
# A staged upload no Save picked up is deleted after this.
ART_STAGED_TTL = 86400
_ART_SUFFIXES = (".png", ".jpg", ".jpeg")
_MAGIC = {".png": b"\x89PNG\r\n\x1a\n", ".jpg": b"\xff\xd8\xff"}
_GAME_ID = re.compile(r"[a-z0-9][a-z0-9-]{0,62}")
_ENV_KEY = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
_STR_FIELDS = ("args", "workdir", "compat_tool", "prefix", "host_lock",
               "shared_prefix", "mo2_start")
_SAVABLE = ("id", "name", "kind", "target", "env", "mounts", "art", "autostart",
            "saves", "own_files", "desktop_appid", *_STR_FIELDS)
_SNAPSHOT_STAMP = "%Y%m%dT%H%M%SZ"
# The largest own copy the web edits. JSON escaping at most doubles a text
# without control characters (line breaks, tabs, quotes and backslashes take
# two bytes each), and its save must fit the 1 MiB request body cap
# (web.server.MAX_BODY) with the path beside it.
OWN_TEXT_MAX = 500 << 10
_NOT_TEXT = re.compile(r"[\x00-\x08\x0b\x0c\x0e-\x1f]")
_LINE_BREAK = re.compile(r"\r\n|\r|\n")
_NEWLINES = ("\r\n", "\n", "\r")


# -- checks --------------------------------------------------------------------

def _has_control(text: str) -> bool:
    return any(unicodedata.category(c).startswith("C") for c in text)


def _text_error(value: object, required: bool = False) -> str:
    if not isinstance(value, str):
        return "must be a string"
    if required and not value.strip():
        return "required"
    return "control characters are not allowed" if _has_control(value) else ""


def _name_error(value: object) -> str:
    err = _text_error(value, required=True)
    if err:
        return err
    assert isinstance(value, str)
    return f"at most {NAME_MAX} characters" if len(value) > NAME_MAX else ""


def _str_list_error(value: object) -> str:
    if not isinstance(value, list) or not all(isinstance(v, str) for v in value):
        return "must be a list of strings"
    bad = next((v for v in value if _has_control(v)), None)
    return f"invalid entry {bad!r}" if bad is not None else ""


def _env_error(value: object) -> str:
    if not isinstance(value, dict):
        return "must be an object of names and values"
    for k, v in value.items():
        if not isinstance(k, str) or not _ENV_KEY.fullmatch(k):
            return f"invalid variable name {k!r}"
        if not isinstance(v, str) or _has_control(v):
            return f"invalid value for {k}"
    return ""


def _mounts_error(value: object) -> str:
    err = _str_list_error(value)
    if err:
        return err
    assert isinstance(value, list)
    for entry in value:
        try:
            config.parse_extra_mount(games.expand(entry.strip()))
        except ValueError as e:
            return str(e)
    return ""


def _art_error(value: object) -> str:
    if not isinstance(value, dict) or not all(
            isinstance(v, str) and not _has_control(v) for v in value.values()):
        return "must be an object of slot and path"
    unknown = sorted(str(k) for k in value if k not in config.ART_SLOTS)
    return "unknown slot(s) " + ", ".join(unknown) if unknown else ""


def _saves_error(value: object) -> str:
    if not isinstance(value, list):
        return "must be a list of folder pairs"
    for pair in value:
        if (not isinstance(pair, dict) or set(pair) - {"host", "sandbox"}
                or not all(isinstance(v, str) and not _has_control(v)
                           for v in pair.values())):
            return "each pair is {host, sandbox}"
    return ""


def _appid_error(value: object) -> str:
    if (not isinstance(value, int) or isinstance(value, bool)
            or not 0 <= value < 1 << 32):
        return "must be an integer from 0 to 4294967295"
    return ""


def _host_lock_error(value: object) -> str:
    err = _text_error(value)
    if err:
        return err
    assert isinstance(value, str)
    try:
        re.compile(value)
    except re.error as e:
        return f"not a valid pattern ({e})"
    return ""


_CHECKS = {
    "id": lambda v: "" if isinstance(v, str) and _GAME_ID.fullmatch(v)
    else "lower-case letters, digits and '-' only",
    "name": _name_error,
    "kind": lambda v: "" if v in config.GAME_KINDS
    else "one of " + ", ".join(config.GAME_KINDS),
    "target": lambda v: _text_error(v, required=True),
    "env": _env_error,
    "mounts": _mounts_error,
    "art": _art_error,
    "autostart": lambda v: "" if isinstance(v, bool) else "must be true or false",
    "saves": _saves_error,
    "own_files": _str_list_error,
    "desktop_appid": _appid_error,
    **{k: _text_error for k in _STR_FIELDS},
    "host_lock": _host_lock_error,
}


def _shape_errors(data: dict, new: bool) -> dict[str, str]:
    errors = {k: "not a settable field" for k in data if k not in _SAVABLE}
    if not new and "id" in data:
        errors["id"] = "set when the game is added"
    errors.update({k: err for k, v in data.items()
                   if k in _CHECKS and k not in errors and (err := _CHECKS[k](v))})
    if new:
        errors.update({k: "required" for k in ("name", "target") if k not in data})
    workdir = data.get("workdir")
    if (isinstance(workdir, str) and workdir.strip() and "workdir" not in errors
            and not games.expand(workdir.strip()).startswith("/")):
        errors["workdir"] = "must be an absolute path"
    return errors


def _confirm_list(confirm: object) -> list[str]:
    if (not isinstance(confirm, (list, tuple))
            or not all(isinstance(c, str) for c in confirm)):
        raise FieldErrors({"confirm": "must be a list of codes"})
    return list(confirm)


def _sandbox(name: str, cfg: config.AppConfig) -> config.SessionConfig:
    sc = cfg.get(name)
    if sc is None:
        raise NotFound(detail=f"no sandbox '{name}'")
    return sc


def _game(sc: config.SessionConfig, game_id: str) -> config.GameEntry:
    g = sc.game(game_id)
    if g is None:
        raise NotFound(detail=f"no game '{game_id}' in '{sc.name}'")
    return g


def _plain(problem: str, g: config.GameEntry) -> str:
    """A core message without its ``game '<id>'`` lead."""
    for lead in (f"game {g.id!r}, ", f"game {g.id!r}: "):
        if problem.startswith(lead):
            rest = problem[len(lead):]
            return rest[:1].upper() + rest[1:]
    return problem


# -- list ----------------------------------------------------------------------

def _own_state(sc: config.SessionConfig, g: config.GameEntry) -> list[dict]:
    out = []
    for st in games.own_files_state(sc.name, g):
        probe = dataclasses.replace(g, own_files=[str(st.host)])
        out.append({"path": gamescan.home_relative(st.host), "host": str(st.host),
                    "copied": st.copied, "desktop_missing": st.desktop_missing,
                    "not_regular": st.not_regular,
                    "live": not games.own_file_problems(probe)})
    return out


def _mo2(g: config.GameEntry) -> dict | None:
    """MO2's executables when the start file is ``ModOrganizer.exe`` with
    its ini; ``start`` is the direct start in the arguments, "" for the MO2
    window."""
    raw = games.target(g)
    info = mo2.read_mo2(Path(raw)) if g.kind == "proton" and raw.startswith("/") else None
    if info is None:
        return None
    return {"titles": list(info.titles), "start": takeover.mo2_start(g.args)}


def _problems(sc: config.SessionConfig, g: config.GameEntry) -> list[str]:
    found = (games.save_problems(g, sc.extra_mounts)
             + games.shared_prefix_problems(g, sc.home_dir())
             + games.own_file_problems(g))
    return [_plain(p, g) for p in found]


def _item(sc: config.SessionConfig, g: config.GameEntry, logged_in: bool,
          view: "_ArtView") -> dict:
    out = dataclasses.asdict(g)
    out["saves"] = [p.to_dict() for p in g.saves]
    out.update(
        status=games.entry_status(g, logged_in),
        problems=_problems(sc, g),
        desktop=bool(g.desktop_appid),
        takes_over=games.takes_over(g),
        saves_status=(savesync.status(config.saves_vault(sc.name, g.id))["status"]
                      if g.saves else ""),
        own=_own_state(sc, g),
        art_slots=[s for s in config.ART_SLOTS if _art_file(g, s, view) is not None],
        mo2=_mo2(g),
    )
    return out


@public("games.list")
def list_games(sandbox_name: str, cfg: config.AppConfig | None = None) -> list[dict]:
    """The sandbox's games: every entry field plus ``status``
    (:data:`games.ENTRY_STATUSES`), ``problems`` (English, one per line),
    ``desktop`` (taken over), ``takes_over`` (shares the desktop prefix),
    ``saves_status`` ("" without save pairs), ``own`` (the own copies and
    their state), ``art_slots`` (slots :func:`art_path` serves) and ``mo2``
    (None, or the MO2 start choices)."""
    c = app_config(cfg)
    sc = _sandbox(sandbox_name, c)
    logged_in = sandbox.steam_logged_in(sc.home_dir())
    view = _art_view(c)
    return [_item(sc, g, logged_in, view) for g in sc.games]


# -- save ----------------------------------------------------------------------

def _merged(old: config.GameEntry | None, data: dict) -> config.GameEntry:
    """``old`` with the fields ``data`` names (a new entry from defaults).
    Clearing a desktop prefix also drops the desktop mark: the entry no
    longer stands for the desktop shortcut."""
    base = dataclasses.asdict(old) if old is not None else {"id": "", "name": ""}
    fields = {k: v for k, v in data.items() if k != "mo2_start"}
    if "saves" in fields:
        fields["saves"] = [config.SavePair.from_dict(p) for p in fields["saves"]]
    g = config.GameEntry.from_dict({**base, **fields})
    if (old is not None and old.shared_prefix.strip() and "desktop_appid" not in data
            and not g.shared_prefix.strip()):
        g.desktop_appid = 0
    return g


def _apply_mo2_start(g: config.GameEntry, start: str) -> None:
    raw = games.target(g)
    if not raw.startswith("/") or mo2.read_mo2(Path(raw)) is None:
        raise FieldErrors({"mo2_start": "the start file is not ModOrganizer.exe "
                                        "with its ini"})
    g.args = takeover.with_mo2_start(g.args, start)


def _confirm_detail(codes: list[str], other: str) -> str:
    text = {
        "new_shortcut_id": "Steam sees a new game: play time and the Steam Input "
                           "layout start over, the Proton prefix moves along",
        "autostart_moves": f"'{other}' no longer starts with the session",
        "library_rw": "the game shares the desktop's official Proton prefix: the "
                      "sandbox switches to library_rw",
    }
    return "; ".join(f"{c}: {text[c]}" for c in codes)


@public("games.save")
def save_game(sandbox_name: str, data: dict, original_id: str | None = None,
              confirm: list[str] | tuple[str, ...] = ()) -> dict:
    """Add a game (``original_id`` None) or change the fields ``data``
    names on game ``original_id``; the rest keeps its value. A new game's id
    is ``data["id"]`` or derived from the name (:func:`config.game_slug`).
    ``mo2_start`` swaps the MO2 direct start in the arguments ("" the MO2
    window). Clearing ``shared_prefix`` detaches the entry from the desktop.
    An ``art`` value naming the entry's staged upload (:func:`store_art`)
    is stored under a content-hash name; a stored picture the old entry
    named and no entry names now is deleted after the write, and so are the
    entry's staged uploads Save did not take. A staged value that is not
    this entry's upload for that slot is a field error.

    Runs on the file under the write lock: every check sees the sandbox as
    written. Raises :class:`FieldErrors` (nothing written) for bad values or
    an entry the session could not start, ``confirm_needed`` for an
    unconfirmed :data:`CONFIRM_CODES` condition. Own copies of files no
    longer listed are deleted after the write; a failure there is reported
    in ``own_errors``, the entry stays saved.

    Returns ``{game, library_rw, autostart_from, new_shortcut_id,
    dropped_own, own_errors}``: the entry as :func:`list_games` shows it,
    whether the sandbox switched to library_rw, the game that no longer
    starts with the session ("" none), whether the shortcut id changed, and
    the own files whose copy went."""
    if not isinstance(data, dict):
        raise FieldErrors({"data": "must be an object"})
    confirmed = _confirm_list(confirm)
    errors = _shape_errors(data, original_id is None)
    if errors:
        raise FieldErrors(errors)
    box: dict = {}

    def apply(c: config.AppConfig) -> None:
        sc = _sandbox(sandbox_name, c)
        old = _game(sc, original_id) if original_id is not None else None
        g = _merged(old, data)
        if "mo2_start" in data:
            _apply_mo2_start(g, data["mo2_start"])
        if old is None:
            taken = {x.id for x in sc.games}
            if "id" in data:
                if data["id"] in taken:
                    raise FieldErrors({"id": f"'{data['id']}' is taken in '{sc.name}'"})
                g.id = data["id"]
            else:
                g.id = config.game_slug(g.name, taken)
        staged = _staged_art(sc.name, g)
        foreign = _foreign_staged(g, {slot for slot, _src, _stored in staged})
        if foreign:
            raise FieldErrors({"art": f"{', '.join(foreign)}: not an upload of this game "
                                      "for that slot, or it expired; upload it again"})
        new_id = old is not None and games.shortcut_appid(g) != games.shortcut_appid(old)
        other = next((x for x in sc.games if x.autostart and g.autostart
                      and (old is None or x.id != old.id)), None)
        switch = takeover.entry_needs_library_rw(sc, g)
        asks = [code for code, on in (("new_shortcut_id", new_id),
                                      ("autostart_moves", other is not None),
                                      ("library_rw", switch)) if on]
        missing = [code for code in asks if code not in confirmed]
        if missing:
            raise ActionError("confirm_needed",
                              _confirm_detail(missing, other.name if other else ""),
                              409, {"confirm": missing,
                                    "autostart_from": other.name if other else ""})
        new_list = [g if old is not None and x.id == old.id else x for x in sc.games]
        if old is None:
            new_list.append(g)
        if other is not None:
            new_list = [dataclasses.replace(x, autostart=False) if x is other else x
                        for x in new_list]
        probe = dataclasses.replace(sc, games=new_list)
        try:
            probe.validate_games()
            for x in new_list:
                games.game_mount_rows(x)
        except ValueError as e:
            raise FieldErrors({"game": _plain(str(e), g)}) from None
        sc.games = new_list
        if switch:
            sc.library_rw = True
        if staged:
            g.art = dict(g.art)
            for slot, src, stored in staged:
                _store_copy(src, stored)
                g.art[slot] = str(stored)
        box.update(sc=sc, g=g, old=old, new_id=new_id,
                   other=other.id if other else "", switch=switch,
                   staged=[src for _slot, src, _stored in staged],
                   gone=_unreferenced_art(c, [old] if old is not None else []))

    config.update(apply)
    sc, g, old = box["sc"], box["g"], box["old"]
    _unlink_all(box["staged"] + box["gone"] + _staged_files(sc.name, g.id))
    dropped, own_errors = _drop_unlisted(sc.name, g, old)
    return {"game": _item(sc, g, sandbox.steam_logged_in(sc.home_dir()),
                          _art_view(app_config())),
            "library_rw": box["switch"], "autostart_from": box["other"],
            "new_shortcut_id": box["new_id"], "dropped_own": dropped,
            "own_errors": own_errors}


@public("games.add")
def add_game(sandbox_name: str, data: dict,
             confirm: list[str] | tuple[str, ...] = ()) -> dict:
    """:func:`save_game` of a new game."""
    return save_game(sandbox_name, data, None, confirm)


def _drop_unlisted(sandbox_name: str, g: config.GameEntry,
                   old: config.GameEntry | None) -> tuple[list[str], list[str]]:
    """Delete the copies of own files ``old`` listed and ``g`` does not. A
    copy left behind would come back stale when the file is listed again;
    deleted before the write, a refused save would still lose it."""
    if old is None:
        return [], []
    kept = {games.own_file_path(x) for x in g.own_files}
    dropped: list[str] = []
    errors: list[str] = []
    for f in sorted({games.own_file_path(x) for x in old.own_files} - kept):
        if not f:
            continue
        existed = config.own_copy_path(sandbox_name, g.id, f).exists()
        try:
            games.drop_own_copy(sandbox_name, g, Path(f))
        except OSError as e:
            errors.append(f"{f}: {e.strerror or e}")
            continue
        if existed:
            dropped.append(f)
    return dropped, errors


# -- delete, copy --------------------------------------------------------------

@public("games.delete")
def delete_game(sandbox_name: str, game_id: str) -> dict:
    """Remove the game, its own copies in this sandbox, its staged uploads
    and its uploaded pictures no other entry references; its save vault
    stays.
    ``own_error`` names a failed copy removal ("" none): the entry is gone
    either way."""
    gone: list[Path] = []

    def drop(c: config.AppConfig) -> None:
        sc = _sandbox(sandbox_name, c)
        g = _game(sc, game_id)
        sc.games = [x for x in sc.games if x is not g]
        gone[:] = _unreferenced_art(c, [g])

    config.update(drop)
    _unlink_all(gone + _staged_files(sandbox_name, game_id))
    try:
        games.drop_own_copies(sandbox_name, game_id)
    except (OSError, ValueError) as e:
        return {"id": game_id, "own_error": str(e)}
    return {"id": game_id, "own_error": ""}


@public("games.copy")
def copy_games(sandbox_name: str, ids: list[str], to: str) -> dict:
    """Copy games ``ids`` into sandbox ``to``, each under a free id and
    without autostart (one game per session). Returns ``{copied: [{id,
    as}], skipped: [{id, code, detail}]}``; ``code`` is ``library_rw`` (a
    taken-over game on Steam's own Proton into an overlay sandbox, whose
    Proton build there would upgrade the desktop's prefix), ``not_found`` or
    ``invalid`` (the target sandbox could not start with it)."""
    errors = {}
    if not isinstance(ids, list) or not all(isinstance(i, str) for i in ids) or not ids:
        errors["ids"] = "must be a non-empty list of game ids"
    if not isinstance(to, str) or not to:
        errors["to"] = "required"
    elif to == sandbox_name:
        errors["to"] = "must be another sandbox"
    if errors:
        raise FieldErrors(errors)
    out: dict[str, list[dict]] = {"copied": [], "skipped": []}

    def apply(c: config.AppConfig) -> None:
        src = _sandbox(sandbox_name, c)
        dst = _sandbox(to, c)
        out["copied"].clear()
        out["skipped"].clear()
        taken = {x.id for x in dst.games}
        for gid in ids:
            g = src.game(gid)
            if g is None:
                out["skipped"].append({"id": gid, "code": "not_found",
                                       "detail": f"no game '{gid}' in '{src.name}'"})
                continue
            if takeover.entry_needs_library_rw(dst, g):
                out["skipped"].append({"id": gid, "code": "library_rw", "detail": (
                    f"{g.name} shares the desktop's official Proton prefix, which "
                    f"an overlay sandbox cannot share; switch '{dst.name}' to "
                    "library_rw first")})
                continue
            new = config.GameEntry.from_dict(g.to_dict())
            new.id = config.game_slug(g.id, taken)
            new.autostart = False
            probe = dataclasses.replace(dst, games=[*dst.games, new])
            try:
                probe.validate_games()
                games.game_mount_rows(new)
            except ValueError as e:
                out["skipped"].append({"id": gid, "code": "invalid",
                                       "detail": _plain(str(e), new)})
                continue
            dst.games.append(new)
            taken.add(new.id)
            out["copied"].append({"id": gid, "as": new.id})

    config.update(apply)
    return out


# -- host folders --------------------------------------------------------------

def _library_roots() -> list[Path]:
    """The host Steam's library folders. Tests patch this: it reads the
    host Steam's library file."""
    return [lib.path for lib in steam.library_folders()]


def fenced(cfg: config.AppConfig | None = None) -> list[Path]:
    """Resolved folders nothing is listed or served from: the sandbox homes
    root and every sandbox's HOME. A HOME holds Steam credentials; one set
    to an absolute ``home`` may lie inside the user's home or a game
    folder, so the homes root alone does not cover it."""
    c = app_config(cfg)
    out = [Path(os.path.realpath(config.SESSIONS_HOME_ROOT))]
    for sc in c.sessions:
        try:
            p = Path(os.path.realpath(sc.home_dir()))
        except (OSError, RuntimeError, ValueError):
            continue
        if p not in out:
            out.append(p)
    return out


def in_hidden_folder(path: str | Path) -> bool:
    """Whether resolved ``path`` is or lies in a dot folder."""
    p = Path(os.path.realpath(games.expand(str(path))))
    return any(part.startswith(".") for part in p.parts[1:])


def fs_roots(cfg: config.AppConfig | None = None) -> list[Path]:
    """Folders the web may list below, resolved: the user's home, the
    configured ``game_dirs`` that are no system path and no dot folder, the
    host Steam's library folders (often below ``~/.local``). A root inside
    a :func:`fenced` folder is left out. Not public: :func:`fs_list` of ""
    returns them."""
    c = app_config(cfg)
    fence = fenced(c)
    out: list[Path] = []

    def add(raw: str | Path, hidden_ok: bool) -> None:
        p = Path(os.path.realpath(games.expand(str(raw))))
        if (not p.is_absolute() or games.is_system_path(p) or p in out
                or any(p.is_relative_to(f) for f in fence)):
            return
        if not hidden_ok and in_hidden_folder(p):
            return
        out.append(p)

    add(games.host_home(), True)
    for d in c.game_dirs:
        if isinstance(d, str) and d.strip():
            add(d.strip(), False)
    for lib in _library_roots():
        add(lib, True)
    return out


def _forbidden(detail: str) -> ActionError:
    return ActionError("forbidden", detail, 403)


def checked_path(raw: str, roots: list[Path], what: str = "path",
                 fence: list[Path] | None = None) -> Path:
    """``raw`` resolved, when it lies inside one of ``roots``, outside every
    ``fence`` folder (default :func:`fenced` of the current config), and
    below its root through no dot component (the listing hides those:
    ``~/.ssh`` is never a target). Raises ``forbidden`` (403) otherwise,
    :class:`FieldErrors` for a malformed value."""
    if not isinstance(raw, str) or _has_control(raw) or not raw.strip():
        raise FieldErrors({what: "must be a path"})
    p = Path(games.expand(raw.strip()))
    if not p.is_absolute():
        raise FieldErrors({what: "must be an absolute path"})
    real = Path(os.path.realpath(p))
    if any(real.is_relative_to(f) for f in (fenced() if fence is None else fence)):
        raise _forbidden(f"{real} lies in a sandbox HOME")
    inside = [r for r in roots if real.is_relative_to(r)]
    if not inside:
        raise _forbidden(f"{real} lies outside the folders the web may list")
    root = max(inside, key=lambda r: len(r.parts))
    if any(part.startswith(".") for part in real.relative_to(root).parts):
        raise _forbidden(f"{real} lies in a hidden folder")
    return real


@public("games.fs_list")
def fs_list(path: str = "", kind: str = "dir",
            cfg: config.AppConfig | None = None) -> dict:
    """Names in host folder ``path``: folders only (``kind`` "dir") or
    folders and files ("file"). "" lists :func:`fs_roots`. Dot entries are
    left out, at most :data:`FS_MAX_ENTRIES` (``truncated`` then), folders
    first. Reads names, never contents. ``parent`` is "" at a root (back to
    the roots). Raises ``forbidden`` for a path :func:`checked_path`
    refuses, :class:`NotFound` for no folder."""
    if kind not in ("dir", "file"):
        raise FieldErrors({"kind": "dir or file"})
    c = app_config(cfg)
    roots, fence = fs_roots(c), fenced(c)
    if not isinstance(path, str) or not path.strip():
        return {"path": "", "parent": "", "truncated": False,
                "entries": [{"name": str(r), "dir": True} for r in roots]}
    real = checked_path(path, roots, fence=fence)
    if not real.is_dir():
        raise NotFound(detail=f"{real} is not a folder")
    entries: list[dict] = []
    try:
        with os.scandir(real) as it:
            for e in it:
                if e.name.startswith("."):
                    continue
                try:
                    is_dir = e.is_dir()
                except OSError:
                    continue
                if is_dir or kind == "file":
                    entries.append({"name": e.name, "dir": is_dir})
    except OSError as e:
        raise _forbidden(f"{real}: {e.strerror or e}") from None
    entries.sort(key=lambda e: (not e["dir"], e["name"].casefold()))
    parent = ""
    if real.parent != real:
        try:
            checked_path(str(real.parent), roots, fence=fence)
            parent = str(real.parent)
        except ActionError:
            parent = ""
    return {"path": str(real), "parent": parent,
            "truncated": len(entries) > FS_MAX_ENTRIES,
            "entries": entries[:FS_MAX_ENTRIES]}


# -- scan ----------------------------------------------------------------------

def _steam_root() -> Path | None:
    """The host Steam's root. Tests patch this: the lookup reads the real
    home's Steam."""
    return steam.find_steam_root()


def _desktop() -> hostshortcuts.HostShortcuts:
    """The desktop Steam's non-Steam shortcuts, read only; an empty result
    with a reason when there is no host Steam."""
    root = _steam_root()
    if root is None:
        return hostshortcuts.HostShortcuts(reason="host Steam not found")
    return hostshortcuts.read_host_shortcuts(root)


def _desktop_match(sc: config.SessionConfig, sh: hostshortcuts.HostShortcut) -> dict:
    state, reason = takeover.refusal(sc, sh)
    return {"appid": sh.appid, "name": sh.name, "tool": sh.tool, "state": state,
            "reason": reason,
            "needs_library_rw": state == "ready" and takeover.needs_library_rw(sc, sh)}


@public("games.scan")
def scan(dirs: list[str], sandbox_name: str = "",
         cfg: config.AppConfig | None = None) -> list[dict]:
    """Game folders in ``dirs`` (each inside :func:`fs_roots`), by name.
    No folder inside a :func:`fenced` one is listed or walked. With a
    sandbox, ``present`` marks a folder whose start file is one of its
    games, and ``desktop`` the desktop shortcut whose exe (or start folder)
    lies in the folder (:func:`takeover.match_scan`), else None; a ready one
    lists the shortcut's exe as the first candidate, its takeover
    (:func:`core.actions.takeover.take_over`) replaces the plain add. Each
    candidate carries ``entry``: the fields of the game it adds (no id;
    :func:`add_game` derives one). Walks the folders and reads the
    desktop's shortcuts: run it as a job."""
    if not isinstance(dirs, list) or not all(isinstance(d, str) for d in dirs):
        raise FieldErrors({"dirs": "must be a list of folders"})
    c = app_config(cfg)
    roots, fence = fs_roots(c), fenced(c)
    folders = [checked_path(d, roots, "dirs", fence) for d in dirs]
    sc = _sandbox(sandbox_name, c) if sandbox_name else None
    found = gamescan.scan(folders, sc.games if sc else [], fence=fence)
    hits: dict[int, hostshortcuts.HostShortcut] = {}
    if sc is not None and found:
        usable = [i for i, s in enumerate(found) if not s.ignored and not s.present]
        matched = takeover.match_scan([found[i] for i in usable], _desktop().items)
        hits = {usable[k]: sh for k, sh in matched.items()}
    out = []
    for i, s in enumerate(found):
        sh = hits.get(i)
        desktop = _desktop_match(sc, sh) if sc is not None and sh is not None else None
        cands = list(s.candidates)
        if desktop is not None and desktop["state"] == "ready" and sh is not None:
            exe = os.path.realpath(sh.exe)
            own = next((x for x in cands if os.path.realpath(x.path) == exe),
                       gamescan.Candidate(sh.exe, "proton", 0, 0))
            cands = [own, *(x for x in cands if x is not own)]
        rows = []
        for cand in cands:
            entry = s.to_entry(set(), cand).to_dict()
            entry.pop("id", None)
            label = (str(cand.path.relative_to(s.folder))
                     if cand.path.is_relative_to(s.folder)
                     else gamescan.home_relative(cand.path))
            rows.append({"path": gamescan.home_relative(cand.path), "label": label,
                         "kind": cand.kind, "installer": cand.installer,
                         "entry": entry})
        out.append({"name": s.name, "folder": gamescan.home_relative(s.folder),
                    "present": s.present, "ignored": s.ignored,
                    "installer": s.installer, "linux_build": s.linux_build,
                    "more_exe": s.more_exe, "cover": bool(s.art.get("grid")),
                    "candidates": rows, "desktop": desktop})
    return out


# -- save sync -----------------------------------------------------------------

def _snapshot(name: str, held: set[str]) -> dict:
    """A vault snapshot named ``<UTC stamp>-<side>-<reason>``; ``when``
    None and ``side`` "" for a name of another form."""
    parts = name.split("-", 2)
    try:
        when: float | None = datetime.strptime(
            parts[0], _SNAPSHOT_STAMP).replace(tzinfo=UTC).timestamp()
    except ValueError:
        when = None
    side = parts[1] if when is not None and len(parts) == 3 and \
        parts[1] in ("host", "sandbox") else ""
    return {"name": name, "when": when, "side": side,
            "reason": parts[2] if side else "", "held": name in held}


@public("games.saves")
def saves(sandbox_name: str, game_id: str, cfg: config.AppConfig | None = None) -> dict:
    """The game's save sync: vault ``status`` (synced, conflict, new),
    ``last_sync``, ``pending_resolution``, ``running``, ``conflicts`` (per
    pair: mtimes and held snapshots), ``snapshots`` (newest first),
    ``problems`` (English) and ``pairs`` (host and session folder, and for
    a host folder that is missing ``missing``: create, pending or problem,
    with ``reason``)."""
    sc = _sandbox(sandbox_name, app_config(cfg))
    g = _game(sc, game_id)
    st = savesync.status(config.saves_vault(sc.name, g.id))
    conflicts = {k: v for k, v in (st.get("conflicts") or {}).items() if isinstance(v, dict)}
    held = {n for v in conflicts.values()
            for n in (v.get("host_snapshot"), v.get("sandbox_snapshot")) if n}
    pairs = []
    for i, pair in enumerate(g.saves):
        host = games.host_save_path(pair)
        missing, reason = "", ""
        if pair.host.strip() and host.is_absolute() and not host.is_dir():
            missing, reason = games.missing_host_folder(
                host, games.pair_synced(sc.name, g, i))
        pairs.append({"host": pair.host, "sandbox": pair.sandbox,
                      "default": (games.default_sandbox_path(g, pair.host)
                                  if pair.host.strip() else ""),
                      "missing": missing, "reason": reason})
    return {"status": st["status"], "last_sync": st.get("last_sync"),
            "pending_resolution": st.get("pending_resolution"),
            "running": st.get("running"), "conflicts": conflicts,
            "snapshots": [_snapshot(n, held) for n in reversed(st["snapshots"])],
            "problems": [_plain(p, g) for p in games.save_problems(g, sc.extra_mounts)],
            "pairs": pairs}


@public("games.save_command")
def save_command(sandbox_name: str, game_id: str, action: str, arg: str = "",
                 cfg: config.AppConfig | None = None) -> str:
    """``resolve`` (arg host or sandbox), ``restore`` (arg a snapshot) or
    ``sync`` (:meth:`Session.save_command`); returns its message. A refusal
    (host lock, game running, session stopped) is ``refused`` (409)."""
    if action not in ("resolve", "restore", "sync"):
        raise FieldErrors({"action": "resolve, restore or sync"})
    if not isinstance(arg, str):
        raise FieldErrors({"arg": "must be a string"})
    sc = _sandbox(sandbox_name, app_config(cfg))
    _game(sc, game_id)
    try:
        return Session(sc).save_command(game_id, action, arg)
    except ValueError as e:
        raise FieldErrors({"arg": str(e)}) from None
    except RuntimeError as e:
        raise ActionError("refused", str(e), 409) from None


def own_prefixes(g: config.GameEntry, home: Path) -> list[tuple[Path, str, str]]:
    """``(folder on the host, side, shown)`` of the game's own Wine prefix
    when it exists: in the sandbox (proton, umu without a host prefix) at
    ``home``, or the entry's umu prefix on the host. ``shown`` is the
    sandbox-relative spelling for the sandbox side, ``~/...`` else."""
    root = games.prefix_root(g)
    if not root:
        return []
    ch = PurePosixPath(games.CONTAINER_HOME)
    r = PurePosixPath(root)
    if r.is_relative_to(ch):
        path = home / r.relative_to(ch)
        apps = ch / games.STEAM_DIR / "steamapps"
        shown = (str(r.relative_to(apps)) if r.is_relative_to(apps)
                 else "${SANDBOX_HOME}/" + str(r.relative_to(ch)))
        return [(path, "sandbox", shown)] if (path / "drive_c").is_dir() else []
    path = Path(root)
    if (path / "drive_c").is_dir():
        return [(path, "host", gamescan.home_relative(path))]
    return []


@public("games.save_candidates")
def save_candidates(sandbox_name: str, game_id: str, prefix: str = "",
                    cfg: config.AppConfig | None = None) -> list[dict]:
    """Save-like folders of a Wine prefix (:func:`games.prefix_save_candidates`),
    newest first: of the game's own prefix (:func:`own_prefixes`), or of host
    prefix ``prefix`` (inside :func:`fs_roots`; its folder or ``drive_c``).
    Each: ``rel``, ``files``, ``size``, ``newest``, ``side``, ``shown``
    (the prefix), ``sandbox`` (the session path for the pair) and ``host``
    (the host folder for a host prefix, None for a sandbox one). Walks the
    prefix: run it as a job."""
    c = app_config(cfg)
    sc = _sandbox(sandbox_name, c)
    g = _game(sc, game_id)
    if prefix:
        pfx = checked_path(prefix, fs_roots(c), "prefix", fenced(c))
        if pfx.name == "drive_c":
            pfx = pfx.parent
        if not (pfx / "drive_c/users").is_dir():
            raise FieldErrors({"prefix": f"{pfx} is no Wine prefix: it has no "
                                         "drive_c/users"})
        found = [(pfx, "host", gamescan.home_relative(pfx))]
    else:
        found = own_prefixes(g, sc.home_dir())
    out = []
    for pfx, side, shown in found:
        for cand in games.prefix_save_candidates(pfx):
            out.append({
                "rel": cand.rel, "files": cand.files, "size": cand.size,
                "newest": cand.newest, "side": side, "shown": shown,
                "sandbox": f"{games.PREFIX_TOKEN}/drive_c/users/steamuser/{cand.rel}",
                "host": (gamescan.home_relative(cand.path.resolve())
                         if side == "host" else None)})
    return out


@public("games.own_add")
def own_add(sandbox_name: str, data: dict, path: str, original_id: str | None = None,
            cfg: config.AppConfig | None = None) -> dict:
    """The ``own_files`` line the editor's *Add file* adds for ``path``
    (:func:`takeover.own_entries`), checked against the entry as the editor
    holds it: the stored game ``original_id`` (None: a new one) with the
    fields ``data`` names. Writes nothing, Save stores the list. Returns
    ``{line, host}``; :class:`FieldErrors` on ``path`` for a file listed
    already or one outside every folder the session shares live."""
    if not isinstance(data, dict):
        raise FieldErrors({"game": "must be an object"})
    if not isinstance(path, str) or not path.strip():
        raise FieldErrors({"path": "required"})
    if errors := _shape_errors({k: v for k, v in data.items() if k != "id"}, False):
        raise FieldErrors(errors)
    sc = _sandbox(sandbox_name, app_config(cfg))
    g = _merged(_game(sc, original_id) if original_id is not None else None, data)
    line = takeover.own_entries([path])[0]
    host = games.own_file_path(line)
    if any(games.own_file_path(x) == host for x in g.own_files):
        raise FieldErrors({"path": f"{host} is listed already"})
    probe = dataclasses.replace(g, own_files=[line])
    problems = games.own_file_problems(probe)
    if problems:
        raise FieldErrors({"path": _plain(problems[0], probe)})
    return {"line": line, "host": host}


@public("games.own_reset")
def own_reset(sandbox_name: str, game_id: str, path: str,
              cfg: config.AppConfig | None = None) -> dict:
    """Copy the desktop file ``path`` (an ``own_files`` entry of the saved
    game) over the sandbox's copy; a running session keeps the old file
    until its next start. Refused (``own_refused``, 409) while the file's
    folder is not shared live or the desktop file is gone or no regular
    file. Returns the file's state as :func:`list_games` shows it."""
    sc = _sandbox(sandbox_name, app_config(cfg))
    g = _game(sc, game_id)
    if not isinstance(path, str) or not path.strip():
        raise FieldErrors({"path": "required"})
    want = games.own_file_path(path)
    line = next((x for x in g.own_files if games.own_file_path(x) == want), None)
    if line is None:
        raise NotFound(detail=f"{path} is no own file of '{g.id}'")
    probe = dataclasses.replace(g, own_files=[line])
    if games.own_file_problems(probe):
        raise ActionError("own_refused", _plain(games.own_file_problems(probe)[0], g), 409)
    host = Path(want)
    if games.not_regular_file(host) or not host.exists():
        raise ActionError("own_refused", f"{host} is gone or no regular file on "
                          "the desktop", 409)
    try:
        games.reset_own_copy(sc.name, g, host)
    except OSError as e:
        raise ActionError("own_failed", f"{host}: {e.strerror or e}", 500) from None
    return next(o for o in _own_state(sc, probe))


@dataclasses.dataclass(frozen=True)
class _OwnTarget:
    sc: config.SessionConfig
    probe: config.GameEntry     # the entry with this one own file
    host: Path                  # the desktop file
    folder: Path                # the game's own-copy folder, resolved
    copy: Path                  # the sandbox's copy in ``folder``


def _too_large(what: str) -> ActionError:
    return ActionError("too_large", f"{what} is larger than {OWN_TEXT_MAX} bytes; "
                       "edit it on the host", 413)


def _own_target(sandbox_name: str, game_id: str, path: str,
                cfg: config.AppConfig | None) -> _OwnTarget:
    """The own file ``path`` of the saved game: listed in its ``own_files``
    (any spelling of the listed file), in a folder the session shares live
    (resolved, so a link inside the folder leaves it), no link or folder on
    the desktop, outside every :func:`fenced` folder; its own-copy folder
    resolves inside ``OWN_ROOT``. Names are validated before any path is
    built."""
    try:
        config.validate_client_name(sandbox_name)
    except (TypeError, ValueError):
        raise FieldErrors({"sandbox": "not a sandbox name"}) from None
    _checked_id(game_id)
    if not isinstance(path, str) or _has_control(path) or not path.strip():
        raise FieldErrors({"path": "must be a path"})
    c = app_config(cfg)
    sc = _sandbox(sandbox_name, c)
    g = _game(sc, game_id)
    want = games.own_file_path(path)
    line = next((x for x in g.own_files if games.own_file_path(x) == want), None)
    if line is None:
        raise NotFound(detail=f"{path} is no own file of '{g.id}'")
    probe = dataclasses.replace(g, own_files=[line])
    problems = games.own_file_problems(probe)
    if problems:
        raise ActionError("own_refused", _plain(problems[0], g), 409)
    host = Path(want)
    if games.not_regular_file(host):
        raise ActionError("own_refused", f"{host} is a link or a folder on the desktop: "
                          "the session never uses a copy of it", 409)
    real = Path(os.path.realpath(host))
    if any(real.is_relative_to(f) for f in fenced(c)):
        raise _forbidden(f"{real} lies in a sandbox HOME")
    live = [Path(os.path.realpath(r.path)) for r in games.game_mount_rows(probe) if r.writable]
    if not any(real.is_relative_to(r) for r in live):
        raise _forbidden(f"{host} leaves its shared folder through a link")
    folder = Path(os.path.realpath(config.OWN_ROOT)) / sc.name / g.id
    copy = config.own_copy_path(sc.name, g.id, want)
    if Path(os.path.realpath(copy.parent)) != folder:
        raise _forbidden(f"{copy.parent} resolves outside {config.OWN_ROOT}")
    return _OwnTarget(sc, probe, host, folder, folder / copy.name)


def _read_text_file(path: Path, what: str) -> bytes | None:
    """The bytes of regular file ``path``, None when it does not exist.
    Opened without following a link (one planted after the checks would
    read anything) and non-blocking (a FIFO would hold the thread)."""
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
    except FileNotFoundError:
        return None
    except OSError as e:
        raise _forbidden(f"{path}: {e.strerror or e}") from None
    with os.fdopen(fd, "rb") as f:
        st = os.fstat(f.fileno())
        if not stat.S_ISREG(st.st_mode):
            raise _forbidden(f"{path} is no regular file")
        if st.st_size > OWN_TEXT_MAX:
            raise _too_large(what)
        data = f.read(OWN_TEXT_MAX + 1)
    if len(data) > OWN_TEXT_MAX:
        raise _too_large(what)
    return data


@public("games.own_read")
def own_read(sandbox_name: str, game_id: str, path: str,
             cfg: config.AppConfig | None = None) -> dict:
    """The text of own file ``path`` of the saved game: the sandbox's copy,
    or the desktop file while no copy exists (the first save makes it).
    Returns ``{path, host, text, size, source, max, newline}``; ``source``
    is ``copy`` or ``desktop``, ``newline`` the file's line break (CRLF
    when it has one, else a lone CR, else LF) for :func:`own_write`. Refused (``too_large``, 413) above
    :data:`OWN_TEXT_MAX` bytes, ``not_text`` (422) for anything but UTF-8
    text, ``own_refused`` (409) for a file the session gives no copy, and
    ``forbidden`` (403) through a link."""
    t = _own_target(sandbox_name, game_id, path, cfg)
    data, source = _read_text_file(t.copy, "the sandbox's copy"), "copy"
    if data is None:
        data, source = _read_text_file(t.host, "the desktop file"), "desktop"
    if data is None:
        raise ActionError("own_refused", f"{t.host} is gone on the desktop and has no "
                          "copy in this sandbox", 409)
    try:
        text: str | None = data.decode("utf-8")
    except UnicodeDecodeError:
        text = None
    if text is None or _NOT_TEXT.search(text):
        raise ActionError("not_text", f"{t.host} is no UTF-8 text file; edit it on the "
                          "host", 422)
    newline = next((n for n in _NEWLINES if n in text), "\n")
    return {"path": gamescan.home_relative(t.host), "host": str(t.host), "text": text,
            "size": len(data), "source": source, "max": OWN_TEXT_MAX, "newline": newline}


@public("games.own_write")
def own_write(sandbox_name: str, game_id: str, path: str, text: str,
              newline: str = "", cfg: config.AppConfig | None = None) -> dict:
    """Write ``text`` (UTF-8) as the sandbox's copy of own file ``path``;
    the desktop file stays. ``newline`` (one of :func:`own_read`'s) turns
    every line break of ``text`` into it: a browser text area hands back
    LF only, so without it a CRLF file silently turns LF. "" writes the
    text as sent. Atomic: a temp file of its own in the copy's folder,
    created without following a link, renamed over the copy. A running
    session keeps the old file until its next start. Refusals as
    :func:`own_read`. Returns the file's state as :func:`list_games` shows
    it."""
    if not isinstance(text, str) or _NOT_TEXT.search(text):
        raise FieldErrors({"text": "text without control characters other than tab "
                                   "and line breaks"})
    if newline not in ("", *_NEWLINES):
        raise FieldErrors({"newline": "must be \\n, \\r\\n or \\r"})
    if newline:
        text = _LINE_BREAK.sub(newline, text)
    try:
        data = text.encode("utf-8")
    except UnicodeEncodeError:
        # A lone surrogate, which JSON can carry and UTF-8 cannot.
        raise FieldErrors({"text": "not valid Unicode text"}) from None
    if len(data) > OWN_TEXT_MAX:
        raise _too_large("the text")
    t = _own_target(sandbox_name, game_id, path, cfg)
    if not os.path.lexists(t.copy) and not t.host.exists():
        raise ActionError("own_refused", f"{t.host} is gone on the desktop", 409)
    t.folder.mkdir(parents=True, exist_ok=True)
    if Path(os.path.realpath(t.folder)) != t.folder:
        raise _forbidden(f"{t.folder} resolves elsewhere")
    try:
        mode = os.lstat(t.copy).st_mode
    except FileNotFoundError:
        mode = stat.S_IFREG | (t.host.stat().st_mode & 0o777)
    if not stat.S_ISREG(mode):
        raise _forbidden(f"{t.copy} is no regular file")
    # mkstemp: O_EXCL and O_NOFOLLOW, a name no parallel save shares (the
    # web serves requests on threads; a shared name lets one save rename
    # the other's half-written file over the copy).
    tmp: Path | None = None
    try:
        fd, name = tempfile.mkstemp(dir=t.folder, prefix=f".{t.copy.name}.",
                                    suffix=".podstage-edit")
        tmp = Path(name)
        with os.fdopen(fd, "wb") as f:
            os.fchmod(f.fileno(), stat.S_IMODE(mode) or 0o644)
            f.write(data)
        os.replace(tmp, t.copy)
    except OSError as e:
        raise ActionError("own_failed", f"{t.copy}: {e.strerror or e}", 500) from None
    finally:
        if tmp is not None:
            tmp.unlink(missing_ok=True)
    return next(iter(_own_state(t.sc, t.probe)))


@public("games.mo2_starts")
def mo2_starts(sandbox_name: str, target: str, args: str = "",
               cfg: config.AppConfig | None = None) -> dict:
    """MO2's start choices for start file ``target`` as the editor holds it
    (saved or typed): ``{"mo2": {titles, start}}`` when it is
    ``ModOrganizer.exe`` with its ini, ``start`` the direct start in
    ``args`` ("" the MO2 window); ``{"mo2": None}`` otherwise. A target no
    game of the sandbox names must lie inside :func:`fs_roots`; none inside
    a :func:`fenced` folder is read."""
    for key, value in (("target", target), ("args", args)):
        if not isinstance(value, str) or _has_control(value):
            raise FieldErrors({key: "must be a string"})
    c = app_config(cfg)
    sc = _sandbox(sandbox_name, c)
    raw = games.expand(target.strip())
    if not raw.startswith("/") or Path(raw).name.lower() != "modorganizer.exe":
        return {"mo2": None}
    real = Path(os.path.realpath(raw))
    saved = {os.path.realpath(games.target(g)) for g in sc.games
             if games.target(g).startswith("/")}
    fence = fenced(c)
    if str(real) in saved:
        if any(real.is_relative_to(f) for f in fence):
            raise _forbidden(f"{real} lies in a sandbox HOME")
    else:
        checked_path(raw, fs_roots(c), "target", fence)
    info = mo2.read_mo2(real)
    if info is None:
        return {"mo2": None}
    return {"mo2": {"titles": list(info.titles), "start": takeover.mo2_start(args)}}


# -- artwork -------------------------------------------------------------------

@dataclasses.dataclass(frozen=True)
class _ArtView:
    roots: list[Path]
    fence: list[Path]


def _art_view(cfg: config.AppConfig) -> _ArtView:
    return _ArtView([*fs_roots(cfg), Path(os.path.realpath(config.ART_DIR))], fenced(cfg))


def _art_file(g: config.GameEntry, slot: str, view: _ArtView) -> Path | None:
    """The resolved file of ``g.art[slot]`` when it may be served: a
    regular png or jpg file inside :func:`fs_roots` or ``ART_DIR``, outside
    every :func:`fenced` folder. Checks names and type, never reads it."""
    raw = g.art.get(slot, "")
    if slot not in config.ART_SLOTS or not isinstance(raw, str) or not raw.strip():
        return None
    p = Path(games.expand(raw.strip()))
    if not p.is_absolute():
        return None
    real = Path(os.path.realpath(p))
    if real.suffix.lower() not in _ART_SUFFIXES:
        return None
    if any(real.is_relative_to(f) for f in view.fence):
        return None
    if not any(real.is_relative_to(r) for r in view.roots):
        return None
    return real if real.is_file() else None


@public("games.art")
def art_path(sandbox_name: str, game_id: str, slot: str,
             cfg: config.AppConfig | None = None) -> Path:
    """The file the game's ``art[slot]`` names, when :func:`_art_file`
    allows it; :class:`NotFound` otherwise. The caller opens it without
    following a link and checks it is still a regular image."""
    c = app_config(cfg)
    g = _game(_sandbox(sandbox_name, c), game_id)
    real = _art_file(g, slot, _art_view(c))
    if real is None:
        raise NotFound(detail=f"no artwork '{slot}' for '{game_id}'")
    return real


def image_suffix(data: bytes) -> str:
    """``.png`` or ``.jpg`` by the magic bytes, "" for anything else."""
    return next((s for s, magic in _MAGIC.items() if data.startswith(magic)), "")


def _art_folder(sandbox_name: str) -> Path:
    """``ART_DIR/<sandbox>`` resolved, built from a validated name only;
    ``forbidden`` when a link takes it elsewhere."""
    try:
        config.validate_client_name(sandbox_name)
    except (TypeError, ValueError):
        raise FieldErrors({"sandbox": "not a sandbox name"}) from None
    root = Path(os.path.realpath(config.ART_DIR))
    folder = root / sandbox_name
    if Path(os.path.realpath(folder)) != folder:
        raise _forbidden(f"{folder} resolves outside {root}")
    return folder


def _checked_id(game_id: str) -> str:
    if not isinstance(game_id, str) or not _GAME_ID.fullmatch(game_id):
        raise FieldErrors({"id": "not a game id"})
    return game_id


@public("games.store_art")
def store_art(sandbox_name: str, game_id: str, slot: str, data: bytes,
              cfg: config.AppConfig | None = None) -> str:
    """Stage an uploaded picture as ``ART_DIR/<sandbox>/staged/<game id>-
    <slot>`` with the suffix its magic bytes name and return the path for
    the editor's ``art[slot]``. The entry and its stored picture stay as
    they are: :func:`save_game` of that path keeps it. Sandbox name, game
    id and slot are validated before any path is built (the config does
    not validate them on load); the target folder must resolve to itself
    before anything is created or written."""
    if slot not in config.ART_SLOTS:
        raise FieldErrors({"slot": "one of " + ", ".join(config.ART_SLOTS)})
    folder = _art_folder(sandbox_name) / ART_STAGED
    _checked_id(game_id)
    _game(_sandbox(sandbox_name, app_config(cfg)), game_id)
    if not isinstance(data, bytes) or not data:
        raise FieldErrors({"data": "empty"})
    if len(data) > ART_UPLOAD_MAX:
        raise FieldErrors({"data": f"at most {ART_UPLOAD_MAX} bytes"})
    kind = image_suffix(data)
    if not kind:
        raise FieldErrors({"data": "not a PNG or JPEG picture"})
    if Path(os.path.realpath(folder)) != folder:
        raise _forbidden(f"{folder} resolves outside {config.ART_DIR}")
    folder.mkdir(parents=True, exist_ok=True)
    dest = folder / f"{game_id}-{slot}{kind}"
    if Path(os.path.realpath(folder)) != folder or dest.parent != folder:
        raise _forbidden(f"{dest} resolves outside {config.ART_DIR}")
    _prune_staged(folder)
    # mkstemp, not a fixed name: two uploads to one game and slot on two
    # request threads would write into one temp file and rename a mix.
    fd, name = tempfile.mkstemp(dir=folder, prefix=f".{dest.name}.", suffix=".podstage-tmp")
    tmp = Path(name)
    try:
        with os.fdopen(fd, "wb") as f:
            os.fchmod(f.fileno(), 0o644)
            f.write(data)
        os.replace(tmp, dest)
    finally:
        tmp.unlink(missing_ok=True)
    for other in _MAGIC:
        if other != kind:
            (folder / f"{game_id}-{slot}{other}").unlink(missing_ok=True)
    return str(dest)


def _prune_staged(folder: Path) -> None:
    """Delete staged uploads older than :data:`ART_STAGED_TTL` (an editor
    closed without Save)."""
    cutoff = time.time() - ART_STAGED_TTL
    try:
        with os.scandir(folder) as it:
            old = [e.path for e in it
                   if e.is_file(follow_symlinks=False) and e.stat(follow_symlinks=False).st_mtime < cutoff]
    except OSError:
        return
    for path in old:
        try:
            os.unlink(path)
        except OSError:
            pass


def _staged_art(sandbox_name: str, g: config.GameEntry) -> list[tuple[str, Path, Path]]:
    """``(slot, staged file, stored name)`` for each ``g.art`` value that
    is this entry's staged upload for that slot. The stored name carries a
    hash of the content: it never overwrites a picture another entry
    references."""
    try:
        folder = _art_folder(sandbox_name)
        _checked_id(g.id)
    except (ActionError, FieldErrors):
        return []
    out = []
    for slot, raw in g.art.items():
        if slot not in config.ART_SLOTS or not isinstance(raw, str):
            continue
        src = Path(os.path.realpath(games.expand(raw.strip()))) if raw.strip() else None
        if src is None or src.parent != folder / ART_STAGED or src.suffix not in _MAGIC \
                or src.name != f"{g.id}-{slot}{src.suffix}" or not src.is_file():
            continue
        digest = hashlib.sha256(src.read_bytes()).hexdigest()[:12]
        out.append((slot, src, folder / f"{g.id}-{slot}-{digest}{src.suffix}"))
    return out


def _staged_files(sandbox_name: str, game_id: str) -> list[Path]:
    """Every staged upload of game ``game_id``, [] for names that are no
    sandbox name or game id."""
    try:
        folder = _art_folder(sandbox_name) / ART_STAGED
        _checked_id(game_id)
    except (ActionError, FieldErrors):
        return []
    return [p for slot in config.ART_SLOTS for suffix in _MAGIC
            if (p := folder / f"{game_id}-{slot}{suffix}").is_file()]


def _foreign_staged(g: config.GameEntry, picked: set[str]) -> list[str]:
    """Slots of ``g.art`` outside ``picked`` (the slots holding ``g``'s own
    upload, :func:`_staged_art`) that name a staged upload: another slot's
    or game's, or one that is gone. Save would store a path that the next
    upload, Cancel or prune deletes."""
    root = Path(os.path.realpath(config.ART_DIR))
    out = []
    for slot, raw in g.art.items():
        if not isinstance(raw, str) or not raw.strip() or slot in picked:
            continue
        p = Path(os.path.realpath(games.expand(raw.strip())))
        if p.parent.name == ART_STAGED and p.parent.parent.parent == root:
            out.append(slot)
    return out


@public("games.discard_art")
def discard_art(sandbox_name: str, game_id: str,
                cfg: config.AppConfig | None = None) -> dict:
    """Delete the game's staged uploads: the editor closed without Save.
    The entry and its stored pictures stay. Returns ``{discarded}``, the
    number of files deleted."""
    _art_folder(sandbox_name)
    _checked_id(game_id)
    _sandbox(sandbox_name, app_config(cfg))
    staged = _staged_files(sandbox_name, game_id)
    _unlink_all(staged)
    return {"discarded": len(staged)}


def merged_art(form: dict, orig: dict, stored: dict) -> dict:
    """The ``art`` a whole-entry save sends: a slot the form changed against
    ``orig`` (the entry it loaded) takes the form's value, every other slot
    the ``stored`` one. Sent as loaded, a slot the web changed meanwhile
    would point back at a picture its Save deleted."""
    out = dict(stored)
    for slot in set(form) | set(orig):
        if form.get(slot) == orig.get(slot):
            continue
        if slot in form:
            out[slot] = form[slot]
        else:
            out.pop(slot, None)
    return out


def _art_refs(c: config.AppConfig) -> set[str]:
    return {os.path.realpath(games.expand(v.strip())) for sc in c.sessions for g in sc.games
            for v in g.art.values() if isinstance(v, str) and v.strip()}


def _unreferenced_art(c: config.AppConfig, entries: list[config.GameEntry]) -> list[Path]:
    """Stored uploads (``ART_DIR/<sandbox>/<file>``, any sandbox: a copied
    entry names the source's file) that ``entries`` named and no entry of
    ``c`` names any more."""
    root = Path(os.path.realpath(config.ART_DIR))
    refs = _art_refs(c)
    out = []
    for g in entries:
        for v in g.art.values():
            if not isinstance(v, str) or not v.strip():
                continue
            p = Path(os.path.realpath(games.expand(v.strip())))
            if p.parent.parent == root and str(p) not in refs and p not in out:
                out.append(p)
    return out


def _store_copy(src: Path, stored: Path) -> None:
    """Copy staged ``src`` to ``stored`` (tmp + rename). Runs before the
    config write: a refused write leaves an unreferenced file, never an
    entry naming a missing one."""
    if stored.is_file():
        return
    tmp = stored.with_name(stored.name + ".podstage-tmp")
    try:
        tmp.write_bytes(src.read_bytes())
        os.replace(tmp, stored)
    finally:
        tmp.unlink(missing_ok=True)


def _unlink_all(paths: list[Path]) -> None:
    for p in paths:
        try:
            p.unlink(missing_ok=True)
        except OSError:
            pass
