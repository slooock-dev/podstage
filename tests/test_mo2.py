from pathlib import Path

from podstage.core import mo2


def _modlist(tmp_path: Path, ini: str, profile: str | None = "Default",
             local: bool | None = None) -> Path:
    root = tmp_path / "Example Modlist"
    root.mkdir(parents=True)
    (root / "ModOrganizer.exe").write_text("")
    (root / "ModOrganizer.ini").write_text(ini)
    if profile:
        pdir = root / "profiles" / profile
        pdir.mkdir(parents=True)
        if local is not None:
            (pdir / "settings.ini").write_text(
                f"[General]\nLocalSettings={'true' if local else 'false'}\n")
        (pdir / "GamePrefs.ini").write_text("")
        (pdir / "modlist.txt").write_text("")
    return root / "ModOrganizer.exe"


EXES = (
    "[customExecutables]\nsize=3\n"
    "1\\title=Example Game\n1\\binary=Z:\\\\games\\\\Example Game\\\\game.exe\n"
    "2\\title=Example SE\n"
    "2\\binary=Z:\\\\games\\\\Example Game\\\\Some_se64_loader.exe\n"
    "3\\title=Tool\n3\\binary=Z:\\\\tools\\\\tool.exe\n")


def test_titles_and_binaries(tmp_path):
    exe = _modlist(tmp_path, EXES)
    info = mo2.read_mo2(exe)
    assert info.titles == ["Example Game", "Example SE", "Tool"]
    assert info.binaries["Tool"] == "Z:\\tools\\tool.exe"


def test_not_mo2_is_none(tmp_path):
    exe = _modlist(tmp_path, EXES)
    assert mo2.read_mo2(exe.with_name("other.exe")) is None
    exe.with_name("ModOrganizer.ini").unlink()
    assert mo2.read_mo2(exe) is None
    assert mo2.read_mo2(tmp_path / "Example Modlist" / "modorganizer.EXE") is None


def test_default_start_from_shortcut_args(tmp_path):
    info = mo2.read_mo2(_modlist(tmp_path, EXES))
    assert mo2.default_start(info, '"moshortcut://:Tool"') == "Tool"
    assert mo2.default_start(info, "moshortcut://Inst:Tool") == "Tool"
    assert mo2.default_start(info, '"moshortcut://Inst:Example Game"') == "Example Game"
    assert mo2.default_start(info, '"moshortcut://:Unknown"') == "Example SE"


def test_default_start_script_extender(tmp_path):
    info = mo2.read_mo2(_modlist(tmp_path, EXES))
    assert mo2.default_start(info, "") == "Example SE"


def test_default_start_first_row(tmp_path):
    ini = "[customExecutables]\n1\\title=Tool\n1\\binary=Z:\\\\t\\\\tool.exe\n"
    info = mo2.read_mo2(_modlist(tmp_path, ini))
    assert mo2.default_start(info, "") == "Tool"
    empty = mo2.read_mo2(_modlist(tmp_path / "x", "[General]\n"))
    assert mo2.default_start(empty, "") == ""


def test_selected_profile_bytearray(tmp_path):
    ini = "[General]\nselected_profile=@ByteArray(Default)\n"
    info = mo2.read_mo2(_modlist(tmp_path, ini))
    assert info.profile == "Default"
    assert info.profile_dir == (tmp_path / "Example Modlist" / "profiles"
                                / "Default").resolve()


def test_profiles_directory_base_dir_and_absent(tmp_path):
    ini = ("[General]\nselected_profile=@ByteArray(Default)\n"
           "[Settings]\nprofiles_directory=%BASE_DIR%/other\n")
    exe = _modlist(tmp_path, ini)
    assert mo2.read_mo2(exe).profile_dir is None
    other = exe.parent / "other" / "Default"
    other.mkdir(parents=True)
    assert mo2.read_mo2(exe).profile_dir == other.resolve()
    exe2 = _modlist(tmp_path / "b", "[General]\n")
    info = mo2.read_mo2(exe2)
    assert info.profile == "" and info.profile_dir is None
    assert not info.local_settings


