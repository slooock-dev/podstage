"""Game actions: save rules, delete, copy, host folder listing, artwork and
the save sync views (core.actions.games)."""

import builtins
import io
import os
from pathlib import Path

import pytest

from podstage import config
from podstage.config import AppConfig, GameEntry, SessionConfig
from podstage.core import games, sandbox
from podstage.core.actions import ActionError, FieldErrors, NotFound
from podstage.core.actions import games as ga
from podstage.core.hostshortcuts import HostShortcut, HostShortcuts


@pytest.fixture
def home(tmp_path, monkeypatch) -> Path:
    """The host home under tmp_path: the listing roots and ``~`` resolve
    there, never in the developer's home."""
    h = tmp_path / "home"
    h.mkdir()
    monkeypatch.setattr(Path, "home", lambda: h)
    return h


def _cfg(*sessions: SessionConfig, **kw) -> None:
    """The config with the sandbox root pinned under tmp_path: an action
    reading the config moves ``SESSIONS_HOME_ROOT`` to the file's root."""
    AppConfig(sessions=list(sessions) or [SessionConfig(name="deck")],
              sessions_home_root=str(config.SESSIONS_HOME_ROOT), **kw).save(config.CONFIG_FILE)


def _sb(name: str = "deck") -> SessionConfig:
    sc = AppConfig.load(config.CONFIG_FILE).get(name)
    assert sc is not None
    return sc


def _exe(home: Path, rel: str = "Games/Example/game.exe") -> Path:
    p = home / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_bytes(b"MZ")
    return p


def _add(name="Example Game", target="/opt/games/example/game.exe", **kw) -> dict:
    return ga.add_game("deck", {"name": name, "target": target, **kw})["game"]


def _taken_over(home: Path, tool: str = "GE-Proton-Example") -> GameEntry:
    """A desktop takeover: shared prefix, own file in the live game folder."""
    exe = _exe(home)
    (home / "compat/123/pfx").mkdir(parents=True)
    (exe.parent / "settings.ini").write_text("a=1")
    return GameEntry(id="example-game", name="Example Game", target=str(exe),
                     compat_tool=tool, mounts=[f"{exe.parent}:rw"],
                     shared_prefix=str(home / "compat/123"),
                     own_files=[str(exe.parent / "settings.ini")], desktop_appid=123)


# -- save ----------------------------------------------------------------------

def test_add_derives_the_id_and_returns_the_listed_entry(home):
    _cfg()
    g = _add()
    assert (g["id"], g["name"], g["status"], g["desktop"]) == (
        "example-game", "Example Game", "path_missing", False)
    assert _add()["id"] == "example-game-2"
    assert [x.id for x in _sb().games] == ["example-game", "example-game-2"]


def test_invalid_target_is_a_field_error_and_writes_nothing(home):
    _cfg()
    before = config.CONFIG_FILE.read_text()
    with pytest.raises(FieldErrors) as e:
        ga.add_game("deck", {"name": "Example Game", "target": ""})
    assert "target" in e.value.fields
    with pytest.raises(FieldErrors) as e:
        ga.add_game("deck", {"name": "Example Game", "target": "/opt/games/x.exe",
                             "kind": "dos"})
    assert "kind" in e.value.fields
    with pytest.raises(FieldErrors) as e:
        _add(mounts=["/usr"])
    assert "game" in e.value.fields
    assert config.CONFIG_FILE.read_text() == before


def test_name_is_capped_and_has_no_control_characters(home):
    _cfg()
    for bad in ("x" * (ga.NAME_MAX + 1), "Example\nGame", "Example\u200eGame", "  "):
        with pytest.raises(FieldErrors) as e:
            _add(name=bad)
        assert "name" in e.value.fields, bad
    assert _add(name="x" * ga.NAME_MAX)["name"] == "x" * ga.NAME_MAX
    assert _add(name="Ünïcode Game")["id"] == "n-code-game"


def test_rename_needs_new_shortcut_id(home):
    _cfg()
    _add()
    with pytest.raises(ActionError) as e:
        ga.save_game("deck", {"name": "Renamed"}, "example-game")
    assert (e.value.code, e.value.status, e.value.extra["confirm"]) == (
        "confirm_needed", 409, ["new_shortcut_id"])
    assert _sb().games[0].name == "Example Game"
    out = ga.save_game("deck", {"name": "Renamed"}, "example-game",
                       confirm=["new_shortcut_id"])
    assert out["new_shortcut_id"] is True and _sb().games[0].name == "Renamed"
    # the id stays; args do not move the shortcut id
    out = ga.save_game("deck", {"args": "-windowed"}, "example-game")
    assert out["new_shortcut_id"] is False and out["game"]["id"] == "example-game"


def test_second_autostart_needs_autostart_moves(home):
    _cfg()
    _add(name="Example Game", autostart=True)
    _add(name="Second Game")
    with pytest.raises(ActionError) as e:
        ga.save_game("deck", {"autostart": True}, "second-game")
    assert e.value.extra == {"confirm": ["autostart_moves"],
                             "autostart_from": "Example Game"}
    out = ga.save_game("deck", {"autostart": True}, "second-game",
                       confirm=["autostart_moves"])
    assert out["autostart_from"] == "example-game"
    assert [g.id for g in _sb().games if g.autostart] == ["second-game"]


