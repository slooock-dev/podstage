import copy
from pathlib import Path

import pytest

from podstage import config
from podstage.config import AppConfig, SessionConfig, validate_client_name


def test_dimensions_preset():
    assert SessionConfig(name="s", resolution="deck").dimensions() == (1280, 800, 60)


def test_dimensions_custom_string():
    assert SessionConfig(name="s", resolution="1600x900@75").dimensions() == (1600, 900, 75)


def test_ask_profile():
    ask = SessionConfig(name="s", resolution="ask")
    assert ask.is_ask() is True
    assert SessionConfig(name="s", resolution="deck").is_ask() is False
    with pytest.raises(ValueError):
        ask.dimensions()  # no fixed resolution: needs one passed at start
    assert ask.dimensions("1920x1080@60") == (1920, 1080, 60)


def test_ask_profile_forces_fixed_resolution():
    # "ask" means the resolution is chosen explicitly at start; the dynamic
    # override would make that choice meaningless.
    assert SessionConfig(name="s", resolution="ask").dynamic_resolution is False
    assert SessionConfig(name="s", resolution="ask",
                         dynamic_resolution=True).dynamic_resolution is False


def test_dynamic_resolution_default_and_roundtrip(tmp_path: Path):
    # Default on, also for configs written before the field existed.
    assert SessionConfig(name="s").dynamic_resolution is True
    path = tmp_path / "config.toml"
    AppConfig(sessions=[
        SessionConfig(name="fixed", dynamic_resolution=False),
        SessionConfig(name="dyn"),
    ]).save(path)
    loaded = AppConfig.load(path)
    assert loaded.get("fixed").dynamic_resolution is False
    assert loaded.get("dyn").dynamic_resolution is True


def test_dimensions_custom_default_refresh():
    assert SessionConfig(name="s", resolution="800x600").dimensions() == (800, 600, 60)


def test_config_roundtrip(tmp_path: Path):
    cfg = AppConfig(sessions=[
        SessionConfig(name="couch", resolution="deck", app_ids=[220, 400]),
        SessionConfig(name="tv", resolution="4k60", sunshine_port_base=47990),
    ])
    path = tmp_path / "config.toml"
    cfg.save(path)

    loaded = AppConfig.load(path)
    assert [s.name for s in loaded.sessions] == ["couch", "tv"]
    couch = loaded.get("couch")
    assert couch is not None and couch.app_ids == [220, 400]
    tv = loaded.get("tv")
    assert tv is not None and tv.sunshine_port_base == 47990


def test_load_missing_returns_empty(tmp_path: Path):
    assert AppConfig.load(tmp_path / "nope.toml").sessions == []


def test_close_desktop_steam_defaults_true(tmp_path: Path):
    assert AppConfig().close_desktop_steam is True
    # Default is not written (only the non-default False is persisted).
    path = tmp_path / "config.toml"
    AppConfig(sessions=[SessionConfig(name="s")]).save(path)
    assert "close_desktop_steam" not in path.read_text()
    assert AppConfig.load(path).close_desktop_steam is True


def test_close_desktop_steam_false_roundtrips(tmp_path: Path):
    path = tmp_path / "config.toml"
    AppConfig(sessions=[SessionConfig(name="s")], close_desktop_steam=False).save(path)
    assert AppConfig.load(path).close_desktop_steam is False


def test_retired_port_bases_roundtrip_and_default(tmp_path: Path):
    path = tmp_path / "config.toml"
    AppConfig(sessions=[SessionConfig(name="s")]).save(path)
    assert "retired_port_bases" not in path.read_text()
    assert AppConfig.load(path).retired_port_bases == []
    AppConfig(sessions=[SessionConfig(name="s")], retired_port_bases=[48289, 47989]).save(path)
    assert AppConfig.load(path).retired_port_bases == [48289, 47989]


def test_retired_port_bases_of_the_wrong_type_are_refused():
    with pytest.raises(config.ConfigInvalid):
        AppConfig.from_dict({"retired_port_bases": ["x"]})
    with pytest.raises(config.ConfigInvalid):
        AppConfig.from_dict({"retired_port_bases": 48289})


