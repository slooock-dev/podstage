"""Tests for the cross-process file locks."""

import threading

import pytest

from podstage.core import locks


def test_second_holder_is_busy(tmp_path):
    p = tmp_path / "a" / "x.lock"              # parent missing: must be created
    with locks.file_lock(p), pytest.raises(locks.LockBusy), locks.file_lock(p):
        pass
    with locks.file_lock(p):                   # released
        pass


def test_wait_gets_the_lock_once_free(tmp_path):
    p = tmp_path / "x.lock"
    held = locks.file_lock(p)
    held.__enter__()
    timer = threading.Timer(0.3, lambda: held.__exit__(None, None, None))
    timer.start()
    try:
        with locks.file_lock(p, wait=2.0):
            pass
    finally:
        timer.join()


def test_wait_gives_up_after_the_budget(tmp_path):
    p = tmp_path / "x.lock"
    with locks.file_lock(p), pytest.raises(locks.LockBusy), \
            locks.file_lock(p, wait=0.2):
        pass


def test_session_busy_reports_without_holding(tmp_path):
    assert locks.session_busy() is False
    assert not locks.SESSION_LOCK.exists()     # a probe creates nothing
    with locks.session_lock():
        assert locks.session_busy() is True
    assert locks.session_busy() is False


def test_session_lock_names_the_session(tmp_path):
    with (locks.session_lock(),
          pytest.raises(locks.LockBusy, match="starting or stopping the session"),
          locks.session_lock()):
        pass


def test_session_lock_path_is_resolved_at_call_time(tmp_path, monkeypatch):
    monkeypatch.setattr(locks, "SESSION_LOCK", tmp_path / "other" / "session.lock")
    with locks.session_lock():
        assert (tmp_path / "other" / "session.lock").exists()