def test_patch_keeps_the_takeover_fields(home):
    g = _taken_over(home)
    _cfg(SessionConfig(name="deck", games=[g]))
    ga.save_game("deck", {"host_lock": "game\\.exe", "env": {"A": "1"}}, g.id)
    [got] = _sb().games
    assert (got.shared_prefix, got.own_files, got.desktop_appid, got.mounts) == (
        g.shared_prefix, g.own_files, 123, g.mounts)
    [item] = ga.list_games("deck")
    assert item["desktop"] and item["takes_over"]
    assert [o["path"] for o in item["own"]] == ["~/Games/Example/settings.ini"]
    assert item["own"][0]["live"] and item["own"][0]["copied"] is None


def test_a_shared_prefix_locks_the_saves(home):
    g = _taken_over(home)
    _cfg(SessionConfig(name="deck", games=[g]))
    with pytest.raises(FieldErrors) as e:
        ga.save_game("deck", {"saves": [{"host": str(home / "saves")}]}, g.id)
    assert "saves are the desktop's" in e.value.fields["game"]


def test_detach_clears_the_desktop_mark(home):
    g = _taken_over(home)
    _cfg(SessionConfig(name="deck", games=[g]))
    ga.save_game("deck", {"shared_prefix": ""}, g.id)
    [got] = _sb().games
    assert (got.shared_prefix, got.desktop_appid) == ("", 0)


def test_removed_own_file_drops_its_copy_after_the_write(home):
    g = _taken_over(home)
    _cfg(SessionConfig(name="deck", games=[g]))
    copy = games.ensure_own_copy("deck", g, Path(g.own_files[0]))
    out = ga.save_game("deck", {"own_files": []}, g.id)
    assert out["dropped_own"] == [g.own_files[0]] and not copy.exists()


def test_official_proton_takeover_needs_library_rw(home):
    g = _taken_over(home, tool="proton_experimental")
    _cfg(SessionConfig(name="deck"))
    data = {k: v for k, v in g.to_dict().items() if k != "id"}
    with pytest.raises(ActionError) as e:
        ga.add_game("deck", data)
    assert e.value.extra["confirm"] == ["library_rw"] and not _sb().library_rw
    out = ga.add_game("deck", data, confirm=["library_rw"])
    assert out["library_rw"] is True and _sb().library_rw
    assert _sb().games[0].desktop_appid == 123


def test_mo2_start_swaps_the_direct_start(home):
    mo = _exe(home, "mods/ExampleList/ModOrganizer.exe")
    (mo.parent / "ModOrganizer.ini").write_text(
        "[customExecutables]\nsize=2\n1\\title=Play Game\n1\\binary=C:/g/game.exe\n"
        "2\\title=Other Tool\n2\\binary=C:/g/tool.exe\n")
    _cfg()
    _add(target=str(mo), args='"moshortcut://:Play Game"')
    [item] = ga.list_games("deck")
    assert item["mo2"] == {"titles": ["Play Game", "Other Tool"], "start": "Play Game"}
    ga.save_game("deck", {"mo2_start": "Other Tool"}, "example-game")
    assert _sb().games[0].args == '"moshortcut://:Other Tool"'
    ga.save_game("deck", {"mo2_start": ""}, "example-game")
    assert _sb().games[0].args == ""
    _add(name="Plain Game")
    with pytest.raises(FieldErrors) as e:
        ga.save_game("deck", {"mo2_start": "Play Game"}, "plain-game")
    assert "mo2_start" in e.value.fields


def test_unknown_fields_and_bad_shapes(home):
    _cfg()
    _add()
    with pytest.raises(FieldErrors) as e:
        ga.save_game("deck", {"id": "other", "status": "ready", "env": {"1A": "x"},
                              "saves": [{"host": 1}], "autostart": "yes"}, "example-game")
    assert set(e.value.fields) == {"id", "status", "env", "saves", "autostart"}
    with pytest.raises(NotFound):
        ga.save_game("deck", {"args": ""}, "nope")
    with pytest.raises(NotFound):
        ga.add_game("tv", {"name": "x", "target": "/opt/games/x"})


# -- list, delete, copy --------------------------------------------------------

def test_list_status_and_problems(home, tmp_path):
    _cfg(SessionConfig(name="deck", games=[
        GameEntry(id="gone", name="Gone", target=str(tmp_path / "nothing.exe")),
        GameEntry(id="here", name="Here", target=str(_exe(home)), autostart=True)]))
    login = sandbox.LOGINUSERS
    f = _sb().home_dir() / login
    f.parent.mkdir(parents=True)
    f.write_text('"AccountName" "x"')
    assert [(g["id"], g["status"]) for g in ga.list_games("deck")] == [
        ("gone", "path_missing"), ("here", "autostart")]


def test_delete_drops_the_own_copies(home):
    g = _taken_over(home)
    _cfg(SessionConfig(name="deck", games=[g]))
    copy = games.ensure_own_copy("deck", g, Path(g.own_files[0]))
    assert ga.delete_game("deck", g.id) == {"id": g.id, "own_error": ""}
    assert _sb().games == [] and not copy.exists()
    with pytest.raises(NotFound):
        ga.delete_game("deck", g.id)


