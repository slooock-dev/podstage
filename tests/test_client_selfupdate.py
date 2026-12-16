"""The client's self-update (client.selfupdate) against a fake host and fake
packages, and launch.sh's rollback marker driven through ``sh``."""

import errno
import hashlib
import os
import stat
import subprocess
from pathlib import Path

import pytest

from podstage import resources
from podstage.client import selfupdate, state
from podstage.client.api import HostUnreachable
from podstage.client.state import ClientState

LAUNCH = resources.ROOT / "assets/client/launch.sh"
OLD = b"#!/bin/sh\necho podstage 0.9.0\n"


def _hello(version="0.9.1", api=1, client=True, **over):
    pkg = {"version": version, "sha256": "0" * 64, "size": 0} if client else None
    if pkg is not None:
        pkg.update(over)
    return {"product": "podstage", "version": version, "api": api, "client": pkg}


# -- decide ----------------------------------------------------------------------

def test_decide_same_version_is_none():
    assert selfupdate.decide("0.9.0", 1, _hello("0.9.0"), ClientState()) == "none"


def test_decide_newer_host_with_equal_api_offers():
    assert selfupdate.decide("0.9.0", 1, _hello("0.9.1"), ClientState()) == "offer"


def test_decide_older_host_offers_too():
    assert selfupdate.decide("0.9.1", 1, _hello("0.9.0"), ClientState()) == "offer"


def test_decide_other_api_is_required():
    assert selfupdate.decide("0.9.0", 1, _hello("0.9.1", api=2), ClientState()) == "required"


def test_decide_declined_version_with_equal_api_is_none():
    st = ClientState(declined_versions=["0.9.1"])
    assert selfupdate.decide("0.9.0", 1, _hello("0.9.1"), st) == "none"


def test_decide_declined_version_with_other_api_is_still_required():
    st = ClientState(declined_versions=["0.9.1"])
    assert selfupdate.decide("0.9.0", 1, _hello("0.9.1", api=2), st) == "required"


def test_decide_without_a_client_package_is_none():
    assert selfupdate.decide("0.9.0", 1, _hello("0.9.1", client=False), ClientState()) == "none"


# -- menu_version ----------------------------------------------------------------

def test_menu_version_names_an_offered_version():
    assert selfupdate.menu_version("0.9.0", 1, _hello("0.9.1"), ClientState()) == "0.9.1"


def test_menu_version_names_a_required_version():
    assert selfupdate.menu_version("0.9.0", 1, _hello("0.9.1", api=2), ClientState()) == "0.9.1"


def test_menu_version_hides_a_failed_version():
    st = ClientState(declined_versions=["0.9.1"])
    assert selfupdate.menu_version("0.9.0", 1, _hello("0.9.1"), st) == ""


def test_menu_version_offers_a_newer_version_than_the_failed_one():
    st = ClientState(declined_versions=["0.9.1"])
    assert selfupdate.menu_version("0.9.0", 1, _hello("0.9.2"), st) == "0.9.2"


@pytest.mark.parametrize("hello", [_hello("0.9.0"), _hello("0.9.1", client=False)])
def test_menu_version_without_an_offer_is_empty(hello):
    assert selfupdate.menu_version("0.9.0", 1, hello, ClientState()) == ""


# -- apply -----------------------------------------------------------------------

def _script(version="0.9.1", code=0):
    return f"#!/bin/sh\necho podstage {version}\nexit {code}\n".encode()


class FakeApi:
    """``download`` writes ``body`` to ``dest`` like HostApi.download; with
    ``fail_after`` it writes that many bytes and raises HostUnreachable."""

    def __init__(self, body: bytes, fail_after: int | None = None) -> None:
        self.body = body
        self.fail_after = fail_after
        self.calls: list[str] = []

    def download(self, path, dest, on_progress=None):
        self.calls.append(path)
        dest.parent.mkdir(parents=True, exist_ok=True)
        if self.fail_after is not None:
            dest.write_bytes(self.body[:self.fail_after])
            raise HostUnreachable("dropped")
        dest.write_bytes(self.body)
        if on_progress is not None:
            on_progress(len(self.body), len(self.body))


