import os
import stat

from podstage import config
from podstage.ui import instance


def test_second_acquire_fails(tmp_path):
    lock = tmp_path / "ui.lock"
    fd = instance.acquire(lock)
    assert fd is not None
    assert instance.acquire(lock) is None
    os.close(fd)
    fd2 = instance.acquire(lock)
    assert fd2 is not None
    os.close(fd2)


def test_release_lets_the_next_acquire_win(tmp_path):
    lock = tmp_path / "ui.lock"
    fd = instance.acquire(lock)
    instance.release(fd)
    fd2 = instance.acquire(lock)
    assert fd2 is not None
    instance.release(fd2)


def test_codec_round_trip():
    assert instance.decode(instance.encode("show", "tok")) == ("show", "tok")
    assert instance.decode(instance.encode("tray")) == ("tray", "")
    assert instance.decode(instance.encode("show")) == ("show", "")


def test_decode_rejects_garbage():
    for data in (b"\xff\n", b"rm -rf\n", b"", b"tray x\n"):
        assert instance.decode(data) == ("", "")


def test_runtime_dir_is_private(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_RUNTIME_DIR", str(tmp_path))
    path = instance.runtime_dir()
    assert path == tmp_path / "podstage-ui"
    assert stat.S_IMODE(path.stat().st_mode) == 0o700
    assert instance.socket_path() == path / "ui.sock"


def test_bad_token_drops_to_plain_show():
    assert instance.decode(b"show a;b\n") == ("show", "")


def test_runtime_dir_is_outside_the_container_share(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_RUNTIME_DIR", str(tmp_path))
    path = instance.runtime_dir()
    share = config.RUNTIME_SHARE_DIR
    assert path != share and share not in path.parents
    monkeypatch.delenv("XDG_RUNTIME_DIR")
    monkeypatch.setattr(config, "DATA_DIR", tmp_path / "data")
    path = instance.runtime_dir()
    assert path != share and share not in path.parents