def test_copy_skips_official_proton_into_an_overlay_sandbox(home):
    g = _taken_over(home, tool="proton_experimental")
    plain = GameEntry(id="plain", name="Plain", target="/opt/games/plain.exe",
                      autostart=True)
    _cfg(SessionConfig(name="deck", library_rw=True, games=[g, plain]),
         SessionConfig(name="tv"))
    out = ga.copy_games("deck", [g.id, "plain", "nope"], "tv")
    assert out["copied"] == [{"id": "plain", "as": "plain"}]
    assert [(s["id"], s["code"]) for s in out["skipped"]] == [
        (g.id, "library_rw"), ("nope", "not_found")]
    assert ga.copy_games("deck", ["plain"], "tv")["copied"] == [{"id": "plain", "as": "plain-2"}]
    assert [x.autostart for x in _sb("tv").games] == [False, False]
    with pytest.raises(FieldErrors):
        ga.copy_games("deck", ["plain"], "deck")


# -- fs_list -------------------------------------------------------------------

def test_fs_list_of_the_home_names_entries_without_dot_entries(home):
    _cfg()
    (home / "Games").mkdir()
    (home / ".ssh").mkdir()
    (home / "notes.txt").write_text("x")
    (home / ".hidden").write_text("x")
    out = ga.fs_list(str(home), "file")
    assert out["entries"] == [{"name": "Games", "dir": True},
                              {"name": "notes.txt", "dir": False}]
    assert ga.fs_list("~", "dir")["entries"] == [{"name": "Games", "dir": True}]
    assert ga.fs_list("", "dir")["entries"] == [{"name": str(home), "dir": True}]


def test_fs_list_refuses_everything_outside_the_roots(home, tmp_path):
    _cfg()
    homes = config.SESSIONS_HOME_ROOT / "deck"
    homes.mkdir(parents=True)
    (home / "etc-link").symlink_to("/etc")
    (home / ".ssh").mkdir()
    for path in (str(homes), "/etc", str(home / "etc-link"), f"{home}/../../etc",
                 str(home / ".ssh")):
        with pytest.raises(ActionError) as e:
            ga.fs_list(path, "dir")
        assert (e.value.code, e.value.status) == ("forbidden", 403), path


def test_fs_list_refuses_the_homes_root_inside_the_home(home, monkeypatch):
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", home / "homes")
    _cfg()
    (home / "homes/deck").mkdir(parents=True)
    with pytest.raises(ActionError):
        ga.fs_list(str(home / "homes"), "dir")
    assert ga.fs_list(str(home), "dir")["entries"] == [{"name": "homes", "dir": True}]


def test_fs_list_never_opens_a_file(home, monkeypatch):
    _cfg()
    (home / "Games").mkdir()
    (home / "Games/readme.txt").write_text("secret")
    cfg = AppConfig.load(config.CONFIG_FILE)

    def no_open(*_a, **_kw):
        raise AssertionError("fs_list opened a file")

    monkeypatch.setattr(builtins, "open", no_open)
    monkeypatch.setattr(io, "open", no_open)
    monkeypatch.setattr(os, "open", no_open)
    assert ga.fs_list(str(home / "Games"), "file", cfg)["entries"] == [
        {"name": "readme.txt", "dir": False}]


def test_fs_roots_skip_system_game_dirs(home):
    _cfg(game_dirs=["/etc", "/usr/share", "~/Games", "/"])
    (home / "Games").mkdir()
    assert ga.fs_roots() == [home, home / "Games"]


def test_fs_list_refuses_an_absolute_sandbox_home(home):
    far = home / "sb"
    (far / "Games").mkdir(parents=True)
    (home / "Games").mkdir()
    _cfg(SessionConfig(name="deck"), SessionConfig(name="far", home=str(far)),
         game_dirs=[str(far / "Games")])
    assert ga.fs_roots() == [home]
    for path in (far, far / "Games", home / "sb-link"):
        if path.name == "sb-link":
            path.symlink_to(far)
        with pytest.raises(ActionError) as e:
            ga.fs_list(str(path), "dir")
        assert (e.value.code, e.value.status) == ("forbidden", 403), path
    with pytest.raises(ActionError):
        ga.scan([str(far / "Games")])
    # Names only: the folder shows in its parent, nothing below it.
    assert {"name": "sb", "dir": True} in ga.fs_list(str(home), "dir")["entries"]


def test_fs_roots_skip_hidden_game_dirs(home, monkeypatch):
    for rel in (".hidden/Games", "Games", ".local/share/Steam"):
        (home / rel).mkdir(parents=True)
    monkeypatch.setattr(ga, "_library_roots", lambda: [home / ".local/share/Steam"])
    _cfg(game_dirs=["~/.hidden/Games", "~/.hidden", "~/Games"])
    assert ga.fs_roots() == [home, home / "Games", home / ".local/share/Steam"]
    with pytest.raises(ActionError):
        ga.fs_list(str(home / ".hidden/Games"), "dir")
    assert ga.fs_list(str(home / ".local/share/Steam"), "dir")["path"] == str(
        home / ".local/share/Steam")


def test_fs_list_caps_the_entries(home, monkeypatch):
    _cfg()
    monkeypatch.setattr(ga, "FS_MAX_ENTRIES", 3)
    for i in range(5):
        (home / f"d{i}").mkdir()
    out = ga.fs_list(str(home), "dir")
    assert out["truncated"] and [e["name"] for e in out["entries"]] == ["d0", "d1", "d2"]


# -- artwork -------------------------------------------------------------------

