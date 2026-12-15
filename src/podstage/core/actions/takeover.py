"""Take a desktop non-Steam shortcut over into a sandbox game entry: the
desktop's shortcuts, a preview of the entry, the takeover.

The host Steam is only read (:mod:`core.hostshortcuts`); nothing below it is
written. The entry uses the desktop's game folder and Wine prefix in place,
so a takeover copies nothing and leaves the desktop Steam alone: a desktop
Steam with the sandbox's account is a question of the session start
(``desktop_steam_account``), not of the takeover. :func:`take_over` is
:func:`games.save_game` of the built entry: the editor Save's rules and
questions, ``library_rw`` for Steam's own Proton in an overlay sandbox
included.
"""

import dataclasses

from ... import config
from .. import gamescan, takeover
from ..hostshortcuts import HostShortcut
from . import app_config, games, public
from .types import ActionError, FieldErrors, NotFound


def _item(sc: config.SessionConfig, sh: HostShortcut, game_id: str) -> dict:
    state, reason = takeover.refusal(sc, sh, game_id or None)
    holder = next((g.id for g in sc.games
                   if g.desktop_appid == sh.appid and g.id != game_id), "")
    return {"appid": sh.appid, "name": sh.name, "exe": gamescan.home_relative(sh.exe),
            "start_dir": gamescan.home_relative(sh.start_dir) if sh.start_dir else "",
            "launch_options": sh.launch_options, "tool": sh.tool,
            "state": state, "reason": reason,
            "needs_library_rw": state == "ready" and takeover.needs_library_rw(sc, sh),
            "taken_by": holder, "art": sorted(sh.art)}


def _text(key: str, value: object) -> str:
    if not isinstance(value, str) or games._has_control(value):
        raise FieldErrors({key: "must be a string"})
    return value


@public("games.desktop_shortcuts")
def desktop_shortcuts(sandbox_name: str, game_id: str = "", target: str = "",
                      cfg: config.AppConfig | None = None) -> dict:
    """The desktop Steam's non-Steam shortcuts that start a Windows game:
    ``{items, other, reason}``; ``other`` counts the rest, ``reason`` says
    why the list is empty ("" otherwise, English). Each item: ``appid``,
    ``name``, ``exe`` and ``start_dir`` (``~/...``), ``launch_options``,
    ``tool``, ``state`` (``ready``, ``no_prefix``, ``tool_missing``,
    ``taken``, ``bad_path``) with ``reason`` (English, "" when ready),
    ``needs_library_rw``, ``taken_by`` (the game holding it in this sandbox)
    and ``art`` (Steam's picture slots). ``game_id`` is the entry being
    refilled: it holds its own shortcut without a second takeover. The
    shortcuts starting ``target`` or lying in its folder come first."""
    game_id, target = _text("game", game_id), _text("target", target)
    sc = games._sandbox(sandbox_name, app_config(cfg))
    if game_id:
        games._game(sc, game_id)
    found = games._desktop()
    items = takeover.order_for(found.items, target) if target.strip() else found.items
    return {"items": [_item(sc, sh, game_id) for sh in items],
            "other": found.other, "reason": found.reason}


def _build(sandbox_name: str, appid: object, game_id: object, name: object,
           cfg: config.AppConfig | None) -> tuple[HostShortcut, takeover.Takeover]:
    if not isinstance(appid, int) or isinstance(appid, bool):
        raise FieldErrors({"appid": "must be the shortcut's app id"})
    game_id = _text("game", game_id)
    if name is not None and (err := games._name_error(name)):
        raise FieldErrors({"name": err})
    sc = games._sandbox(sandbox_name, app_config(cfg))
    if game_id:
        games._game(sc, game_id)
    found = games._desktop()
    sh = next((x for x in found.items if x.appid == appid), None)
    if sh is None:
        why = f": {found.reason}" if found.reason else ""
        raise NotFound(detail=f"no desktop shortcut {appid}{why}")
    assert name is None or isinstance(name, str)
    return sh, takeover.build(sc, sh, name=name, game_id=game_id or None)


@public("games.takeover_preview")
def takeover_preview(sandbox_name: str, appid: int, game_id: str = "",
                     name: str | None = None,
                     cfg: config.AppConfig | None = None) -> dict:
    """What :func:`take_over` of shortcut ``appid`` makes, nothing written:
    ``state`` and ``reason`` as :func:`desktop_shortcuts` has them,
    ``entry`` (the game's fields, None unless ready), ``needs_library_rw``,
    ``mo2`` (the start runs through MO2) with ``start`` ("" the MO2 window),
    ``own`` (own copies), ``not_taken`` (wrapper words left out) and
    ``lines`` (:func:`takeover.dry_run_lines`, English). Reads the MO2 ini
    and walks the game folder for artwork: run it as a job."""
    sh, t = _build(sandbox_name, appid, game_id, name, cfg)
    g = t.entry
    entry = None
    if g is not None:
        entry = dataclasses.asdict(g)
        entry["saves"] = [p.to_dict() for p in g.saves]
    return {"appid": sh.appid, "name": sh.name, "state": t.state,
            "reason": "" if g is not None else t.notes[0],
            "entry": entry, "needs_library_rw": t.needs_library_rw,
            "mo2": t.mo2 is not None, "start": t.start, "own": list(t.own),
            "not_taken": list(t.not_taken), "lines": takeover.dry_run_lines(t)}


@public("games.takeover")
def take_over(sandbox_name: str, appid: int, game_id: str = "", name: str | None = None,
              confirm: list[str] | tuple[str, ...] = (),
              cfg: config.AppConfig | None = None) -> dict:
    """Take shortcut ``appid`` over as a new game (``game_id`` "") or into
    game ``game_id``, whose fields it replaces except id and autostart (the
    editor's takeover). ``name`` None keeps the shortcut's. Refused with
    ``takeover_refused`` (409, ``extra["state"]``) unless the shortcut is
    ready; then :func:`games.save_game`, which writes nothing before every
    rule holds and every question in ``confirm`` is answered. Returns its
    answer."""
    confirmed = games._confirm_list(confirm)
    _sh, t = _build(sandbox_name, appid, game_id, name, cfg)
    if t.entry is None:
        raise ActionError("takeover_refused", t.notes[0], 409, {"state": t.state})
    data = {k: v for k, v in dataclasses.asdict(t.entry).items()
            if k not in ("id", "autostart")}
    data["saves"] = [p.to_dict() for p in t.entry.saves]
    return games.save_game(sandbox_name, data, game_id or None, confirmed)
