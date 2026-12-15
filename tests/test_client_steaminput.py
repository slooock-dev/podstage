"""The Steam Input layout of the client's shortcut (client.steaminput) on
synthetic Steam trees under tmp_path. The autouse fixture in conftest stubs
``shortcut.steam_running``: no test reads or writes the real Steam install.
The template fixture is a reduced stand-in with the shape of Valve's
"Gamepad with Mouse Trackpad", not its content."""

import re
from pathlib import Path

import pytest

from podstage.client import shortcut, steaminput

SOURCE = """﻿"controller_mappings"
{
\t"version"\t\t"3"
\t"controller_type"\t\t"controller_neptune"
\t"group"
\t{
\t\t"id"\t\t"2"
\t\t"mode"\t\t"joystick_move"
\t\t"inputs"
\t\t{
\t\t\t"click"
\t\t\t{
\t\t\t\t"activators"
\t\t\t\t{
\t\t\t\t\t"Full_Press"
\t\t\t\t\t{
\t\t\t\t\t\t"bindings"
\t\t\t\t\t\t{
\t\t\t\t\t\t\t"binding"\t\t"xinput_button JOYSTICK_RIGHT"
\t\t\t\t\t\t}
\t\t\t\t\t}
\t\t\t\t}
\t\t\t}
\t\t}
\t}
\t"group"
\t{
\t\t"id"\t\t"12"
\t\t"mode"\t\t"absolute_mouse"
\t\t"inputs"
\t\t{
\t\t\t"click"
\t\t\t{
\t\t\t\t"activators"
\t\t\t\t{
\t\t\t\t\t"Soft_Press"
\t\t\t\t\t{
\t\t\t\t\t\t"bindings"
\t\t\t\t\t\t{
\t\t\t\t\t\t\t"binding"\t\t"xinput_button JOYSTICK_RIGHT"
\t\t\t\t\t\t}
\t\t\t\t\t}
\t\t\t\t}
\t\t\t}
\t\t}
\t}
\t"preset"
\t{
\t\t"id"\t\t"0"
\t\t"group_source_bindings"
\t\t{
\t\t\t"2"\t\t"joystick active"
\t\t\t"12"\t\t"right_trackpad active"
\t\t}
\t}
}
"""

FOREIGN = """"controller_config"
{
\t"free game"
\t{
\t\t"template"\t\t"controller_neptune_gamepad_fps.vdf"
\t}
\t"12345678"
\t{
\t\t"workshop"\t\t"987654321"
\t}
}
"""


@pytest.fixture
def root(tmp_path):
    templates = tmp_path / "controller_base" / "templates"
    templates.mkdir(parents=True)
    (templates / steaminput.SOURCE).write_text(SOURCE, encoding="utf-8")
    return tmp_path


def _configset(root: Path, account: str = "12345") -> Path:
    return (root / "steamapps" / "common" / "Steam Controller Configs" / account / "config"
            / "configset_controller_neptune.vdf")


def _ours(name: str = "podstage") -> str:
    return (f'\t"{name}"\n\t{{\n\t\t"template"\t\t"{steaminput.TEMPLATE}"\n\t}}\n')


# -- template ------------------------------------------------------------------

def _last(text: str, old: str, new: str) -> str:
    """``text`` with the last ``old`` replaced by ``new``."""
    at = text.rindex(old)
    return text[:at] + new + text[at + len(old):]


R3 = "xinput_button JOYSTICK_RIGHT"


def test_template_turns_the_trackpad_click_into_a_left_click(root):
    assert steaminput.write(root, "12345") == "added"
    made = (root / "controller_base" / "templates" / steaminput.TEMPLATE).read_text(
        encoding="utf-8")
    # Only the absolute_mouse group's click changes; the stick click stays R3.
    assert made == _last(SOURCE, R3, "mouse_button LEFT")


@pytest.mark.parametrize("change", [
    lambda s: s.replace('"absolute_mouse"', '"joystick_mouse"'),          # no mouse group
    lambda s: s.replace('"joystick_move"', '"absolute_mouse"'),           # two mouse groups
    lambda s: s.replace('"12"\t\t"right_trackpad active"', '"12"\t\t"left_trackpad active"'),
    lambda s: _last(s, R3, "xinput_button A"),                         # click moved
    lambda s: s[:-3],                                                     # truncated
])
def test_unexpected_template_writes_nothing(root, change):
    src = root / "controller_base" / "templates" / steaminput.SOURCE
    changed = change(SOURCE)
    assert changed != SOURCE
    src.write_text(changed, encoding="utf-8")
    with pytest.raises(steaminput.LayoutError, match=re.escape(steaminput.SOURCE)):
        steaminput.write(root, "12345")
    assert not (src.parent / steaminput.TEMPLATE).exists()
    assert not _configset(root).exists()


def test_missing_template_writes_nothing(root):
    (root / "controller_base" / "templates" / steaminput.SOURCE).unlink()
    with pytest.raises(steaminput.LayoutError, match="not found"):
        steaminput.write(root, "12345")
    assert not _configset(root).exists()


# -- configset -------------------------------------------------------------------

def test_fresh_account_gets_a_file_with_our_entry(root):
    assert steaminput.write(root, "12345") == "added"
    assert _configset(root).read_text() == '"controller_config"\n{\n' + _ours() + "}\n"
    assert not _configset(root).with_name(
        "configset_controller_neptune.vdf.podstage-backup").exists()