def _installed():
    d = state.DATA_DIR
    d.mkdir(parents=True, exist_ok=True)
    (d / "podstage.AppImage").write_bytes(OLD)
    (d / "podstage.AppImage").chmod(0o755)
    (d / "launch.sh").write_bytes(LAUNCH.read_bytes())
    return d


def _hello_for(body: bytes, **over):
    return _hello("0.9.1", **{"sha256": hashlib.sha256(body).hexdigest(), "size": len(body), **over})


def _run_sh(argv, **kw):
    """The trial run through ``sh``: no exec bit or shebang lookup needed,
    and nothing but the fake script runs."""
    return subprocess.run(["sh", *argv], check=kw.pop("check", False), **kw)


def test_apply_swaps_in_the_new_package_and_marks_the_attempt():
    d = _installed()
    body = _script("0.9.1")
    st = ClientState()
    seen = []
    api = FakeApi(body)
    launch = selfupdate.apply(api, _hello_for(body), st, on_progress=lambda *a: seen.append(a),
                              run=_run_sh)
    assert launch == d / "launch.sh"
    assert api.calls == ["/client/podstage.AppImage"]
    assert seen == [(len(body), len(body))]
    assert (d / "podstage.AppImage").read_bytes() == body
    assert (d / "podstage.AppImage").stat().st_mode & stat.S_IXUSR
    assert (d / "podstage.AppImage.prev").read_bytes() == OLD
    assert not (d / "podstage.AppImage.new").exists()
    assert (d / "update-pending").read_text().strip() == "0"
    assert st.pending_version == "0.9.1"
    assert ClientState.load().pending_version == "0.9.1"


def test_apply_replaces_an_older_prev():
    d = _installed()
    (d / "podstage.AppImage.prev").write_bytes(b"older")
    body = _script("0.9.1")
    selfupdate.apply(FakeApi(body), _hello_for(body), ClientState(), run=_run_sh)
    assert (d / "podstage.AppImage.prev").read_bytes() == OLD


def _rejected(body, hello, run=_run_sh):
    d = _installed()
    st = ClientState()
    with pytest.raises(selfupdate.UpdateError):
        selfupdate.apply(FakeApi(body), hello, st, run=run)
    assert (d / "podstage.AppImage").read_bytes() == OLD
    assert not (d / "podstage.AppImage.new").exists()
    assert not (d / "podstage.AppImage.prev").exists()
    assert not (d / "update-pending").exists()
    assert st.declined_versions == ["0.9.1"]
    assert st.pending_version == ""
    assert ClientState.load().declined_versions == ["0.9.1"]


def test_apply_rejects_a_wrong_sha256():
    body = _script()
    _rejected(body, _hello_for(body, sha256="f" * 64))


def test_apply_rejects_a_wrong_size():
    body = _script()
    _rejected(body, _hello_for(body, size=len(body) + 1))


def test_apply_rejects_a_package_reporting_another_version():
    body = _script("0.9.2")
    _rejected(body, _hello_for(body))


def test_apply_rejects_a_version_that_only_ends_like_the_host_version():
    body = _script("10.9.1")
    _rejected(body, _hello_for(body))


def test_apply_rejects_a_package_whose_trial_run_fails():
    body = _script("0.9.1", code=1)
    _rejected(body, _hello_for(body))


def test_apply_rejects_a_package_that_cannot_run():
    def broken(argv, **kw):
        raise OSError(8, "Exec format error")
    body = _script()
    _rejected(body, _hello_for(body), run=broken)


def test_apply_rejects_a_trial_run_that_hangs():
    def hangs(argv, **kw):
        raise subprocess.TimeoutExpired(argv, kw.get("timeout"))
    body = _script()
    _rejected(body, _hello_for(body), run=hangs)


