"""Text checks on the image Containerfiles for failures that only show in a
full image build against the current Arch packages."""

import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RT = ROOT / "containers" / "runtime"
MS = ROOT / "containers" / "moonshine"


def _run_instructions(path: Path) -> list[str]:
    """The Containerfile's RUN instructions, continuation lines joined."""
    code = "\n".join(line for line in path.read_text().splitlines()
                     if not line.lstrip().startswith("#"))
    code = code.replace("\\\n", " ")
    return [line for line in code.splitlines() if line.startswith("RUN ")]


def test_images_empty_the_package_cache():
    """`pacman -Scc --noconfirm` takes the default answer N to emptying the
    cache: the packages stay in the image, silently. A later layer cannot
    shrink an earlier one, so every installing RUN empties it itself."""
    for path in (RT / "Containerfile", MS / "Containerfile"):
        runs = _run_instructions(path)
        installs = [r for r in runs if re.search(r"pacman -(?:S[yu]*|U) ", r)]
        assert installs, path
        for run in installs:
            assert "pacman -Scc --noconfirm" not in run, run
            assert "yes | pacman -Scc" in run, run


def test_runtime_image_strips_known_file_caps_before_the_guard():
    """An effective file capability the rootless container cannot grant makes
    the binary unexecutable; the guard loop fails the build on any binary not
    stripped by name. `setcap -r` exits 1 on a file without capabilities, so
    the strip runs only where getcap reports one."""
    run = next(r for r in _run_instructions(RT / "Containerfile") if "setcap -r" in r)
    loop = run.index("for f in /usr/bin/*")
    strip = run[:loop]
    assert "for f in /usr/bin/labwc /usr/bin/newuidmap /usr/bin/newgidmap; do" in strip
    assert 'if [ -n "$(getcap "$f" 2>/dev/null)" ]; then setcap -r "$f"; fi' in strip
    assert "setcap -r /usr/bin/" not in run
    assert "getcap" in run[loop:] and "exit 1" in run[loop:]


def test_wlroots_build_does_not_fail_on_warnings():
    """wlroots builds with -Werror; a newer system header (libinput adding a
    switch enum value) would otherwise fail the image build."""
    run = next(r for r in _run_instructions(RT / "Containerfile") if "meson setup" in r)
    assert "-Dwerror=false" in run