def test_art_path_serves_only_config_referenced_images(home, png):
    cover = home / "Games/Example/cover.png"
    cover.parent.mkdir(parents=True)
    cover.write_bytes(png)
    _cfg(SessionConfig(name="deck", games=[GameEntry(
        id="example-game", name="Example Game", target="/opt/games/x.exe",
        art={"grid": "~/Games/Example/cover.png", "hero": "/etc/hostname",
             "logo": str(config.SESSIONS_HOME_ROOT / "deck/logo.png")})]))
    assert ga.art_path("deck", "example-game", "grid") == cover
    for slot in ("hero", "logo", "wide", "nope"):
        with pytest.raises(NotFound):
            ga.art_path("deck", "example-game", slot)
    assert ga.list_games("deck")[0]["art_slots"] == ["grid"]


def test_art_path_refuses_a_picture_in_an_absolute_sandbox_home(home, png):
    far = home / "sb"
    (far / "Pictures").mkdir(parents=True)
    (far / "Pictures/shot.png").write_bytes(png)
    _cfg(SessionConfig(name="deck", games=[GameEntry(
        id="example-game", name="Example Game", target="/opt/games/x.exe",
        art={"grid": str(far / "Pictures/shot.png")})]),
        SessionConfig(name="far", home=str(far)))
    with pytest.raises(NotFound):
        ga.art_path("deck", "example-game", "grid")
    assert ga.list_games("deck")[0]["art_slots"] == []


def _staged(sandbox: str = "deck", game_id: str = "example-game", slot: str = "grid",
            suffix: str = ".png") -> Path:
    return config.ART_DIR / sandbox / "staged" / f"{game_id}-{slot}{suffix}"


def test_store_art_stages_by_magic_bytes(home, tmp_path, png):
    _cfg()
    _add()
    with pytest.raises(FieldErrors):
        ga.store_art("deck", "example-game", "grid", b"<svg/>")
    with pytest.raises(FieldErrors):
        ga.store_art("deck", "example-game", "grid", b"")
    with pytest.raises(FieldErrors):
        ga.store_art("deck", "example-game", "cover", png)
    path = ga.store_art("deck", "example-game", "grid", png)
    assert Path(path) == _staged() and Path(path).read_bytes() == png
    written = [p for p in tmp_path.rglob("*") if p.is_file() and p.suffix == ".png"]
    assert written == [Path(path)]
    jpg = ga.store_art("deck", "example-game", "grid", b"\xff\xd8\xff\xe0rest")
    assert Path(jpg) == _staged(suffix=".jpg") and not Path(path).exists()
    assert _sb().games[0].art == {}
    with pytest.raises(NotFound):
        ga.store_art("deck", "nope", "grid", png)


def test_store_art_uploads_to_one_slot_do_not_share_a_temp_file(home, png, monkeypatch):
    """A second upload to the same game and slot lands between the first's
    write and rename (two request threads): both complete, the file is one
    of the two pictures whole."""
    _cfg()
    _add()
    other = png + b"second"
    real_replace = ga.os.replace
    nested: list[str] = []

    def replace(src, dst):
        if not nested:
            nested.append("")
            nested[0] = ga.store_art("deck", "example-game", "grid", other)
        real_replace(src, dst)
    monkeypatch.setattr(ga.os, "replace", replace)

    path = ga.store_art("deck", "example-game", "grid", png)
    assert nested == [path] and Path(path).read_bytes() == png
    assert [p.name for p in Path(path).parent.iterdir()] == [Path(path).name]


def test_store_art_caps_the_size(home, png, monkeypatch):
    _cfg()
    _add()
    monkeypatch.setattr(ga, "ART_UPLOAD_MAX", len(png) - 1)
    with pytest.raises(FieldErrors):
        ga.store_art("deck", "example-game", "grid", png)


@pytest.mark.parametrize("sandbox_name, game_id", [
    ("deck", "../x"), ("deck", "../../x"), ("deck", "x/../../y"),
    ("..", "example-game"), ("../deck", "example-game"), ("deck/..", "example-game")])
def test_store_art_validates_the_path_parts(home, tmp_path, png, sandbox_name, game_id):
    _cfg()
    _add()
    with pytest.raises(FieldErrors):
        ga.store_art(sandbox_name, game_id, "grid", png)
    assert not config.ART_DIR.exists()


def test_store_art_refuses_a_config_id_that_climbs(home, tmp_path, png):
    _cfg(SessionConfig(name="deck", games=[GameEntry(
        id="../../x", name="Example Game", target="/opt/games/x.exe")]))
    with pytest.raises(FieldErrors):
        ga.store_art("deck", "../../x", "grid", png)
    assert [p for p in tmp_path.rglob("*x-grid*")] == []
    assert not config.ART_DIR.exists()


def test_store_art_refuses_a_linked_sandbox_folder(home, tmp_path, png):
    _cfg()
    _add()
    elsewhere = tmp_path / "elsewhere"
    elsewhere.mkdir()
    config.ART_DIR.mkdir(parents=True)
    (config.ART_DIR / "deck").symlink_to(elsewhere)
    with pytest.raises(ActionError) as e:
        ga.store_art("deck", "example-game", "grid", png)
    assert e.value.code == "forbidden" and list(elsewhere.iterdir()) == []


