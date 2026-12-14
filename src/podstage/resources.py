"""Where podstage's non-Python files live: image sources, udev rule, icon.

A source checkout serves them from the repo root (``containers/``, ``host/``,
``assets/``), so an edit under ``containers/`` is what the next image build
and the staleness hash see. A wheel or the AppImage carries the same tree
under ``podstage/_assets`` (``pyproject.toml`` force-includes it). The
relative layout is identical in both, so callers only ever join paths onto
:data:`ROOT`.

Inside the AppImage :data:`ROOT` is on the image's FUSE mount, which root
cannot read: anything handed to a pkexec/sudo step must be copied out first
(see :func:`podstage.core.udev.stage`).
"""

from pathlib import Path

_PKG = Path(__file__).resolve().parent
_CHECKOUT = _PKG.parents[1]  # src/podstage -> repo root


def _is_checkout(root: Path) -> bool:
    return (root / "pyproject.toml").is_file() and (root / "containers").is_dir()


IS_CHECKOUT = _is_checkout(_CHECKOUT)
ROOT = _CHECKOUT if IS_CHECKOUT else _PKG / "_assets"
