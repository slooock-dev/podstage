"""Tests for the host udev rule generation (the one root-gated setup step)."""

from podstage.core import udev


def test_owner_rule_grants_exactly_the_user():
    text = udev.owner_rule_text(user="alice")
    # input x4 + uinput + uhid + cuse + moonshine's per-session cuse proxy
    assert text.count('OWNER="alice"') == 8
    # DAC is purely owner-based — groups don't map through the rootless userns.
    assert "GROUP" not in text


def test_owner_rule_covers_streaming_devices_and_uinput():
    text = udev.owner_rule_text(user="alice")
    for match in ('ATTRS{name}=="Sunshine*"', 'ATTRS{name}=="libvirtualhid*"',
                  'ATTRS{name}=="*passthrough*"', 'ATTRS{id/vendor}=="28de"'):
        assert match in udev.INPUT_MATCHES
    assert udev.missing_matches(text, 'OWNER="alice"') == []
    assert 'KERNEL=="uinput"' in text
    # moonshine binds a CUSE proxy at /dev/uinput in its app sandbox; without
    # /dev/cuse Steam Input there creates no virtual controllers.
    assert 'KERNEL=="cuse"' in text
    assert 'KERNEL=="moonshine-uinput-*"' in text
    # The bundled sunshine names all its devices "Sunshine …" / "… passthrough"
    # — the old Wolf* match was a leftover and is gone.
    assert "Wolf" not in text


def test_static_rule_pins_seat9_without_group():
    text = udev.STATIC_SRC.read_text()
    rules = [ln for ln in text.splitlines() if ln and not ln.startswith("#")]
    # Every device the owner rule owns is pinned too: an unpinned one lands
    # on seat0 and the desktop receives the client's input.
    assert udev.missing_matches(text, udev.SEAT_ACTION) == []
    assert sum('ENV{ID_SEAT}="seat9"' in ln for ln in rules) == len(udev.INPUT_MATCHES)
    assert all('MODE="0600"' in ln for ln in rules)
    assert not any("Wolf" in ln for ln in rules)
    # DAC is purely owner-based (generated rule) — no GROUP grants here.
    assert not any("GROUP" in ln for ln in rules)


def test_libvirtualhid_devices_are_pinned_and_owned():
    """sunshine builds on libvirtualhid name their keyboard, mouse, touch and
    pen "libvirtualhid …" (vendor 1209, the shared pid.codes vendor). Without
    the name match they stay on seat0 and drive the desktop."""
    static = [ln for ln in udev.STATIC_SRC.read_text().splitlines()
              if ln and not ln.startswith("#")]
    owner = udev.owner_rule_text(user="alice").splitlines()
    for rules, action in ((static, udev.SEAT_ACTION), (owner, 'OWNER="alice"')):
        assert any('ATTRS{name}=="libvirtualhid*"' in ln and action in ln
                   for ln in rules)
        # Matched by name only, never by the shared vendor id.
        assert not any("1209" in ln for ln in rules)


def test_missing_matches_ignores_comments_and_other_actions():
    text = ('# ATTRS{name}=="libvirtualhid*", ENV{ID_SEAT}="seat9"\n'
            'SUBSYSTEMS=="input", ATTRS{name}=="Sunshine*", OWNER="bob"\n'
            'SUBSYSTEMS=="input", ATTRS{name}=="*passthrough*", ENV{ID_SEAT}="seat9"\n')
    assert udev.missing_matches(text, udev.SEAT_ACTION) == [
        'ATTRS{name}=="Sunshine*"', 'ATTRS{name}=="libvirtualhid*"',
        'ATTRS{id/vendor}=="28de"']


def test_install_shell_single_root_line():
    staged = {"static": udev.STATIC_SRC,
              "owner": udev.STAGING_DIR / udev.OWNER_DEST.name,
              "modules": udev.STAGING_DIR / udev.MODULES_DEST.name}
    shell = udev.install_shell(staged)
    assert "sudo" not in shell  # pkexec runs the whole line as root already
    assert str(udev.STATIC_DEST) in shell
    assert str(udev.OWNER_DEST) in shell
    assert "udevadm control --reload" in shell
    assert "udevadm trigger --sysname-match=uinput" in shell
    # cuse is rarely loaded: install persists and loads it, after the reload
    # so the add event meets the rule, and never fails the chain over it.
    assert str(udev.MODULES_DEST) in shell
    assert shell.index("udevadm control --reload") < shell.index("modprobe cuse")
    assert "modprobe cuse || true" in shell
    assert udev.MODULES_TEXT.strip().splitlines()[-1] == "cuse"


def test_install_commands_are_sudo_prefixed():
    staged = {"static": udev.STATIC_SRC,
              "owner": udev.STAGING_DIR / udev.OWNER_DEST.name,
              "modules": udev.STAGING_DIR / udev.MODULES_DEST.name}
    for cmd in udev.install_commands(staged):
        assert cmd.startswith("sudo ")


def test_stage_copies_the_static_rule_out_of_the_package(tmp_path, monkeypatch):
    """Inside the AppImage the rule sits on a FUSE mount root cannot read, so
    the pkexec install must read a staged copy."""
    monkeypatch.setattr(udev, "STAGING_DIR", tmp_path / "setup")
    staged = udev.stage()
    assert staged["static"] == tmp_path / "setup" / udev.STATIC_DEST.name
    assert staged["static"].read_text() == udev.STATIC_SRC.read_text()