def test_saved_upload_replaces_the_picture_cancel_keeps_it(home, png):
    _cfg()
    _add()
    first = ga.store_art("deck", "example-game", "grid", png)
    # Cancel: nothing saved, the entry and its art are untouched.
    assert _sb().games[0].art == {}
    ga.save_game("deck", {"art": {"grid": first}}, "example-game")
    stored = Path(_sb().games[0].art["grid"])
    assert stored.parent == config.ART_DIR / "deck" and stored.name.startswith(
        "example-game-grid-") and stored.read_bytes() == png
    assert not Path(first).exists()
    assert ga.art_path("deck", "example-game", "grid") == stored
    jpeg = b"\xff\xd8\xff\xe0rest"
    second = ga.store_art("deck", "example-game", "grid", jpeg)
    assert ga.art_path("deck", "example-game", "grid") == stored and stored.exists()
    ga.save_game("deck", {"art": {"grid": second}}, "example-game")
    now = Path(_sb().games[0].art["grid"])
    assert now.suffix == ".jpg" and now.read_bytes() == jpeg and not stored.exists()


def test_uploaded_art_stays_while_a_copy_references_it(home, png):
    _cfg(SessionConfig(name="deck"), SessionConfig(name="tv"))
    _add()
    staged = ga.store_art("deck", "example-game", "grid", png)
    ga.save_game("deck", {"art": {"grid": staged}}, "example-game")
    stored = Path(_sb().games[0].art["grid"])
    ga.copy_games("deck", ["example-game"], "tv")
    ga.save_game("deck", {"art": {}}, "example-game")
    assert stored.exists()
    ga.delete_game("tv", "example-game")
    assert not stored.exists()


def test_delete_drops_the_uploaded_art(home, png):
    _cfg()
    _add()
    staged = ga.store_art("deck", "example-game", "grid", png)
    ga.save_game("deck", {"art": {"grid": staged}}, "example-game")
    stored = Path(_sb().games[0].art["grid"])
    ga.delete_game("deck", "example-game")
    assert not stored.exists()


# -- save sync -----------------------------------------------------------------

def test_saves_view_and_snapshots(home):
    _cfg()
    _add(kind="native", saves=[{"host": str(home / "saves")}])
    vault = config.saves_vault("deck", "example-game")
    (vault / "snapshots/20260101T120000Z-host-sync").mkdir(parents=True)
    (vault / "snapshots/20260102T120000Z-sandbox-conflict").mkdir(parents=True)
    out = ga.saves("deck", "example-game")
    assert out["status"] == "new"
    assert [(s["side"], s["reason"]) for s in out["snapshots"]] == [
        ("sandbox", "conflict"), ("host", "sync")]
    [pair] = out["pairs"]
    assert pair["missing"] == "create" and pair["default"].startswith("${SANDBOX_HOME}")


def test_save_command_refusal_is_409(home, monkeypatch):
    _cfg()
    _add()
    from podstage.core.session import Session

    def refuse(self, game_id, action, arg=""):
        raise RuntimeError("the session is not running; start the session first")

    monkeypatch.setattr(Session, "save_command", refuse)
    with pytest.raises(ActionError) as e:
        ga.save_command("deck", "example-game", "sync")
    assert (e.value.code, e.value.status) == ("refused", 409)
    with pytest.raises(FieldErrors):
        ga.save_command("deck", "example-game", "wipe")


def test_save_candidates_of_a_host_prefix(home):
    _cfg()
    _add()
    saves = home / "pfx/drive_c/users/steamuser/Saved Games/Example"
    saves.mkdir(parents=True)
    (saves / "slot1.sav").write_bytes(b"x")
    [c] = ga.save_candidates("deck", "example-game", str(home / "pfx"))
    assert (c["rel"], c["side"], c["host"]) == (
        "Saved Games/Example", "host", "~/pfx/drive_c/users/steamuser/Saved Games/Example")
    assert c["sandbox"] == "${PREFIX}/drive_c/users/steamuser/Saved Games/Example"
    with pytest.raises(FieldErrors):
        ga.save_candidates("deck", "example-game", str(home))
    with pytest.raises(ActionError):
        ga.save_candidates("deck", "example-game", "/etc")


def test_own_reset_copies_the_desktop_file_again(home):
    g = _taken_over(home)
    _cfg(SessionConfig(name="deck", games=[g]))
    copy = games.ensure_own_copy("deck", g, Path(g.own_files[0]))
    copy.write_text("changed")
    state = ga.own_reset("deck", g.id, g.own_files[0])
    assert copy.read_text() == "a=1" and state["copied"] is not None
    with pytest.raises(NotFound):
        ga.own_reset("deck", g.id, str(home / "other.ini"))


def test_own_add_checks_a_file_like_the_desktop_editor(home):
    g = _taken_over(home)
    g.own_files = []
    _cfg(SessionConfig(name="deck", games=[g]))
    ini = home / "Games/Example/settings.ini"
    assert ga.own_add("deck", {}, str(ini), g.id) == {
        "line": "~/Games/Example/settings.ini", "host": str(ini)}
    # Checked against the entry as the editor holds it, not as stored.
    with pytest.raises(FieldErrors) as e:
        ga.own_add("deck", {"mounts": [], "shared_prefix": ""}, str(ini), g.id)
    assert e.value.fields["path"].startswith("Own file") and "read-only" in e.value.fields["path"]
    with pytest.raises(FieldErrors) as e:
        ga.own_add("deck", {"own_files": ["~/Games/Example/settings.ini"]}, str(ini), g.id)
    assert e.value.fields == {"path": f"{ini} is listed already"}
    with pytest.raises(FieldErrors):
        ga.own_add("deck", {}, "", g.id)
    with pytest.raises(FieldErrors):
        ga.own_add("deck", {"nope": 1}, str(ini), g.id)
    with pytest.raises(NotFound):
        ga.own_add("deck", {}, str(ini), "other")
    # A new entry: the form's fields alone.
    out = ga.own_add("deck", {"name": "New", "target": str(home / "Games/Example/game.exe"),
                              "mounts": [f"{ini.parent}:rw"]}, str(ini))
    assert out["host"] == str(ini)