def test_close_desktop_steam_remote_is_written_only_when_on(tmp_path: Path):
    path = tmp_path / "config.toml"
    AppConfig(sessions=[SessionConfig(name="s")]).save(path)
    assert "close_desktop_steam_remote" not in path.read_text()
    assert AppConfig.load(path).close_desktop_steam_remote is False
    AppConfig(sessions=[SessionConfig(name="s")], close_desktop_steam_remote=True).save(path)
    assert AppConfig.load(path).close_desktop_steam_remote is True


def test_load_ignores_unknown_keys(tmp_path: Path):
    """A config written by another podstage version (with a since-removed field
    like `hdr`) must still load, not crash the app at startup."""
    path = tmp_path / "config.toml"
    path.write_text(
        '[[sessions]]\nname = "old"\nresolution = "deck"\n'
        'hdr = true\nfuture_flag = "x"\n'
    )
    cfg = AppConfig.load(path)
    assert [s.name for s in cfg.sessions] == ["old"]
    assert not hasattr(cfg.sessions[0], "hdr")


def test_web_credentials_generated_once_and_private():
    user1, pass1 = config.sunshine_web_credentials()
    user2, pass2 = config.sunshine_web_credentials()
    assert (user1, pass1) == (user2, pass2)  # stable across calls
    assert pass1 != "podstage" and len(pass1) >= 16  # no fixed default
    mode = config.WEB_CREDENTIALS_FILE.stat().st_mode & 0o777
    assert mode == 0o600


def test_web_credentials_corrupt_file_regenerates():
    config.WEB_CREDENTIALS_FILE.write_text("not json")
    user, password = config.sunshine_web_credentials()
    assert user and password


def test_upsert_and_remove():
    cfg = AppConfig()
    cfg.upsert(SessionConfig(name="deck"))
    cfg.upsert(SessionConfig(name="tv"))
    cfg.upsert(SessionConfig(name="deck", resolution="1080p60"))  # replace in place
    assert [s.name for s in cfg.sessions] == ["deck", "tv"]
    assert cfg.get("deck").resolution == "1080p60"
    assert cfg.remove("tv") is True
    assert cfg.remove("tv") is False
    assert [s.name for s in cfg.sessions] == ["deck"]


def test_sunshine_extra_roundtrip(tmp_path: Path):
    cfg = AppConfig(sessions=[SessionConfig(
        name="deck", sunshine_extra={"nvenc_preset": "4", "nvenc_twopass": "full_res"})])
    path = tmp_path / "config.toml"
    cfg.save(path)
    loaded = AppConfig.load(path)
    assert loaded.get("deck").sunshine_extra == {
        "nvenc_preset": "4", "nvenc_twopass": "full_res"}


def test_preview_keep_last_roundtrip(tmp_path: Path):
    assert AppConfig().preview_keep_last is True
    path = tmp_path / "config.toml"
    AppConfig(sessions=[SessionConfig(name="s")]).save(path)
    assert "preview_keep_last" not in path.read_text()  # default not written
    AppConfig(sessions=[SessionConfig(name="s")], preview_keep_last=False).save(path)
    assert AppConfig.load(path).preview_keep_last is False


def test_experimental_roundtrip_and_env(tmp_path: Path):
    path = tmp_path / "config.toml"
    AppConfig(sessions=[SessionConfig(name="s")],
              experimental={"hdr": True}).save(path)
    loaded = AppConfig.load(path)
    assert loaded.experimental == {"hdr": True}  # only enabled keys persist
    assert loaded.experimental_env() == {"PS_HDR": "enabled"}
    # nothing enabled → key absent from the file
    AppConfig(sessions=[SessionConfig(name="s")]).save(path)
    assert "experimental" not in path.read_text()
    assert AppConfig.load(path).experimental_env() == {}


def test_experimental_unknown_keys_dropped(tmp_path: Path):
    path = tmp_path / "config.toml"
    path.write_text('[experimental]\nhdr = true\nremoved_feature = true\n')
    assert AppConfig.load(path).experimental == {"hdr": True}


