"""The AppStream metainfo the AppImage ships (host/, copied by
tools/build_appimage.sh): its newest release is this version with the
CHANGELOG's date, so every version bump touches it; it and the AppImage's
.desktop file pass their validators where those are installed."""

import re
import shutil
import subprocess
import xml.etree.ElementTree as ET

import pytest

from podstage import __version__, resources

METAINFO = resources.ROOT / "host/io.github.slooock_dev.podstage.metainfo.xml"
BUILD = resources.ROOT / "tools/build_appimage.sh"
CHANGELOG = resources.ROOT / "CHANGELOG.md"
_HEADING = re.compile(r"^## \[(\d+\.\d+\.\d+)\] - (\d{4}-\d{2}-\d{2})$", re.MULTILINE)


def _root() -> ET.Element:
    return ET.parse(METAINFO).getroot()


def _releases() -> list[tuple[str, str]]:
    return [(r.get("version", ""), r.get("date", ""))
            for r in _root().findall("releases/release")]


def _changelog() -> dict[str, str]:
    return dict(_HEADING.findall(CHANGELOG.read_text()))


def _desktop_file() -> tuple[str, str]:
    """The .desktop file the build script writes into the AppDir."""
    text = BUILD.read_text()
    m = re.search(r'cat > "\$APPDIR/(\S+\.desktop)" <<\'EOF\'\n(.*?)\nEOF\n', text, re.DOTALL)
    assert m, "build_appimage.sh writes no .desktop file"
    return m.group(1), m.group(2) + "\n"


def test_newest_release_is_this_version_with_the_changelog_date():
    version, date = _releases()[0]
    assert version == __version__
    assert date == _changelog()[__version__]


def test_every_release_matches_its_changelog_heading_newest_first():
    releases = _releases()
    headings = _changelog()
    assert [(v, headings.get(v)) for v, _ in releases] == releases
    keys = [tuple(map(int, v.split("."))) for v, _ in releases]
    assert keys == sorted(keys, reverse=True) and len(set(keys)) == len(keys)


def test_component_names_the_appimage_desktop_entry():
    root = _root()
    name, desktop = _desktop_file()
    assert root.get("type") == "desktop-application"
    assert root.findtext("id") == "io.github.slooock_dev.podstage"
    assert root.find("launchable[@type='desktop-id']").text == name
    assert root.findtext("developer/name") == "slooock-dev"
    assert 'METAINFO=io.github.slooock_dev.podstage\n' in BUILD.read_text()
    cats = re.search(r"^Categories=(.*)$", desktop, re.MULTILINE).group(1)
    assert [c.text for c in root.findall("categories/category")] == \
        [c for c in cats.split(";") if c]


def test_build_removes_the_base_entries(tmp_path):
    """The script's removal lines, run on an AppDir as python-appimage
    leaves it: no foreign metainfo or desktop entry stays for a catalog."""
    base = {"usr/share/applications/python3.13.17.desktop",
            "usr/share/metainfo/python3.13.17.appdata.xml",
            "usr/share/metainfo/python3.13.17.desktop",
            "usr/share/metainfo/other.metainfo.xml"}
    for rel in base:
        (tmp_path / rel).parent.mkdir(parents=True, exist_ok=True)
        (tmp_path / rel).write_text("x")
    lines = [x for x in BUILD.read_text().splitlines()
             if x.startswith('rm -f "$APPDIR"/usr/share/')]
    subprocess.run(["bash", "-euc", "\n".join(lines)], env={"APPDIR": str(tmp_path)},
                   check=True)
    assert sorted(str(p.relative_to(tmp_path)) for p in tmp_path.rglob("*")
                  if p.is_file()) == []


@pytest.mark.skipif(shutil.which("appstreamcli") is None, reason="appstreamcli not installed")
def test_metainfo_validates():
    p = subprocess.run(["appstreamcli", "validate", "--no-net", str(METAINFO)],
                       capture_output=True, text=True, check=False)
    assert p.returncode == 0, p.stdout + p.stderr


@pytest.mark.skipif(shutil.which("desktop-file-validate") is None,
                    reason="desktop-file-validate not installed")
def test_desktop_file_validates(tmp_path):
    name, desktop = _desktop_file()
    path = tmp_path / name
    path.write_text(desktop)
    p = subprocess.run(["desktop-file-validate", str(path)],
                       capture_output=True, text=True, check=False)
    assert p.returncode == 0, p.stdout + p.stderr