# -- scan ----------------------------------------------------------------------

def test_scan_inside_the_roots_with_entries(home):
    _cfg()
    _exe(home, "Games/Example/game.exe")
    out = ga.scan([str(home / "Games")], "deck")
    [s] = out
    assert (s["name"], s["present"], s["folder"]) == ("Example", False, "~/Games/Example")
    entry = s["candidates"][0]["entry"]
    assert entry["target"] == "~/Games/Example/game.exe" and "id" not in entry
    _add(target=str(home / "Games/Example/game.exe"))
    assert ga.scan([str(home / "Games")], "deck")[0]["present"]
    with pytest.raises(ActionError):
        ga.scan(["/etc"])


# -- own copies: read and write ------------------------------------------------

def test_own_read_shows_the_desktop_file_until_a_copy_exists(home):
    g = _taken_over(home)
    _cfg(SessionConfig(name="deck", games=[g]))
    out = ga.own_read("deck", g.id, g.own_files[0])
    assert (out["text"], out["source"], out["size"]) == ("a=1", "desktop", 3)
    assert out["path"] == "~/Games/Example/settings.ini" and out["max"] == ga.OWN_TEXT_MAX
    copy = config.own_copy_path("deck", g.id, g.own_files[0])
    assert not copy.exists()
    state = ga.own_write("deck", g.id, g.own_files[0], "a=2\r\nb=ü\n")
    assert copy.read_bytes() == "a=2\r\nb=ü\n".encode() and state["copied"] is not None
    assert (home / "Games/Example/settings.ini").read_text() == "a=1"
    out = ga.own_read("deck", g.id, g.own_files[0])
    assert (out["text"], out["source"]) == ("a=2\r\nb=ü\n", "copy")
    assert not list(copy.parent.glob("*.podstage-*"))


def test_own_copy_keeps_the_files_line_breaks(home):
    # The browser's textarea hands back LF only: newline restores the file's.
    g = _taken_over(home)
    _cfg(SessionConfig(name="deck", games=[g]))
    desktop = Path(g.own_files[0])
    desktop.write_bytes(b"[a]\r\nx=1\r\n")
    out = ga.own_read("deck", g.id, g.own_files[0])
    assert out["newline"] == "\r\n"
    ga.own_write("deck", g.id, g.own_files[0], "[a]\nx=1\n", newline=out["newline"])
    copy = config.own_copy_path("deck", g.id, g.own_files[0])
    assert copy.read_bytes() == desktop.read_bytes()
    ga.own_write("deck", g.id, g.own_files[0], "[a]\nx=2\r\ny=3\n", newline="\r\n")
    assert copy.read_bytes() == b"[a]\r\nx=2\r\ny=3\r\n"
    copy.write_bytes(b"x=1\ny=2")
    assert ga.own_read("deck", g.id, g.own_files[0])["newline"] == "\n"
    ga.own_write("deck", g.id, g.own_files[0], "x=1\r\ny=2", newline="\n")
    assert copy.read_bytes() == b"x=1\ny=2"
    # No newline sent: the text as it came.
    ga.own_write("deck", g.id, g.own_files[0], "x=1\r\ny=2")
    assert copy.read_bytes() == b"x=1\r\ny=2"
    with pytest.raises(FieldErrors):
        ga.own_write("deck", g.id, g.own_files[0], "x", newline="\t")


def test_own_write_refuses_a_lone_surrogate(home):
    g = _taken_over(home)
    _cfg(SessionConfig(name="deck", games=[g]))
    with pytest.raises(FieldErrors):
        ga.own_write("deck", g.id, g.own_files[0], "a=\ud800")


def test_own_write_temp_names_are_unique(home, monkeypatch):
    # Parallel saves of one file must not share a temp file.
    g = _taken_over(home)
    _cfg(SessionConfig(name="deck", games=[g]))
    seen = []
    real = os.replace

    def spy(src, dst):
        seen.append(Path(src))
        real(src, dst)

    monkeypatch.setattr(ga.os, "replace", spy)
    ga.own_write("deck", g.id, g.own_files[0], "x=1")
    ga.own_write("deck", g.id, g.own_files[0], "x=2")
    copy = config.own_copy_path("deck", g.id, g.own_files[0])
    assert len(seen) == 2 and seen[0] != seen[1]
    assert all(p.parent == copy.parent for p in seen)
    assert sorted(x.name for x in copy.parent.iterdir()) == [copy.name]