def test_apply_trial_runs_the_new_file_with_version():
    _installed()
    body = _script()
    argvs = []

    def run(argv, **kw):
        argvs.append(argv)
        return _run_sh(argv, **kw)
    selfupdate.apply(FakeApi(body), _hello_for(body), ClientState(), run=run)
    assert argvs == [[str(state.DATA_DIR / "podstage.AppImage.new"), "--version"]]


def test_apply_without_launch_sh_downloads_nothing():
    d = _installed()
    (d / "launch.sh").unlink()
    body = _script()
    api = FakeApi(body)
    st = ClientState()
    # Its own class: the client shows a short sentence, the path goes to stderr.
    with pytest.raises(selfupdate.NoLauncher):
        selfupdate.apply(api, _hello_for(body), st, run=_run_sh)
    assert api.calls == []
    assert st.declined_versions == []


def test_apply_without_a_client_package_downloads_nothing():
    _installed()
    api = FakeApi(_script())
    with pytest.raises(selfupdate.UpdateError):
        selfupdate.apply(api, _hello(client=False), ClientState(), run=_run_sh)
    assert api.calls == []


def test_a_dropped_download_leaves_current_untouched_and_no_new_after_clean():
    d = _installed()
    body = _script()
    st = ClientState()
    with pytest.raises(HostUnreachable):
        selfupdate.apply(FakeApi(body, fail_after=5), _hello_for(body), st, run=_run_sh)
    selfupdate.clean()
    assert not (d / "podstage.AppImage.new").exists()
    assert (d / "podstage.AppImage").read_bytes() == OLD
    assert not (d / "update-pending").exists()
    assert st.pending_version == ""


def test_apply_rejects_undecodable_trial_output():
    body = b"#!/bin/sh\nprintf 'podstage 0.9.1\\377\\n'\n"
    _rejected(body, _hello_for(body))


def _enospc(*_a, **_k):
    raise OSError(errno.ENOSPC, "No space left on device")


def _fail_link_and_copy(monkeypatch):
    monkeypatch.setattr(selfupdate.os, "link", _enospc)
    monkeypatch.setattr(selfupdate.shutil, "copy", _enospc)


def _fail_marker(monkeypatch):
    real = Path.write_text

    def write_text(self, *a, **k):
        if self.name == "update-pending":
            _enospc()
        return real(self, *a, **k)
    monkeypatch.setattr(Path, "write_text", write_text)


def _fail_save(monkeypatch):
    monkeypatch.setattr(ClientState, "save", lambda self, path=None: _enospc())


def _fail_swap(monkeypatch):
    real = os.replace

    def replace(src, dst, *a, **k):
        if Path(dst).name == "podstage.AppImage":
            _enospc()
        return real(src, dst, *a, **k)
    monkeypatch.setattr(selfupdate.os, "replace", replace)


@pytest.mark.parametrize("fail", [_fail_link_and_copy, _fail_marker, _fail_save, _fail_swap])
def test_a_failed_install_step_keeps_the_current_client_without_marker(monkeypatch, fail):
    d = _installed()
    body = _script()
    st = ClientState()
    fail(monkeypatch)
    with pytest.raises(OSError):
        selfupdate.apply(FakeApi(body), _hello_for(body), st, run=_run_sh)
    assert (d / "podstage.AppImage").read_bytes() == OLD
    assert not (d / "podstage.AppImage.new").exists()
    assert not (d / "update-pending").exists()
    assert st.pending_version == ""
    assert st.declined_versions == []
    monkeypatch.undo()
    assert ClientState.load().pending_version == ""
    assert sorted(p.name for p in d.iterdir() if p.name.startswith(".")) == []