def test_foreign_entries_stay_byte_identical_and_a_backup_is_made(root):
    path = _configset(root)
    path.parent.mkdir(parents=True)
    path.write_text(FOREIGN)
    path.chmod(0o600)
    assert steaminput.write(root, "12345") == "added"
    assert path.read_text() == FOREIGN[:-2] + _ours() + "}\n"
    backup = path.with_name(path.name + ".podstage-backup")
    assert backup.read_text() == FOREIGN
    assert path.stat().st_mode & 0o777 == 0o600


def test_second_write_is_unchanged(root):
    assert steaminput.write(root, "12345") == "added"
    before = _configset(root).read_bytes()
    assert steaminput.write(root, "12345") == "unchanged"
    assert _configset(root).read_bytes() == before


def test_an_unchanged_entry_restores_a_removed_template(root):
    assert steaminput.write(root, "12345") == "added"
    made = root / "controller_base" / "templates" / steaminput.TEMPLATE
    first, before = made.read_bytes(), _configset(root).read_bytes()
    made.unlink()
    assert steaminput.write(root, "12345") == "unchanged"
    assert made.read_bytes() == first
    assert _configset(root).read_bytes() == before


def test_crlf_file_gets_crlf_lines(root):
    path = _configset(root)
    path.parent.mkdir(parents=True)
    text = FOREIGN.replace("\n", "\r\n")
    path.write_bytes(text.encode())
    assert steaminput.write(root, "12345") == "added"
    assert path.read_bytes() == (text[:-3] + _ours().replace("\n", "\r\n") + "}\r\n").encode()


def test_bom_at_the_start_is_kept(root):
    path = _configset(root)
    path.parent.mkdir(parents=True)
    path.write_text("\ufeff" + FOREIGN, encoding="utf-8")
    assert steaminput.write(root, "12345") == "added"
    assert path.read_text(encoding="utf-8") == "\ufeff" + FOREIGN[:-2] + _ours() + "}\n"


def test_a_template_entry_of_ours_is_replaced_in_place(root):
    path = _configset(root)
    path.parent.mkdir(parents=True)
    text = FOREIGN.replace('"free game"', '"PodStage"', 1)
    path.write_text(text)
    assert steaminput.write(root, "12345") == "updated"
    assert path.read_text() == text.replace("controller_neptune_gamepad_fps.vdf",
                                            steaminput.TEMPLATE)
    assert path.with_name(path.name + ".podstage-backup").read_text() == text


def test_a_layout_of_the_users_own_is_kept(root):
    path = _configset(root)
    path.parent.mkdir(parents=True)
    text = FOREIGN.replace('"12345678"', '"podstage"', 1)
    path.write_text(text)
    assert steaminput.write(root, "12345") == "kept"
    assert path.read_text() == text
    assert not path.with_name(path.name + ".podstage-backup").exists()


@pytest.mark.parametrize("text", [
    "not a keyvalues file",
    '"controller_config"\n{\n\t"x"\n',
    '"something_else"\n{\n}\n',
    FOREIGN + FOREIGN,
    FOREIGN.replace("\t\"12345678\"", "\t\ufeff\"12345678\""),       # BOM inside
    FOREIGN.replace('"free game"', '"podstage"').replace('"12345678"', '"PODSTAGE"'),
    FOREIGN.replace('"free game"\n\t{\n\t\t"template"\t\t"controller_neptune_gamepad_fps.vdf"\n\t}',
                    '"podstage"\t\t"x"'),
])
def test_malformed_file_is_left_alone_with_a_reason(root, text):
    path = _configset(root)
    path.parent.mkdir(parents=True)
    path.write_text(text)
    with pytest.raises(steaminput.LayoutError, match="left untouched"):
        steaminput.write(root, "12345")
    assert path.read_text() == text
    assert not path.with_name(path.name + ".podstage-backup").exists()


def test_non_utf8_file_is_left_alone(root):
    path = _configset(root)
    path.parent.mkdir(parents=True)
    path.write_bytes(b'"controller_config"\n{\n\t"caf\xe9"\n\t{\n\t}\n}\n')
    with pytest.raises(steaminput.LayoutError, match="left untouched"):
        steaminput.write(root, "12345")


def test_symlinked_file_is_refused(root, tmp_path):
    path = _configset(root)
    path.parent.mkdir(parents=True)
    target = tmp_path / "elsewhere.vdf"
    target.write_text(FOREIGN)
    path.symlink_to(target)
    with pytest.raises(steaminput.LayoutError, match="symlink"):
        steaminput.write(root, "12345")
    assert target.read_text() == FOREIGN and path.is_symlink()


def test_running_steam_blocks_the_write(root, monkeypatch):
    monkeypatch.setattr(shortcut, "steam_running", lambda run=None: True)
    with pytest.raises(steaminput.LayoutError, match="Steam is running"):
        steaminput.write(root, "12345")
    assert not _configset(root).exists()
    assert not (root / "controller_base" / "templates" / steaminput.TEMPLATE).exists()


def test_install_all_keys_by_the_configset_of_each_account(root):
    accounts = [root / "userdata" / "111", root / "userdata" / "222"]
    other = _configset(root, "222")
    other.parent.mkdir(parents=True)
    other.write_text("broken")
    out = steaminput.install_all(accounts)
    assert out[str(_configset(root, "111"))] == "added"
    assert "left untouched" in out[str(other)]
    assert set(out) == {str(_configset(root, "111")), str(other)}