def test_mouse_keyboard_migrates_from_experimental(tmp_path: Path):
    path = tmp_path / "config.toml"
    path.write_text('[experimental]\nmouse_input = true\n')
    cfg = AppConfig.load(path)
    assert cfg.mouse_keyboard is True
    assert cfg.experimental == {}  # legacy key not kept as experimental
    cfg.save(path)
    assert AppConfig.load(path).mouse_keyboard is True  # persists natively


def test_preview_interval_roundtrip(tmp_path: Path):
    cfg = AppConfig(sessions=[SessionConfig(name="deck", preview_interval_s=25)])
    path = tmp_path / "config.toml"
    cfg.save(path)
    assert AppConfig.load(path).get("deck").preview_interval_s == 25
    # default when absent
    assert SessionConfig(name="x").preview_interval_s == 10


def test_validate_client_name_accepts_safe():
    for ok in ("deck", "laptop", "my-client_1", "A1"):
        assert validate_client_name(ok) == ok


def test_validate_client_name_rejects_unsafe():
    # A bad name would poison the systemd instance (podstage-runtime@<name>)
    # and the bind-mounted homes/<name> path — the polkit grant covers the
    # whole podstage-runtime@* family, so this is the guard that matters.
    for bad in ("../etc", "a/b", "a b", "", ".", "-x", "a;b", "a$b", "tv\n"):
        with pytest.raises(ValueError):
            validate_client_name(bad)


def test_game_id_with_a_trailing_newline_is_invalid():
    config.GameEntry(id="tomb", name="Tomb", target="/opt/games/tomb").validate()
    with pytest.raises(ValueError, match="invalid game id"):
        config.GameEntry(id="tomb\n", name="Tomb", target="/opt/games/tomb").validate()


def test_upsert_rejects_unsafe_name():
    cfg = AppConfig()
    with pytest.raises(ValueError):
        cfg.upsert(SessionConfig(name="../evil"))
    assert cfg.sessions == []


def test_default_home_root_is_beside_source_not_home():
    default = config._default_sessions_home_root()
    assert default.name == "homes"
    # the whole point: NOT directly in $HOME
    assert default != config.HOME / "homes"


def test_sessions_home_root_roundtrip(tmp_path: Path):
    p = tmp_path / "config.toml"
    AppConfig(sessions=[SessionConfig(name="deck")],
              sessions_home_root="/data/homes").save(p)
    assert AppConfig.load(p).sessions_home_root == "/data/homes"
    # the empty default is not written out
    AppConfig(sessions=[SessionConfig(name="deck")]).save(p)
    assert "sessions_home_root" not in p.read_text()
    assert AppConfig.load(p).sessions_home_root == ""


def test_set_sessions_home_root_moves(tmp_path: Path, monkeypatch):
    old = tmp_path / "old_homes"
    (old / "deck").mkdir(parents=True)
    (old / "deck" / "marker").write_text("hi")
    new = tmp_path / "sub" / "new_homes"
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", old)
    monkeypatch.setattr(config, "CONFIG_FILE", tmp_path / "config.toml")

    result = config.set_sessions_home_root(new)

    assert result == new.resolve()
    assert (new / "deck" / "marker").read_text() == "hi"   # data moved
    assert not old.exists()                                 # old root gone
    assert config.SESSIONS_HOME_ROOT == new.resolve()       # live value updated
    assert AppConfig.load(tmp_path / "config.toml").sessions_home_root == str(new.resolve())


def test_load_or_seed_creates_default(tmp_path: Path):
    path = tmp_path / "config.toml"
    cfg = AppConfig.load_or_seed(path)
    # No underscore: the seed name reaches the announced mDNS service name,
    # and one there makes moonlight-qt drop the session silently.
    assert [s.name for s in cfg.sessions] == ["sandbox-steam"]
    assert path.exists()
    # second load returns the saved config, not a fresh seed
    cfg.sessions[0].resolution = "1440p60"
    cfg.save(path)
    assert [s.resolution for s in AppConfig.load_or_seed(path).sessions] == ["1440p60"]