def test_apply_copies_prev_where_hard_links_fail(monkeypatch):
    d = _installed()
    body = _script()
    replaced = []
    real = os.replace

    def link(*_a, **_k):
        raise OSError(errno.EPERM, "Operation not permitted")

    def replace(src, dst, *a, **k):
        # current is never renamed away, so launch.sh always finds a client.
        assert Path(src).name != "podstage.AppImage"
        replaced.append(Path(dst).name)
        return real(src, dst, *a, **k)
    monkeypatch.setattr(selfupdate.os, "link", link)
    monkeypatch.setattr(selfupdate.os, "replace", replace)
    selfupdate.apply(FakeApi(body), _hello_for(body), ClientState(), run=_run_sh)
    assert (d / "podstage.AppImage.prev").read_bytes() == OLD
    assert (d / "podstage.AppImage.prev").stat().st_mode & stat.S_IXUSR
    assert (d / "podstage.AppImage").read_bytes() == body
    assert "podstage.AppImage.prev" in replaced


def test_clean_removes_a_leftover_new_and_download_temps():
    d = _installed()
    (d / "podstage.AppImage.new").write_bytes(b"half")
    (d / ".podstage.AppImage.new.x1y2").write_bytes(b"half")
    (d / ".podstage.AppImage.prev.x3y4").write_bytes(b"half")
    selfupdate.clean()
    assert sorted(p.name for p in d.iterdir()) == ["launch.sh", "podstage.AppImage"]


def test_clean_without_a_data_dir_is_quiet():
    selfupdate.clean()


# -- note_start / confirm_started ------------------------------------------------

def test_note_start_on_the_old_version_declines_the_pending_one():
    st = ClientState(pending_version="0.9.1")
    selfupdate.note_start("0.9.0", st)
    assert st.declined_versions == ["0.9.1"]
    assert st.pending_version == ""
    assert ClientState.load().declined_versions == ["0.9.1"]


def test_note_start_on_the_new_version_declines_nothing_and_keeps_it_pending():
    st = ClientState(pending_version="0.9.0")
    selfupdate.note_start("0.9.0", st)
    assert st.declined_versions == []
    assert st.pending_version == "0.9.0"


def test_a_new_client_that_crashes_before_confirming_is_declined_by_the_old_one(launcher):
    d, stub, run = launcher
    stub("new")
    stub("old", "podstage.AppImage.prev")
    (d / "update-pending").write_text("0\n")
    ClientState(pending_version="0.9.1").save()
    assert run() == ["new [client]|1"]            # first start of the update
    selfupdate.note_start("0.9.1", ClientState.load())
    # ...crashes before confirm_started.
    assert run() == ["old [client]|1"]            # launch.sh rolled back
    st = ClientState.load()
    selfupdate.note_start("0.9.0", st)
    assert st.declined_versions == ["0.9.1"]
    assert ClientState.load().declined_versions == ["0.9.1"]
    assert ClientState.load().pending_version == ""
    hello = _hello("0.9.1")
    assert selfupdate.decide("0.9.0", 1, hello, ClientState.load()) == "none"


def test_a_rolled_back_version_stays_blocked_after_another_fails():
    """A rolled back, then B's check fails: both stay blocked."""
    st = ClientState(pending_version="0.9.1")
    selfupdate.note_start("0.9.0", st)
    body = _script("0.9.2")
    d = _installed()
    with pytest.raises(selfupdate.UpdateError):
        selfupdate.apply(FakeApi(body), _hello("0.9.2", sha256="f" * 64, size=len(body)), st,
                         run=_run_sh)
    assert (d / "podstage.AppImage").read_bytes() == OLD
    st = ClientState.load()
    assert st.declined_versions == ["0.9.1", "0.9.2"]
    for version in ("0.9.1", "0.9.2"):
        assert selfupdate.decide("0.9.0", 1, _hello(version), st) == "none"


def test_a_confirmed_update_is_never_declined():
    d = _installed()
    (d / "update-pending").write_text("1\n")
    st = ClientState(pending_version="0.9.1")
    st.save()
    selfupdate.note_start("0.9.1", st)
    selfupdate.confirm_started(st)
    assert not (d / "update-pending").exists()
    st = ClientState.load()
    assert st.pending_version == ""
    selfupdate.note_start("0.9.1", st)
    assert st.declined_versions == []


def test_note_start_without_a_pending_update_writes_nothing():
    selfupdate.note_start("0.9.0", ClientState())
    assert not state.FILE.exists()


