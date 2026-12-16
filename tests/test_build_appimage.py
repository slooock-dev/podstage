"""The X11 libraries tools/build_appimage.sh bundles for Qt's xcb plugin: a
dropped package makes the GUI exit without a window on minimal systems, a
host-only library (libc, libX11, libxcb, GL/EGL, glib, fontconfig, freetype,
dbus, libxkbcommon) bundled breaks it on others. Neither shows up in a build
or in pytest."""

import re

from podstage import resources

BUILD = resources.ROOT / "tools/build_appimage.sh"
PINNED = {
    "libxcb-cursor0", "libxcb-icccm4", "libxcb-image0", "libxcb-keysyms1",
    "libxcb-render-util0", "libxcb-render0", "libxcb-shape0", "libxcb-util1",
    "libxcb-xkb1", "libxkbcommon-x11-0",
}
HOST_ONLY = re.compile(
    r"^(libc6|libx11-|libxcb1|libgl|libegl|libglib|libfontconfig|libfreetype|libdbus"
    r"|libxkbcommon0)")


def _bundle() -> list[tuple[str, str]]:
    text = BUILD.read_text()
    m = re.search(r"^done <<'EOF'\n(.*?)\nEOF$", text, re.MULTILINE | re.DOTALL)
    assert m, "build_appimage.sh has no bundle list"
    return [tuple(line.split()) for line in m.group(1).splitlines()]


def test_bundle_is_the_pinned_jammy_set():
    entries = _bundle()
    for path, sha in entries:
        assert re.fullmatch(r"(main|universe)/[a-z0-9]+/[^/]+/[^/_]+_[^_]+_amd64\.deb", path)
        assert re.fullmatch(r"[0-9a-f]{64}", sha)
    names = [path.rsplit("/", 1)[1].split("_")[0] for path, _ in entries]
    assert len(names) == len(set(names))
    assert set(names) == PINNED
    assert not [n for n in names if HOST_ONLY.match(n)]