def test_perf_metrics_migrates_from_experimental(tmp_path: Path):
    path = tmp_path / "c.toml"
    path.write_text('[experimental]\nperf_metrics = true\n')
    cfg = AppConfig.load(path)
    assert cfg.perf_metrics is True
    # The graduated key is no longer a known experimental feature.
    assert "perf_metrics" not in cfg.experimental

    path.write_text('perf_metrics = false\n')
    assert AppConfig.load(path).perf_metrics is False

    # Default (no key anywhere): on.
    path.write_text('language = "en"\n')
    assert AppConfig.load(path).perf_metrics is True


def test_perf_metrics_save_roundtrip(tmp_path: Path):
    path = tmp_path / "c.toml"
    AppConfig(perf_metrics=False).save(path)
    assert AppConfig.load(path).perf_metrics is False
    AppConfig().save(path)
    assert "perf_metrics" not in path.read_text()


def test_extra_mounts_save_roundtrip(tmp_path: Path):
    path = tmp_path / "c.toml"
    cfg = AppConfig(sessions=[SessionConfig(
        name="deck", extra_mounts=["/srv/gog-games", "/srv/heroic:rw"])])
    cfg.save(path)
    loaded = AppConfig.load(path)
    assert loaded.sessions[0].extra_mounts == ["/srv/gog-games", "/srv/heroic:rw"]


# -- streaming backend -------------------------------------------------------

def test_backend_defaults_to_sunshine():
    assert SessionConfig(name="a").backend == "sunshine"


def test_backend_round_trips_through_config_toml(tmp_path):
    path = tmp_path / "config.toml"
    AppConfig(sessions=[SessionConfig(name="tv", backend="moonshine")]).save(path)
    assert AppConfig.load(path).get("tv").backend == "moonshine"


def test_unknown_backend_falls_back_instead_of_crashing(tmp_path):
    """Same policy as unknown config keys: a profile from a newer podstage
    must not take the whole app down at startup."""
    assert SessionConfig(name="a", backend="warpdrive").backend == "sunshine"
    path = tmp_path / "config.toml"
    path.write_text('[[sessions]]\nname = "a"\nbackend = "warpdrive"\n')
    assert AppConfig.load(path).get("a").backend == "sunshine"


def test_moonshine_settings_round_trip(tmp_path):
    path = tmp_path / "config.toml"
    AppConfig(sessions=[SessionConfig(
        name="tv", backend="moonshine", moonshine_fec_percent=30,
        moonshine_keyboard_layout="de",
        moonshine_keyboard_variant="nodeadkeys",
        moonshine_disconnect_grace_min=30)]).save(path)
    tv = AppConfig.load(path).get("tv")
    assert tv.moonshine_fec_percent == 30
    assert tv.moonshine_disconnect_grace_min == 30
    assert (tv.moonshine_keyboard_layout, tv.moonshine_keyboard_variant) == \
        ("de", "nodeadkeys")


def test_moonshine_settings_default_to_upstreams_own():
    sc = SessionConfig(name="tv")
    assert sc.moonshine_fec_percent == -1        # -1: do not write the key
    assert sc.moonshine_keyboard_layout == ""    # empty: moonshine's "us"


def test_guide_hold_defaults_and_roundtrip(tmp_path: Path):
    path = tmp_path / "config.toml"
    # No file and no key both mean the default (on, 2000 ms).
    assert AppConfig.load(path).guide_hold_ms == 2000
    AppConfig().save(path)
    assert "guide_hold_ms" not in path.read_text()  # default not persisted
    assert AppConfig.load(path).guide_hold_ms == 2000
    # 0 (= off) is a real value: persisted, loaded back, not defaulted away.
    AppConfig(guide_hold_ms=0).save(path)
    assert AppConfig.load(path).guide_hold_ms == 0


def test_library_rw_default_and_roundtrip(tmp_path: Path):
    # Default off, also for configs written before the field existed.
    assert SessionConfig(name="s").library_rw is False
    path = tmp_path / "config.toml"
    AppConfig(sessions=[SessionConfig(name="rw", library_rw=True)]).save(path)
    assert AppConfig.load(path).get("rw").library_rw is True