def test_confirm_started_removes_the_marker():
    d = _installed()
    (d / "update-pending").write_text("1\n")
    selfupdate.confirm_started(ClientState())
    assert not (d / "update-pending").exists()
    assert not state.FILE.exists()               # nothing pending: nothing written
    selfupdate.confirm_started(ClientState())    # no marker: quiet


# -- launch.sh -------------------------------------------------------------------

# Logs its name, each argument in brackets and PODSTAGE_LAUNCHER.
STUB = """#!/bin/sh
{{ printf %s "{name}"; for a; do printf ' [%s]' "$a"; done; printf '|%s\\n' "$PODSTAGE_LAUNCHER"; }} >> "$LOG"
"""


@pytest.fixture
def launcher(tmp_path):
    d = tmp_path / "data dir"
    d.mkdir()
    launch = d / "launch.sh"
    launch.write_bytes(LAUNCH.read_bytes())
    log = tmp_path / "log"

    def stub(name, file="podstage.AppImage"):
        p = d / file
        p.write_text(STUB.format(name=name))
        p.chmod(0o755)

    def run(*args):
        env = {**os.environ, "LOG": str(log)}
        env.pop("PODSTAGE_LAUNCHER", None)
        subprocess.run(["sh", str(launch), *args], env=env, check=True)
        lines = log.read_text().splitlines()
        log.unlink()
        return lines

    return d, stub, run


def test_launch_without_marker_runs_current(launcher):
    d, stub, run = launcher
    stub("current")
    assert run() == ["current [client]|1"]
    assert not (d / "update-pending").exists()


def test_launch_with_a_fresh_marker_runs_the_new_one_and_uses_the_attempt(launcher):
    d, stub, run = launcher
    stub("new")
    stub("old", "podstage.AppImage.prev")
    (d / "update-pending").write_text("0\n")
    assert run() == ["new [client]|1"]
    assert (d / "update-pending").read_text().strip() == "1"
    assert (d / "podstage.AppImage.prev").exists()


def test_launch_with_a_used_attempt_rolls_back(launcher):
    d, stub, run = launcher
    stub("new")
    stub("old", "podstage.AppImage.prev")
    (d / "update-pending").write_text("1\n")
    assert run() == ["old [client]|1"]
    assert not (d / "update-pending").exists()
    assert not (d / "podstage.AppImage.prev").exists()
    assert run() == ["old [client]|1"]


def test_launch_with_a_used_attempt_and_no_prev_runs_current(launcher):
    d, stub, run = launcher
    stub("current")
    (d / "update-pending").write_text("1\n")
    assert run() == ["current [client]|1"]
    assert (d / "update-pending").read_text().strip() == "1"


@pytest.mark.parametrize("content", ["", "garbage\n"])
def test_launch_reads_an_empty_or_garbled_marker_as_a_first_attempt(launcher, content):
    d, stub, run = launcher
    stub("new")
    stub("old", "podstage.AppImage.prev")
    (d / "update-pending").write_text(content)
    assert run() == ["new [client]|1"]
    assert (d / "update-pending").read_text().strip() == "1"


def test_launch_keeps_the_marker_when_the_rollback_fails(launcher, tmp_path, monkeypatch):
    d, stub, run = launcher
    stub("new")
    stub("old", "podstage.AppImage.prev")
    (d / "update-pending").write_text("1\n")
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    (bin_dir / "mv").write_text("#!/bin/sh\nexit 1\n")
    (bin_dir / "mv").chmod(0o755)
    monkeypatch.setenv("PATH", f"{bin_dir}:{os.environ['PATH']}")
    assert run() == ["new [client]|1"]
    assert (d / "update-pending").read_text().strip() == "1"


def test_launch_passes_arguments_after_client(launcher):
    _, stub, run = launcher
    stub("current")
    assert run("--host", "192.0.2.10", "two words") == ["current [client] [--host] [192.0.2.10] [two words]|1"]
