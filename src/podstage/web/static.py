"""The files the web UI may serve, fixed when the server starts.

A request name is looked up in a dict built from a walk of the asset
directory; no request value is ever joined onto a path. Symlinks are
skipped, files and directories alike: a link could point anywhere on the
host, a sandbox HOME included. ``tokens.css`` (from :mod:`podstage.ui.tokens`)
and ``i18n/<lang>.json`` (the catalogs) are generated and served under the
same open ``/static/`` routes as the files: the sign-in pages need both
before the device holds a token, and neither carries anything secret.
"""

import hashlib
import json
import os
import stat
from pathlib import Path
from typing import NamedTuple

from .. import resources
from ..ui import codes, i18n, tokens
from ..ui.translations import TABLES

TYPES = {
    ".html": "text/html; charset=utf-8",
    ".css": "text/css; charset=utf-8",
    ".mjs": "text/javascript",
    ".png": "image/png",
    ".svg": "image/svg+xml",
    ".ico": "image/x-icon",
    ".json": "application/json",
}


def web_root() -> Path:
    return resources.ROOT / "assets/web"


def tokens_css() -> str:
    """``:root{--bg:#141619;...}`` from :func:`tokens.css_vars`."""
    return ":root{" + "".join(f"{k}:{v};" for k, v in tokens.css_vars().items()) + "}\n"


def i18n_json(lang: str) -> dict | None:
    """The web catalog for ``lang``: its texts keyed by the English source
    (empty for English), the English blocker sentences by code (``codes``)
    and the game status and kind labels by code. None for a language
    without a catalog."""
    if lang not in i18n.AVAILABLE:
        return None
    return {"lang": lang, "texts": dict(TABLES.get(lang, {})),
            "codes": dict(codes.BLOCKER_TEXT),
            "game_status": dict(codes.GAME_STATUS_TEXT),
            "game_kind": dict(codes.GAME_KIND_TEXT)}


class Entry(NamedTuple):
    """A served name: a file on disk, or generated ``body`` bytes."""
    path: Path | None
    ctype: str
    etag: str
    body: bytes | None = None


class Manifest:
    """Relative POSIX name -> :class:`Entry`."""

    def __init__(self, root: Path | None = None) -> None:
        self.root = web_root() if root is None else root
        self._files: dict[str, Entry] = {}
        # os.walk does not descend into linked directories (followlinks=False).
        for dirpath, _dirs, filenames in os.walk(self.root):
            here = Path(dirpath)
            for fname in filenames:
                path = here / fname
                ctype = TYPES.get(path.suffix)
                if ctype is None:
                    continue
                st = path.lstat()
                if not stat.S_ISREG(st.st_mode):
                    continue
                name = path.relative_to(self.root).as_posix()
                self._files[name] = Entry(path, ctype, f'"{st.st_size:x}-{st.st_mtime_ns:x}"')
        self.add("tokens.css", tokens_css().encode(), TYPES[".css"])
        for lang in i18n.AVAILABLE:
            self.add(f"i18n/{lang}.json", json.dumps(i18n_json(lang)).encode(), TYPES[".json"])

    def add(self, name: str, body: bytes, ctype: str) -> None:
        """Serve ``body`` under ``name``, replacing a file of that name."""
        etag = '"' + hashlib.sha256(body).hexdigest()[:16] + '"'
        self._files[name] = Entry(None, ctype, etag, body)

    def get(self, name: str) -> Entry | None:
        return self._files.get(name)

    def names(self) -> list[str]:
        return sorted(self._files)