def test_stream_name_round_trips(tmp_path):
    cfg = config.AppConfig(
        sessions=[config.SessionConfig(name="a", stream_name="Living room")])
    path = tmp_path / "config.toml"
    cfg.save(path)

    assert config.AppConfig.load(path).get("a").stream_name == "Living room"


def test_stream_name_defaults_to_empty(tmp_path):
    cfg = config.AppConfig(sessions=[config.SessionConfig(name="a")])
    path = tmp_path / "config.toml"
    cfg.save(path)

    assert config.AppConfig.load(path).get("a").stream_name == ""


def test_default_home_root_without_checkout_is_the_data_dir(monkeypatch):
    """Wheel and AppImage installs have no repo to sit beside; the working
    directory differs per launch, so sandboxes would scatter across it."""
    from podstage import resources
    monkeypatch.setattr(resources, "IS_CHECKOUT", False)
    assert config._default_sessions_home_root() == config.DATA_DIR / "homes"


def test_checkout_pins_its_sandbox_location(tmp_path: Path, monkeypatch):
    from podstage import resources
    cfg_file = tmp_path / "config.toml"
    monkeypatch.setattr(config, "CONFIG_FILE", cfg_file)
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", tmp_path / "homes")
    monkeypatch.setattr(resources, "IS_CHECKOUT", True)

    assert not config.pin_sessions_home_root()            # no config yet
    AppConfig().save(cfg_file)
    assert not config.pin_sessions_home_root()            # no sandboxes
    AppConfig(sessions=[SessionConfig(name="deck")]).save(cfg_file)
    assert config.pin_sessions_home_root()
    assert AppConfig.load(cfg_file).sessions_home_root == str(tmp_path / "homes")
    assert not config.pin_sessions_home_root()            # already pinned


def test_appimage_never_pins(tmp_path: Path, monkeypatch):
    from podstage import resources
    cfg_file = tmp_path / "config.toml"
    monkeypatch.setattr(config, "CONFIG_FILE", cfg_file)
    monkeypatch.setattr(resources, "IS_CHECKOUT", False)
    AppConfig(sessions=[SessionConfig(name="deck")]).save(cfg_file)
    assert not config.pin_sessions_home_root()
    assert AppConfig.load(cfg_file).sessions_home_root == ""


# -- save sync pairs ----------------------------------------------------------

def test_save_pair_round_trip(tmp_path: Path):
    from podstage.config import GameEntry, SavePair
    path = tmp_path / "c.toml"
    g = GameEntry(id="somegame", name="SomeGame", kind="native",
                  target="~/Games/SomeGame/run.sh", saves=[
                      SavePair(host="~/.local/share/SomeGame/saves",
                               sandbox="${SANDBOX_HOME}/.local/share/SomeGame/saves"),
                      SavePair(host="~/.config/SomeGame")])
    AppConfig(sessions=[SessionConfig(name="deck", games=[g])]).save(path)
    text = path.read_text()
    assert "[[sessions.games.saves]]" in text
    assert text.count("sandbox =") == 1  # an empty sandbox path is left out
    loaded = AppConfig.load(path).sessions[0].games[0]
    assert loaded == g
    assert all(isinstance(p, SavePair) for p in loaded.saves)
    assert SavePair.from_dict({"host": "/a", "future": 1}) == SavePair("/a")
    assert SavePair("/a").to_dict() == {"host": "/a"}


def test_old_config_without_saves(tmp_path: Path):
    path = tmp_path / "c.toml"
    path.write_text('[[sessions]]\nname = "deck"\n[[sessions.games]]\n'
                    'id = "g"\nname = "G"\ntarget = "/g"\n')
    g = AppConfig.load(path).sessions[0].games[0]
    assert g.saves == []
    assert "saves" not in g.to_dict()


def test_saves_vault_path():
    assert config.saves_vault("deck", "somegame") == config.SAVES_ROOT / "deck/somegame"