def test_relocated_profiles_windows_path(tmp_path):
    (tmp_path / "var" / "home" / "user" / "mods" / "profiles" / "Default").mkdir(
        parents=True)
    (tmp_path / "home").symlink_to("var/home")
    win = "Z:" + str(tmp_path).replace("/", "\\\\") + "\\\\home\\\\user\\\\mods\\\\profiles"
    ini = ("[General]\nselected_profile=@ByteArray(Default)\n"
           f"[Settings]\nprofiles_directory=@ByteArray({win})\n")
    info = mo2.read_mo2(_modlist(tmp_path / "list", ini, profile=None))
    expected = tmp_path / "var" / "home" / "user" / "mods" / "profiles" / "Default"
    assert info.profile_dir == expected.resolve()


def test_suggestions_local_settings_on_off(tmp_path):
    ini = "[General]\nselected_profile=@ByteArray(Default)\n"
    on = mo2.read_mo2(_modlist(tmp_path / "a", ini, local=True))
    assert on.local_settings
    assert [p.name for p in mo2.own_suggestions(on)] == ["GamePrefs.ini"]
    off = mo2.read_mo2(_modlist(tmp_path / "b", ini, local=False))
    assert mo2.own_suggestions(off) == []
    none = mo2.read_mo2(_modlist(tmp_path / "c", ini))
    assert mo2.own_suggestions(none) == []


def test_broken_ini_is_none(tmp_path):
    exe = _modlist(tmp_path, "no section header\n[unterminated\n")
    assert mo2.read_mo2(exe) is None


def test_start_args_quotes_title_with_spaces():
    assert mo2.start_args("Example SE") == '"moshortcut://:Example SE"'
    assert mo2.start_args("") == ""
    assert mo2.start_args("Example SE", "Inst") == '"moshortcut://Inst:Example SE"'


def test_quoted_bytearray_with_comma(tmp_path):
    ini = '[General]\nselected_profile="@ByteArray(Default, Alt)"\n'
    exe = _modlist(tmp_path, ini, profile="Default, Alt")
    info = mo2.read_mo2(exe)
    assert info.profile == "Default, Alt"
    assert info.profile_dir == (exe.parent / "profiles" / "Default, Alt")


def test_basename_case_insensitive(tmp_path):
    exe = _modlist(tmp_path, EXES)
    upper = exe.with_name("MODORGANIZER.EXE")
    assert mo2.read_mo2(upper) is not None


def test_title_with_colon_and_row_ten_sorting(tmp_path):
    ini = ("[customExecutables]\n"
           "10\\title=Last\n10\\binary=Z:\\\\l.exe\n"
           "2\\title=Example: Subtitle (Script Extender)\n2\\binary=Z:\\\\s.exe\n")
    info = mo2.read_mo2(_modlist(tmp_path, ini))
    assert info.titles == ["Example: Subtitle (Script Extender)", "Last"]
    arg = '"moshortcut://:Example: Subtitle (Script Extender)"'
    assert mo2.default_start(info, arg) == info.titles[0]


def test_base_directory_branch(tmp_path):
    base = tmp_path / "elsewhere"
    (base / "profiles" / "Default").mkdir(parents=True)
    ini = ("[General]\nselected_profile=@ByteArray(Default)\n"
           f"[Settings]\nbase_directory={base}\n")
    info = mo2.read_mo2(_modlist(tmp_path / "m", ini, profile=None))
    assert info.profile_dir == base / "profiles" / "Default"


def test_start_args_survives_shlex_and_shell_metachars():
    import shlex
    for title in ("Plain Title", "Say \"hi\"", "A\\B", "Cost $5", "tick`x`"):
        argv = shlex.split(mo2.start_args(title))
        assert argv == [f"moshortcut://:{title}"]
    assert mo2.start_args("Plain Title") == '"moshortcut://:Plain Title"'
