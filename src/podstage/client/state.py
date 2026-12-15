"""The client's own state: host, device token and per-sandbox answers.

``pointer`` holds the pointer mode chosen per sandbox (:data:`POINTER_MODES`):
``game`` streams a relative mouse, ``desktop`` Moonlight's absolute one
(taps and trackpad clicks hit windows; Moonlight warns at every connect
that games may misbehave, and mouse-look breaks). A sandbox without a
choice gets the suggestion of :meth:`ClientState.pointer_mode`.

``client.json`` holds the device token, a secret like a password: it is
written atomically with mode 0600 in a 0700 directory. A missing or
unreadable file loads as defaults, so a damaged file costs a new pairing,
never a crash at start.
"""

import json
import os
import tempfile
from dataclasses import asdict, dataclass, field, fields
from pathlib import Path


def _xdg(var: str, fallback: str) -> Path:
    value = os.environ.get(var, "")
    # The spec ignores a relative value.
    return Path(value) if os.path.isabs(value) else Path.home() / fallback


CONFIG_DIR = _xdg("XDG_CONFIG_HOME", ".config") / "podstage-client"
DATA_DIR = _xdg("XDG_DATA_HOME", ".local/share") / "podstage-client"
FILE = CONFIG_DIR / "client.json"

POINTER_MODES = ("game", "desktop")


@dataclass
class ClientState:
    host: str = ""                 # base URL with scheme, e.g. http://192.0.2.10:47800
    # Out of repr: a logged or dumped state would carry the device secret.
    token: str = field(default="", repr=False)
    device: str = ""
    # Versions whose update failed: never offered again. client.json of
    # 0.9.0 holds one string under "declined_version"; load() takes it over.
    declined_versions: list[str] = field(default_factory=list)
    pending_version: str = ""
    paired: dict[str, bool] = field(default_factory=dict)
    pointer: dict[str, str] = field(default_factory=dict)

    @classmethod
    def load(cls, path: Path | None = None) -> "ClientState":
        """The state in ``path`` (default :data:`FILE`). A missing file,
        broken JSON or a field of the wrong type gives the defaults;
        unknown keys are ignored."""
        path = FILE if path is None else path
        try:
            data = json.loads(path.read_text())
        except (OSError, ValueError):
            return cls()
        if not isinstance(data, dict):
            return cls()
        kwargs = {}
        for f in fields(cls):
            if f.name not in data:
                continue
            value = data[f.name]
            if f.name == "paired":
                if not isinstance(value, dict):
                    return cls()
                value = {k: v for k, v in value.items() if isinstance(k, str) and isinstance(v, bool)}
            elif f.name == "pointer":
                if not isinstance(value, dict):
                    return cls()
                value = {k: v for k, v in value.items() if isinstance(k, str) and v in POINTER_MODES}
            elif f.name == "declined_versions":
                if not isinstance(value, list):
                    return cls()
                value = [v for v in value if isinstance(v, str) and v]
            elif not isinstance(value, str):
                return cls()
            kwargs[f.name] = value
        legacy = data.get("declined_version")
        if isinstance(legacy, str) and legacy and legacy not in kwargs.get("declined_versions", []):
            kwargs["declined_versions"] = [*kwargs.get("declined_versions", []), legacy]
        return cls(**kwargs)

    def decline(self, version: str) -> None:
        """Block ``version`` for good (not saved)."""
        if version not in self.declined_versions:
            self.declined_versions.append(version)

    def pointer_mode(self, sandbox: dict) -> str:
        """The pointer mode of ``sandbox`` (an entry of the host's state): the
        saved choice, else ``desktop`` when one of its games starts the MO2
        window (``mo2_window``), else ``game``."""
        name = str(sandbox.get("name") or "")
        if name in self.pointer:
            return self.pointer[name]
        return "desktop" if sandbox.get("mo2_window") is True else "game"

    def toggle_pointer(self, sandbox: dict, path: Path | None = None) -> str:
        """Save the other mode for ``sandbox`` and return it."""
        mode = "game" if self.pointer_mode(sandbox) == "desktop" else "desktop"
        self.pointer[str(sandbox.get("name") or "")] = mode
        self.save(path)
        return mode

    def save(self, path: Path | None = None) -> None:
        """Write to ``path`` (default :data:`FILE`) through a temp file and a
        rename: a crash leaves the old file or the new one, never half of
        either."""
        path = FILE if path is None else path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.parent.chmod(0o700)
        fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")  # mode 0600
        try:
            with os.fdopen(fd, "w") as f:
                json.dump(asdict(self), f, indent=2)
                f.flush()
                os.fsync(f.fileno())
            os.replace(tmp, path)
        except BaseException:
            Path(tmp).unlink(missing_ok=True)
            raise
