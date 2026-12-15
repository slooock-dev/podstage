"""Pad input of the Deck client: js event decoding, pad-to-key mapping and
the /dev/input/js* reader. No test opens a node under /dev/input: the
reader is pointed at a FIFO under tmp_path or at an empty glob."""

import os

import pytest

from podstage.client import gamepad
from podstage.client.gamepad import EVENT, JsPadSource, Mapper, decode

BUTTON, AXIS, INIT = 0x01, 0x02, 0x80


def _ev(type_: int, number: int, value: int, time_ms: int = 0) -> bytes:
    return EVENT.pack(time_ms, value, type_, number)


def test_decode_drops_init_events():
    buf = _ev(BUTTON | INIT, 0, 0) + _ev(BUTTON, 0, 1) + _ev(AXIS, 7, 32767)
    assert decode(buf) == [("button", 0, 1), ("axis", 7, 32767)]


def test_decode_ignores_a_trailing_partial_event():
    assert decode(_ev(BUTTON, 1, 1) + b"\x00\x01") == [("button", 1, 1)]


def test_button_a_is_return_on_press_only():
    m = Mapper()
    assert m.feed("button", 0, 1, 0) == ["Return"]
    assert m.feed("button", 0, 0, 10) == []


def test_b_and_start_buttons():
    m = Mapper()
    assert m.feed("button", 1, 1, 0) == ["Escape"]
    assert m.feed("button", 7, 1, 0) == ["Menu"]


def test_button_y_reports_hold_down_and_up():
    m = Mapper()
    assert m.feed("button", 3, 1, 0) == ["HoldDown"]
    assert m.feed("button", 3, 0, 900) == ["HoldUp"]


def test_unmapped_buttons_give_nothing():
    m = Mapper()
    assert [m.feed("button", n, 1, 0) for n in (2, 4, 5, 6, 8, 9, 10)] == [[]] * 7


def test_hat_down_repeats_while_held():
    m = Mapper()
    assert m.feed("axis", 7, 32767, 1000) == ["Down"]
    assert m.tick(1100) == []
    assert m.tick(1250) == ["Down"]
    assert m.tick(1300) == []
    assert m.tick(1500) == ["Down"]


def test_hat_release_then_opposite_direction():
    m = Mapper()
    m.feed("axis", 7, 32767, 0)
    assert m.feed("axis", 7, 0, 50) == []
    assert m.tick(400) == []
    assert m.feed("axis", 7, -32767, 500) == ["Up"]


def test_hat_left_right_and_stick():
    m = Mapper()
    assert m.feed("axis", 6, -32767, 0) == ["Left"]
    assert m.feed("axis", 6, 0, 10) == []
    assert m.feed("axis", 0, 30000, 20) == ["Right"]
    assert m.feed("axis", 1, -30000, 30) == ["Up"]


def test_stick_below_threshold_gives_nothing():
    m = Mapper()
    assert m.feed("axis", 0, 15000, 0) == []
    assert m.feed("axis", 1, -15999, 0) == []
    assert m.tick(1000) == []


def test_stick_jitter_near_the_threshold_presses_once():
    m = Mapper()
    assert m.feed("axis", 0, 17000, 0) == ["Right"]
    assert m.feed("axis", 0, 15500, 10) == []
    assert m.feed("axis", 0, 17000, 20) == []


def test_same_direction_with_another_value_does_not_press_again():
    m = Mapper()
    assert m.feed("axis", 1, 20000, 0) == ["Down"]
    assert m.feed("axis", 1, 32767, 100) == []


def test_triggers_and_right_stick_never_map():
    m = Mapper()
    for axis, value in ((2, -32767), (5, -32767), (2, 32767), (5, 32767), (3, 32767), (4, -32767)):
        assert m.feed("axis", axis, value, 0) == []
    assert m.tick(5000) == []
    assert not m.held


def test_held_reflects_an_active_axis():
    m = Mapper()
    m.feed("axis", 7, 32767, 0)
    assert m.held
    m.feed("axis", 7, 0, 10)
    assert not m.held


def test_custom_repeat_interval():
    m = Mapper(repeat_ms=100)
    m.feed("axis", 6, 32767, 0)
    assert m.tick(100) == ["Right"]


def test_open_is_false_without_a_node(monkeypatch):
    monkeypatch.setattr(gamepad.glob, "glob", lambda pattern: [])
    src = JsPadSource()
    assert src.open() is False
    assert src.fileno() == -1
    assert src.read() == []


def test_reads_events_from_the_first_node(tmp_path):
    fifo = tmp_path / "js0"
    os.mkfifo(fifo)
    src = JsPadSource(str(tmp_path / "js*"))
    assert src.open() is True
    try:
        fd = os.open(fifo, os.O_WRONLY | os.O_NONBLOCK)
        try:
            os.write(fd, _ev(BUTTON | INIT, 0, 0) + _ev(BUTTON, 1, 1) + _ev(AXIS, 6, -32767))
        finally:
            os.close(fd)
        assert src.read() == [("button", 1, 1), ("axis", 6, -32767)]
        assert src.read() == []            # nothing more, no block
    finally:
        src.close()
    assert src.fileno() == -1


@pytest.mark.skipif(os.geteuid() == 0, reason="mode 0 does not stop root")
def test_unreadable_node_is_skipped(tmp_path):
    locked = tmp_path / "js0"
    locked.write_bytes(b"")
    locked.chmod(0)                        # EACCES, as a node of another seat
    fifo = tmp_path / "js1"
    os.mkfifo(fifo)
    src = JsPadSource(str(tmp_path / "js*"))
    try:
        assert src.open() is True
        assert src.path == str(fifo)
    finally:
        src.close()


def test_lost_node_closes_and_reopens(monkeypatch, tmp_path):
    fifo = tmp_path / "js0"
    os.mkfifo(fifo)
    src = JsPadSource(str(tmp_path / "js*"))
    assert src.open()

    def gone(fd, n):
        raise OSError(19, "No such device")       # ENODEV

    monkeypatch.setattr(gamepad, "_read", gone)
    fifo.unlink()
    assert src.read() == []
    assert src.fileno() == -1                     # no node left to reopen


def test_reopen_counts_even_with_the_same_fd(monkeypatch, tmp_path):
    os.mkfifo(tmp_path / "js0")
    src = JsPadSource(str(tmp_path / "js*"))
    assert src.open() and src.opens == 1
    calls = []

    def gone_once(fd, n):
        if not calls:
            calls.append(fd)
            raise OSError(19, "No such device")
        raise BlockingIOError

    monkeypatch.setattr(gamepad, "_read", gone_once)
    try:
        assert src.read() == []
        assert src.opens == 2 and src.fileno() >= 0
    finally:
        src.close()
