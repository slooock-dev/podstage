"""containers/runtime/seat-shim.c mirror opens against a stub libseat.

The shim is built with -DPS_SHIM_TEST and preloaded into a small caller
linked against a stub libseat that logs what reaches "seatd". A temp dir
stands in for /dev/input-real (PS_INPUT_REAL_DIR, read only by that test
build), another for the symlink mirror.
"""
import os
import shutil
import subprocess
from pathlib import Path

import pytest

from podstage import resources

SHIM = resources.ROOT / "containers" / "runtime" / "seat-shim.c"
CC = shutil.which("cc") or shutil.which("gcc")

pytestmark = pytest.mark.skipif(CC is None, reason="needs a C compiler")

STUB_LIBSEAT = r"""
#include <fcntl.h>
#include <stdio.h>
int libseat_open_device(void *seat, const char *path, int *fd) {
    (void)seat;
    printf("seatd open %s\n", path);
    *fd = open("/dev/null", O_RDONLY);
    return 3;
}
int libseat_close_device(void *seat, int id) {
    (void)seat;
    printf("seatd close %d\n", id);
    return 0;
}
"""

CALLER = r"""
#include <stdio.h>
#include <sys/stat.h>
#include <unistd.h>
int libseat_open_device(void *seat, const char *path, int *fd);
int libseat_close_device(void *seat, int id);
int main(int argc, char **argv) {
    (void)argc;
    int fd = -1;
    int id = libseat_open_device(NULL, argv[1], &fd);
    struct stat st;
    printf("id %d ino %lu\n", id,
           fd >= 0 && fstat(fd, &st) == 0 ? (unsigned long)st.st_ino : 0UL);
    printf("close %d\n", libseat_close_device(NULL, id));
    fflush(stdout);
    if (fd >= 0) close(fd);
    return 0;
}
"""


@pytest.fixture(scope="module")
def build(tmp_path_factory) -> Path:
    d = tmp_path_factory.mktemp("shim")
    (d / "stub.c").write_text(STUB_LIBSEAT)
    (d / "caller.c").write_text(CALLER)
    for cmd in (
        [CC, "-DPS_SHIM_TEST", "-shared", "-fPIC", "-O2", "-pthread",
         "-o", d / "shim.so", SHIM],
        [CC, "-shared", "-fPIC", "-O2", "-pthread", "-o", d / "shim-image.so",
         SHIM],
        [CC, "-shared", "-fPIC", "-o", d / "libseat.so", d / "stub.c"],
        [CC, "-o", d / "caller", d / "caller.c", f"-L{d}", "-lseat",
         f"-Wl,-rpath,{d}"],
    ):
        subprocess.run(cmd, check=True, capture_output=True)
    return d


@pytest.fixture
def dirs(tmp_path: Path) -> tuple[Path, Path]:
    real, mirror = tmp_path / "input-real", tmp_path / "input"
    real.mkdir()
    mirror.mkdir()
    for name in ("event5", "event6", "js0"):
        (real / name).write_text("")
        (mirror / name).symlink_to(real / name)
    return real, mirror


def _call(build: Path, real: Path, path: Path,
          shim: str = "shim.so") -> subprocess.CompletedProcess:
    env = {**os.environ, "LD_PRELOAD": str(build / shim),
           "PS_INPUT_REAL_DIR": str(real)}
    return subprocess.run([build / "caller", str(path)], env=env,
                          capture_output=True, text=True, timeout=10, check=True)


def test_mirrored_event_node_opens_past_seatd(build, dirs):
    """seatd refuses the canonical /dev/input-real path; the shim opens the
    real node itself and closes its id without seatd."""
    real, mirror = dirs
    r = _call(build, real, mirror / "event5")
    lines = r.stdout.splitlines()
    assert lines == [f"id {0x10000} ino {(real / 'event5').stat().st_ino}",
                     "close 0"]
    assert f"open {mirror / 'event5'} via {real / 'event5'}" in r.stderr


def _assert_seatd(r: subprocess.CompletedProcess, path: Path) -> None:
    assert r.stdout.splitlines() == [
        f"seatd open {path}",
        f"id 3 ino {os.stat('/dev/null').st_ino}",
        "seatd close 3", "close 0"]
    assert "[seat-shim] open" not in r.stderr


def test_unmirrored_paths_still_go_to_seatd(build, dirs, tmp_path):
    """A node outside the real dir, a lookalike dir, a non-event node and a
    link repointed at another event node all stay seatd's to refuse."""
    real, mirror = dirs
    other = tmp_path / "event7"
    other.write_text("")
    lookalike = tmp_path / "input-realX"
    lookalike.mkdir()
    (lookalike / "event8").write_text("")
    (mirror / "event8").symlink_to(lookalike / "event8")
    (mirror / "event9").symlink_to(real / "event6")
    for path in (other, mirror / "event8", mirror / "js0", mirror / "event9"):
        _assert_seatd(_call(build, real, path), path)


def test_image_build_ignores_the_test_dir_override(build, dirs):
    real, mirror = dirs
    path = mirror / "event5"
    _assert_seatd(_call(build, real, path, shim="shim-image.so"), path)


def test_failed_mirror_open_reports_errno(build, dirs):
    real, mirror = dirs
    (real / "event5").chmod(0)
    if os.access(real / "event5", os.R_OK):
        pytest.skip("running as root, permissions do not apply")
    r = _call(build, real, mirror / "event5")
    assert r.stdout.splitlines()[0] == "id -1 ino 0"
    assert "FAILED: Permission denied" in r.stderr