def test_own_files_outside_the_list_are_not_found(home):
    g = _taken_over(home)
    (home / "Games/Example/other.ini").write_text("x")
    _cfg(SessionConfig(name="deck", games=[g]))
    for path in (str(home / "Games/Example/other.ini"),
                 str(home / "Games/Example/../../.ssh/config"), "/etc/passwd"):
        with pytest.raises(NotFound):
            ga.own_read("deck", g.id, path)
        with pytest.raises(NotFound):
            ga.own_write("deck", g.id, path, "x")
    # Another spelling of a listed file is that file.
    dotted = str(home / "Games/Example/sub/../settings.ini")
    assert ga.own_read("deck", g.id, dotted)["text"] == "a=1"


def test_own_copy_through_a_link_is_refused(home, tmp_path):
    g = _taken_over(home)
    _cfg(SessionConfig(name="deck", games=[g]))
    outside = tmp_path / "outside.txt"
    outside.write_text("secret")
    copy = config.own_copy_path("deck", g.id, g.own_files[0])
    copy.parent.mkdir(parents=True)
    copy.symlink_to(outside)
    with pytest.raises(ActionError) as e:
        ga.own_read("deck", g.id, g.own_files[0])
    assert e.value.status == 403
    with pytest.raises(ActionError):
        ga.own_write("deck", g.id, g.own_files[0], "x")
    assert outside.read_text() == "secret"
    # The game's own-copy folder linked elsewhere.
    copy.unlink()
    copy.parent.rmdir()
    elsewhere = tmp_path / "elsewhere"
    elsewhere.mkdir()
    copy.parent.symlink_to(elsewhere)
    with pytest.raises(ActionError) as e:
        ga.own_write("deck", g.id, g.own_files[0], "x")
    assert e.value.status == 403 and list(elsewhere.iterdir()) == []


def test_own_desktop_file_as_a_link_is_refused(home, tmp_path):
    g = _taken_over(home)
    _cfg(SessionConfig(name="deck", games=[g]))
    desktop = Path(g.own_files[0])
    desktop.unlink()
    (tmp_path / "outside.ini").write_text("secret")
    desktop.symlink_to(tmp_path / "outside.ini")
    with pytest.raises(ActionError) as e:
        ga.own_read("deck", g.id, g.own_files[0])
    assert (e.value.code, e.value.status) == ("own_refused", 409)


def test_own_copy_size_and_text_limits(home):
    g = _taken_over(home)
    _cfg(SessionConfig(name="deck", games=[g]))
    desktop = Path(g.own_files[0])
    desktop.write_bytes(b"a" * (ga.OWN_TEXT_MAX + 1))
    with pytest.raises(ActionError) as e:
        ga.own_read("deck", g.id, g.own_files[0])
    assert (e.value.code, e.value.status) == ("too_large", 413)
    with pytest.raises(ActionError) as e:
        ga.own_write("deck", g.id, g.own_files[0], "a" * (ga.OWN_TEXT_MAX + 1))
    assert e.value.status == 413
    desktop.write_bytes(b"\x00\x01binary")
    with pytest.raises(ActionError) as e:
        ga.own_read("deck", g.id, g.own_files[0])
    assert (e.value.code, e.value.status) == ("not_text", 422)
    desktop.write_bytes(b"\xff\xfeU\x00T\x00F\x00")
    with pytest.raises(ActionError) as e:
        ga.own_read("deck", g.id, g.own_files[0])
    assert e.value.code == "not_text"
    with pytest.raises(FieldErrors):
        ga.own_write("deck", g.id, g.own_files[0], "bell\x07")


def test_own_copy_save_fits_the_request_body_cap():
    from podstage.web import server
    # JSON escaping at most doubles a text without control characters.
    assert 2 * ga.OWN_TEXT_MAX + 8192 <= server.MAX_BODY


def test_own_copy_of_a_folder_not_shared_live_is_refused(home):
    g = _taken_over(home)
    g.mounts = []
    g.shared_prefix = ""
    g.desktop_appid = 0
    _cfg(SessionConfig(name="deck", games=[g]))
    with pytest.raises(ActionError) as e:
        ga.own_read("deck", g.id, g.own_files[0])
    assert (e.value.code, e.value.status) == ("own_refused", 409)


# -- MO2 start list -------------------------------------------------------------

MO2_INI = ("[General]\nselected_profile=@ByteArray(Default)\n"
           "[customExecutables]\nsize=2\n"
           "1\\title=Play Game\n1\\binary=Z:\\\\opt\\\\games\\\\example\\\\game.exe\n"
           "2\\title=Example Tool\n2\\binary=Z:\\\\opt\\\\games\\\\example\\\\tool.exe\n")


def test_mo2_starts_of_a_typed_start_file(home):
    _cfg()
    exe = _exe(home, "Games/ExampleList/ModOrganizer.exe")
    (exe.parent / "ModOrganizer.ini").write_text(MO2_INI)
    out = ga.mo2_starts("deck", "~/Games/ExampleList/ModOrganizer.exe",
                        '-p Default "moshortcut://:Example Tool"')
    assert out == {"mo2": {"titles": ["Play Game", "Example Tool"], "start": "Example Tool"}}
    assert ga.mo2_starts("deck", str(exe), "")["mo2"]["start"] == ""
    assert ga.mo2_starts("deck", str(_exe(home)), "") == {"mo2": None}
    assert ga.mo2_starts("deck", "game.exe", "") == {"mo2": None}