def test_malformed_save_entries_do_not_crash_the_load(tmp_path: Path):
    from podstage.config import SavePair
    path = tmp_path / "c.toml"
    path.write_text('[[sessions]]\nname = "deck"\n[[sessions.games]]\n'
                    'id = "g"\nname = "G"\ntarget = "/g"\n'
                    'saves = ["junk", {sandbox = "/x"}]\n')
    sc = AppConfig.load(path).sessions[0]
    assert sc.games[0].saves == [SavePair("", "/x")]
    with pytest.raises(ValueError, match="absolute"):
        sc.validate_games()
    from podstage.config import GameEntry
    assert GameEntry.from_dict({"id": "g", "name": "G", "saves": 5}).saves == []


# -- locked read-modify-write -------------------------------------------------

def test_update_applies_on_top_of_the_file_not_of_memory(tmp_path):
    p = tmp_path / "c.toml"
    AppConfig(sessions=[SessionConfig(name="deck")]).save(p)
    stale = AppConfig.load(p)                                   # second process, old view
    config.update(lambda c: c.upsert(SessionConfig(name="tv")), p)
    config.update(lambda c: setattr(c, "guide_hold_ms", 500), p)
    assert stale.get("tv") is None
    now = AppConfig.load(p)
    assert [s.name for s in now.sessions] == ["deck", "tv"] and now.guide_hold_ms == 500


def test_update_returns_the_mutators_value_and_leaves_no_tmp(tmp_path):
    p = tmp_path / "c.toml"
    assert config.update(lambda c: 7, p) == 7
    assert sorted(x.name for x in tmp_path.iterdir()) == ["c.toml", "c.toml.lock"]


def test_update_refuses_an_invalid_file_and_keeps_it(tmp_path):
    p = tmp_path / "c.toml"
    p.write_text("sessions = [[[\n")
    with pytest.raises(config.ConfigInvalid):
        config.update(lambda c: None, p)
    assert p.read_text() == "sessions = [[[\n"


def test_update_refuses_an_unknown_shape_and_keeps_it(tmp_path):
    p = tmp_path / "c.toml"
    for text in ("sessions = 5\n", "sessions = [5]\n", "experimental = 5\n",
                 "[[sessions]]\nresolution = \"deck\"\n", "[web]\nport = \"x\"\n"):
        p.write_text(text)
        with pytest.raises(config.ConfigInvalid):
            config.update(lambda c: None, p)
        assert p.read_text() == text


def test_update_writes_nothing_when_the_mutator_raises(tmp_path):
    p = tmp_path / "c.toml"
    AppConfig(sessions=[SessionConfig(name="deck")]).save(p)
    before = p.read_text()

    def boom(c):
        c.upsert(SessionConfig(name="tv"))
        raise ValueError("refused")

    with pytest.raises(ValueError):
        config.update(boom, p)
    assert p.read_text() == before
    assert not (tmp_path / "c.toml.tmp").exists()


def test_load_reads_the_config_file_at_call_time(tmp_path, monkeypatch):
    p = tmp_path / "late.toml"
    AppConfig(guide_hold_ms=0).save(p)
    monkeypatch.setattr(config, "CONFIG_FILE", p)
    assert AppConfig.load().guide_hold_ms == 0
    config.update(lambda c: setattr(c, "guide_hold_ms", 700))
    assert AppConfig.load(p).guide_hold_ms == 700


def test_web_table_round_trips_and_defaults_stay_out_of_the_file(tmp_path):
    p = tmp_path / "c.toml"
    AppConfig().save(p)
    assert "[web]" not in p.read_text()
    config.update(lambda c: setattr(c.web, "enabled", False), p)
    w = AppConfig.load(p).web
    assert (w.enabled, w.bind, w.port) == (False, "lan", 47800)


def test_web_access_requests_round_trip(tmp_path):
    p = tmp_path / "c.toml"
    AppConfig().save(p)
    assert AppConfig.load(p).web.access_requests is True
    assert "access_requests" not in p.read_text()
    config.update(lambda c: setattr(c.web, "access_requests", False), p)
    assert "access_requests = false" in p.read_text()
    assert AppConfig.load(p).web.access_requests is False
    p.write_text('[web]\naccess_requests = "false"\n')
    with pytest.raises(config.ConfigInvalid, match="web.access_requests"):
        AppConfig.load(p)