def test_mo2_starts_stay_inside_the_roots(home, tmp_path):
    outside = tmp_path / "outside/ModOrganizer.exe"
    outside.parent.mkdir()
    outside.write_bytes(b"MZ")
    (outside.parent / "ModOrganizer.ini").write_text(MO2_INI)
    sb_home = home / "Sandboxes/deck"
    inner = sb_home / "Games/ModOrganizer.exe"
    inner.parent.mkdir(parents=True)
    inner.write_bytes(b"MZ")
    (inner.parent / "ModOrganizer.ini").write_text(MO2_INI)
    _cfg(SessionConfig(name="deck", home=str(sb_home)))
    for target in (str(outside), str(inner)):
        with pytest.raises(ActionError) as e:
            ga.mo2_starts("deck", target, "")
        assert e.value.status == 403
    # A saved start file is read wherever it lies, outside a sandbox HOME.
    _cfg(SessionConfig(name="deck", games=[GameEntry(id="x", name="X", target=str(outside))]))
    assert ga.mo2_starts("deck", str(outside), "")["mo2"]["titles"][0] == "Play Game"


# -- staged artwork ------------------------------------------------------------

def _staged_names(sandbox: str = "deck") -> list[str]:
    folder = config.ART_DIR / sandbox / ga.ART_STAGED
    return sorted(p.name for p in folder.iterdir()) if folder.is_dir() else []


def test_cancel_discards_the_staged_uploads(home, png):
    _cfg()
    _add()
    ga.store_art("deck", "example-game", "grid", png)
    ga.store_art("deck", "example-game", "hero", png)
    assert ga.discard_art("deck", "example-game") == {"discarded": 2}
    assert _staged_names() == [] and _sb().games[0].art == {}
    with pytest.raises(NotFound):
        ga.discard_art("nope", "example-game")
    with pytest.raises(FieldErrors):
        ga.discard_art("deck", "../x")


def test_save_and_delete_leave_no_staged_upload(home, png):
    _cfg()
    _add()
    _add(name="Other Game")
    grid = ga.store_art("deck", "example-game", "grid", png)
    ga.store_art("deck", "example-game", "hero", png)
    other = ga.store_art("deck", "other-game", "grid", png)
    ga.save_game("deck", {"art": {"grid": grid}}, "example-game")
    assert _staged_names() == [Path(other).name]
    ga.delete_game("deck", "other-game")
    assert _staged_names() == []


def test_art_naming_another_slots_upload_is_refused(home, png):
    _cfg()
    _add()
    _add(name="Other Game")
    hero = ga.store_art("deck", "example-game", "hero", png)
    other = ga.store_art("deck", "other-game", "grid", png)
    before = config.CONFIG_FILE.read_text()
    for value in (hero, other):
        with pytest.raises(FieldErrors) as e:
            ga.save_game("deck", {"art": {"grid": value}}, "example-game")
        assert "art" in e.value.fields
    assert config.CONFIG_FILE.read_text() == before
    Path(hero).unlink()
    with pytest.raises(FieldErrors):
        ga.save_game("deck", {"art": {"hero": hero}}, "example-game")


def test_merged_art_keeps_what_the_form_did_not_change():
    orig = {"grid": "/a/old-grid.png", "hero": "/a/hero.png"}
    stored = {"grid": "/art/deck/new-grid.png", "hero": "/a/hero.png", "logo": "/a/logo.png"}
    assert ga.merged_art(dict(orig), orig, stored) == stored
    form = {"grid": "/a/old-grid.png", "wide": "/a/wide.png"}
    assert ga.merged_art(form, orig, stored) == {
        "grid": "/art/deck/new-grid.png", "wide": "/a/wide.png", "logo": "/a/logo.png"}


# -- scan: fence and desktop shortcuts ------------------------------------------

def test_scan_never_walks_into_a_sandbox_home(home):
    sb_home = home / "Games/SandboxHome"
    _exe(home, "Games/SandboxHome/.local/share/Steam/x.exe")
    _exe(home, "Games/SandboxHome/Inner/inner.exe")
    _exe(home, "Games/Example/game.exe")
    _exe(home, "Games/Example/deck/tools/tool.exe")
    _cfg(SessionConfig(name="deck", home=str(sb_home)),
         SessionConfig(name="tv", home=str(home / "Games/Example/deck")))
    out = ga.scan([str(home / "Games")], "deck")
    assert [s["name"] for s in out] == ["Example"]
    assert [c["label"] for c in out[0]["candidates"]] == ["game.exe"]


def test_scan_marks_a_folder_with_a_desktop_shortcut(home, monkeypatch):
    _cfg()
    exe = _exe(home, "Games/Example/game.exe")
    _exe(home, "Games/Example/launcher.exe")
    sh = HostShortcut(appid=3000000001, name="Example Game", exe=exe, start_dir=exe.parent,
                      launch_options="", icon="", tool="GE-Proton-Example", tool_ok=True,
                      prefix=home / "compat/pfx-holder")
    monkeypatch.setattr(ga, "_desktop", lambda: HostShortcuts(items=[sh]))
    [s] = ga.scan([str(home / "Games")], "deck")
    assert s["desktop"] == {"appid": 3000000001, "name": "Example Game",
                            "tool": "GE-Proton-Example", "state": "ready", "reason": "",
                            "needs_library_rw": False}
    assert s["candidates"][0]["path"] == "~/Games/Example/game.exe"
    assert ga.scan([str(home / "Games")])[0]["desktop"] is None