@pytest.mark.parametrize("value", ['"false"', "0", '""'])
def test_a_non_bool_web_switch_is_refused(tmp_path, value):
    """bool("false") is True: a string must not turn the LAN listener on."""
    p = tmp_path / "c.toml"
    p.write_text(f"[web]\nenabled = {value}\n")
    with pytest.raises(config.ConfigInvalid, match="web.enabled"):
        AppConfig.load(p)


def test_seeding_a_new_install_enables_the_web_service(tmp_path):
    p = tmp_path / "c.toml"
    cfg = AppConfig.load_or_seed(p)
    assert cfg.web.enabled is True
    assert AppConfig.load(p).web.enabled is True


def test_an_existing_config_without_sandboxes_is_not_a_new_install(tmp_path):
    p = tmp_path / "c.toml"
    AppConfig().save(p)
    cfg = AppConfig.load_or_seed(p)
    assert [s.name for s in cfg.sessions] == ["sandbox-steam"]
    assert cfg.web.enabled is None
    assert AppConfig.load(p).web.enabled is None


def test_load_or_seed_keeps_an_existing_file_untouched(tmp_path):
    p = tmp_path / "c.toml"
    AppConfig(sessions=[SessionConfig(name="deck")]).save(p)
    rev = config.revision(p)
    assert [s.name for s in AppConfig.load_or_seed(p).sessions] == ["deck"]
    assert config.revision(p) == rev


def test_revision_tracks_writes(tmp_path):
    p = tmp_path / "c.toml"
    assert config.revision(p) == ""
    AppConfig().save(p)
    st = p.stat()
    assert config.revision(p) == f"{st.st_mtime_ns}:{st.st_size}"
    first = config.revision(p)
    config.update(lambda c: c.upsert(SessionConfig(name="deck")), p)
    assert config.revision(p) != first


def test_follow_home_root_tracks_the_config(tmp_path, monkeypatch):
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", tmp_path / "old")
    config.follow_home_root(AppConfig(sessions_home_root=str(tmp_path / "new")))
    assert config.SESSIONS_HOME_ROOT == tmp_path / "new"
    assert SessionConfig(name="deck").home_dir() == tmp_path / "new" / "deck"
    config.follow_home_root(AppConfig())
    assert config.SESSIONS_HOME_ROOT == config._default_sessions_home_root()


def test_merge3_keeps_both_sides():
    base = AppConfig(sessions=[SessionConfig(name="deck"), SessionConfig(name="tv")]).to_dict()
    mine = copy.deepcopy(base)
    mine["sessions"][0]["stream_name"] = "sofa"
    mine["language"] = "de"
    theirs = copy.deepcopy(base)
    theirs["sessions"][0]["backend"] = "moonshine"
    theirs["sessions"].append(AppConfig(sessions=[SessionConfig(name="guest")]).to_dict()["sessions"][0])
    del theirs["sessions"][1]                                   # theirs removed "tv", added "guest"
    out = config.merge3(base, mine, theirs)
    deck = out["sessions"][0]
    assert (deck["stream_name"], deck["backend"], out["language"]) == ("sofa", "moonshine", "de")
    assert [s["name"] for s in out["sessions"]] == ["deck", "guest"]


def test_merge3_merges_games_by_id():
    ga = {"id": "a", "name": "A", "kind": "native", "target": "/opt/games/a/run"}
    gb = {"id": "b", "name": "B", "kind": "native", "target": "/opt/games/b/run"}
    base = {"language": "auto", "sessions": [{"name": "deck", "games": [ga]}]}
    mine = {"language": "auto", "sessions": [{"name": "deck", "games": [ga | {"name": "A2"}]}]}
    theirs = {"language": "auto", "sessions": [{"name": "deck", "games": [ga, gb]}]}
    games = config.merge3(base, mine, theirs)["sessions"][0]["games"]
    assert [(g["id"], g["name"]) for g in games] == [("a", "A2"), ("b", "B")]


def test_merge3_removal_against_change():
    deck = {"name": "deck", "resolution": "deck"}
    tv = {"name": "tv", "resolution": "deck"}
    base = {"guide_hold_ms": 500, "sessions": [deck, tv]}
    # mine removed tv and dropped guide_hold_ms back to its default (key
    # left out); theirs changed tv and removed deck untouched by mine
    mine = {"sessions": [deck]}
    theirs = {"guide_hold_ms": 500, "sessions": [tv | {"resolution": "4k60"}]}
    out = config.merge3(base, mine, theirs)
    assert "guide_hold_ms" not in out
    assert out["sessions"] == [tv | {"resolution": "4k60"}]
    # an entry only mine added comes after theirs' order
    mine = {"sessions": [deck, tv, {"name": "guest"}]}
    theirs = {"sessions": [tv, deck]}
    assert [s["name"] for s in config.merge3(base, mine, theirs)["sessions"]] == [
        "tv", "deck", "guest"]


# -- desktop takeover ---------------------------------------------------------

def test_takeover_fields_round_trip(tmp_path: Path):
    from podstage.config import GameEntry
    path = tmp_path / "c.toml"
    g = GameEntry(id="example-modlist", name="Example Modlist",
                  target="~/mods/ExampleList/ModOrganizer.exe",
                  mounts=["~/mods/ExampleList:rw"],
                  shared_prefix="~/.local/share/Steam/steamapps/compatdata/3000000001",
                  own_files=["~/mods/ExampleList/profiles/Default/gameprefs.ini"],
                  desktop_appid=3000000001)
    AppConfig(sessions=[SessionConfig(name="deck", games=[g])]).save(path)
    assert AppConfig.load(path).sessions[0].games[0] == g
    plain = GameEntry(id="some-game", name="Some Game", target="/g/x.exe")
    AppConfig(sessions=[SessionConfig(name="deck", games=[plain])]).save(path)
    text = path.read_text()
    for key in ("shared_prefix", "own_files", "desktop_appid"):
        assert key not in text
    assert AppConfig.load(path).sessions[0].games[0] == plain


def test_own_copy_path(tmp_path: Path):
    import re
    host = "/var/home/user/mods/ExampleList/profiles/Default/gameprefs.ini"
    p = config.own_copy_path("deck", "example-modlist", host)
    assert p.parent == tmp_path / "own/deck/example-modlist"  # OWN_ROOT at call time
    assert str(p.parent).endswith("/own/deck/example-modlist")
    assert re.fullmatch(r"[0-9a-f]{12}-gameprefs\.ini", p.name)
    assert p == config.own_copy_path("deck", "example-modlist", host)
    other = config.own_copy_path(
        "deck", "example-modlist",
        "/var/home/user/mods/OtherList/profiles/Default/gameprefs.ini")
    assert other.name != p.name and other.name.endswith("-gameprefs.ini")


def test_tray_load_round_trip_and_validation(tmp_path):
    p = tmp_path / "c.toml"
    AppConfig().save(p)
    assert "tray_load" not in p.read_text()
    assert AppConfig.load(p).tray_load == "always"
    for mode in config.TRAY_LOAD:
        config.update(lambda c, m=mode: setattr(c, "tray_load", m), p)
        assert AppConfig.load(p).tray_load == mode
    assert "tray_load" in p.read_text()
    p.write_text('tray_load = "sometimes"\n')
    with pytest.raises(config.ConfigInvalid, match="tray_load"):
        AppConfig.load(p)


def test_login_start_offered_round_trip(tmp_path):
    p = tmp_path / "c.toml"
    AppConfig().save(p)
    assert "login_start_offered" not in p.read_text()
    assert AppConfig.load(p).login_start_offered is False
    config.update(lambda c: setattr(c, "login_start_offered", True), p)
    assert "login_start_offered = true" in p.read_text()
    assert AppConfig.load(p).login_start_offered is True


@pytest.mark.parametrize("value", ['"false"', "0", '"true"'])
def test_login_start_offered_must_be_a_bool(tmp_path, value):
    """bool("false") is True: a hand-edited string must not skip the offer."""
    p = tmp_path / "c.toml"
    p.write_text(f"login_start_offered = {value}\n")
    with pytest.raises(config.ConfigInvalid, match="login_start_offered"):
        AppConfig.load(p)
