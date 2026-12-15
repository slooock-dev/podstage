"""Configuration model and on-disk paths for podstage.

Config lives under ``$XDG_CONFIG_HOME/podstage`` (default ``~/.config/podstage``).
Runtime state (overlay storage, web credentials, container state) lives under
``$XDG_DATA_HOME/podstage``; the sandbox HOMEs under ``SESSIONS_HOME_ROOT``.
``doctor`` does not require any of it to exist.
"""

import hashlib
import json
import os
import re
import secrets
import shutil
import tomllib
from collections.abc import Set as AbstractSet
from dataclasses import asdict, dataclass, field, fields
from pathlib import Path

# Safe at module level: core.backends is a pure registry and imports nothing
# from podstage (core.runtime imports THIS module, not the other way round),
# and resources only resolves paths.
from . import resources
from .core import backends


def _xdg(env: str, default: Path) -> Path:
    raw = os.environ.get(env)
    return Path(raw) if raw else default


HOME = Path.home()
CONFIG_DIR = _xdg("XDG_CONFIG_HOME", HOME / ".config") / "podstage"
DATA_DIR = _xdg("XDG_DATA_HOME", HOME / ".local/share") / "podstage"
CONFIG_FILE = CONFIG_DIR / "config.toml"
# Volatile session data the container hands the host (the probe's 1 Hz fps
# sample). XDG_RUNTIME_DIR is a tmpfs, so a per-second rewrite never touches
# the disk; DATA_DIR only as a fallback for sessions without one.
RUNTIME_SHARE_DIR = _xdg("XDG_RUNTIME_DIR", DATA_DIR / "runtime") / "podstage"

# Streaming Steam instances get their own $HOME so a second Steam can run
# concurrently with the desktop one (Steam is single-instance per HOME).
# These sandboxes hold a logged-in Steam and grow to gigabytes, so by
# default they live in a `homes/` next to the podstage source (matching
# .gitignore's /homes/), not directly in $HOME. Without a checkout (wheel,
# AppImage) there is no source dir to sit beside, so they go to the data dir.
# Override per install via config.toml's `sessions_home_root`.
def _default_sessions_home_root() -> Path:
    if resources.IS_CHECKOUT:
        return resources.ROOT / "homes"
    return DATA_DIR / "homes"


def _persisted_sessions_home_root() -> Path | None:
    """Read `sessions_home_root` from config.toml without building AppConfig —
    this module is imported before the config is loaded."""
    try:
        if CONFIG_FILE.exists():
            val = tomllib.loads(CONFIG_FILE.read_text()).get("sessions_home_root")
            if val:
                return Path(val).expanduser()
    except (OSError, tomllib.TOMLDecodeError):
        pass
    return None


SESSIONS_HOME_ROOT = _persisted_sessions_home_root() or _default_sessions_home_root()


# Shared host libraries are overlay-mounted (host = read-only lowerdir); the
# writable upper/work dirs live here, per sandbox and library. NOT in the
# sandbox HOME: writing an active overlay's upper through the HOME bind mount
# is undefined behavior.
def overlay_root(home_dir: Path) -> Path:
    """Overlay storage for one sandbox's shared-library mounts."""
    slug = hashlib.sha1(str(Path(home_dir).resolve()).encode()).hexdigest()[:12]
    return DATA_DIR / "overlays" / slug


# moonshine's own default for stream.video.fec_percentage, read from its
# source at the pinned commit (moonshine-core/src/session/stream/video/mod.rs,
# `impl Default for VideoStreamConfig`). Only ever *shown*: the profile stores
# -1 for "leave moonshine's default alone", so an upstream change carries
# through instead of being frozen here.
MOONSHINE_FEC_DEFAULT = 20


def parse_extra_mount(entry: str) -> tuple[Path, bool]:
    """``(path, writable)`` for one ``extra_mounts`` entry.

    ``"/abs/path"`` mounts as a read-only overlay, ``"/abs/path:rw"`` as a
    plain writable bind. Raises ``ValueError`` for a relative path.
    """
    writable = entry.endswith(":rw")
    path_s = entry[:-3] if writable else entry
    p = Path(path_s).expanduser()
    if not p.is_absolute():
        raise ValueError(
            f"extra mount must be an absolute path (got {entry!r})")
    return p, writable


def overlay_dirs(home_dir: Path, library_path: Path) -> tuple[Path, Path]:
    """(upperdir, workdir) for one shared library's overlay mount. upper and
    work must be siblings on the same filesystem and work must start empty."""
    slug = hashlib.sha1(str(library_path).encode()).hexdigest()[:10]
    root = overlay_root(home_dir) / f"{library_path.parent.name}-{slug}"
    return root / "upper", root / "work"

# Save sync vaults (core.savesync): one folder per sandbox and game, mounted
# read-write into the session at its own path.
SAVES_ROOT = DATA_DIR / "saves"


def saves_vault(sandbox: str, game_id: str) -> Path:
    """The vault of one game's save sync. Reads ``SAVES_ROOT`` at call time."""
    return SAVES_ROOT / sandbox / game_id


# Own copies (GameEntry.own_files): per sandbox and game, bound over the
# desktop file in the session. Outside the HOME volume, like the vaults.
OWN_ROOT = DATA_DIR / "own"


def own_game_dir(sandbox: str, game_id: str) -> Path:
    """The folder of one game's own copies in ``sandbox``. Reads
    ``OWN_ROOT`` at call time."""
    return OWN_ROOT / sandbox / game_id


def own_copy_path(sandbox: str, game_id: str, host_path: str) -> Path:
    """The sandbox's own copy of the desktop file ``host_path`` (expanded,
    absolute). The hash keeps two files of the same name apart."""
    slug = hashlib.sha1(host_path.encode()).hexdigest()[:12]
    return own_game_dir(sandbox, game_id) / f"{slug}-{Path(host_path).name}"


# Generated per install; a fixed default would be a known LAN-reachable credential.
WEB_CREDENTIALS_FILE = DATA_DIR / "runtime" / "web_credentials.json"


def sunshine_web_credentials() -> tuple[str, str]:
    """(user, password) for the sunshine web UI, creating them on first use.

    The GUI, CLI and container start all read the same file, so pairing keeps
    working across restarts. An explicit PS_WEB_USER/PS_WEB_PASS in the
    environment overrides these at the call sites."""
    try:
        data = json.loads(WEB_CREDENTIALS_FILE.read_text())
        if data.get("user") and data.get("password"):
            return data["user"], data["password"]
    except (OSError, ValueError):
        pass
    creds = {"user": "podstage", "password": secrets.token_urlsafe(15)}
    WEB_CREDENTIALS_FILE.parent.mkdir(parents=True, exist_ok=True)
    WEB_CREDENTIALS_FILE.touch(mode=0o600, exist_ok=True)
    WEB_CREDENTIALS_FILE.chmod(0o600)  # tighten a pre-existing looser file too
    WEB_CREDENTIALS_FILE.write_text(json.dumps(creds))
    return creds["user"], creds["password"]


# Experimental features: key → container env var (set to "enabled" at session
# start). Single registry — the Setup page renders its card from this, the
# labels live in ui/pages/setup_page.py. Add/remove features HERE.
EXPERIMENTAL_FEATURES: dict[str, str] = {
    "hdr": "PS_HDR",                         # gamescope HDR output + DXVK_HDR
    # SUNSHINE ONLY (session.py drops it for moonshine, which drives its own
    # gamepads): sunshine emulates a DualSense instead of the default Xbox
    # pad. Wanted whenever the client streams with a PlayStation controller,
    # because sunshine's `gamepad = auto` picks a DualSense for such a client
    # anyway and fails without /dev/uhid. Mounts the host /dev.
    "gamepad_ds5": "PS_GAMEPAD_DS5",
    # SUNSHINE ONLY (session.py drops it for moonshine): routes /dev/input
    # through removable symlinks (tmpfs + mirror daemon) so `session
    # gamepad-reconnect` can fake an unplug/replug of the streamed pads.
    "gamepad_reconnect": "PS_GAMEPAD_RECONNECT",
}


# Common client resolution presets (output size of the virtual gamescope display).
RESOLUTION_PRESETS: dict[str, tuple[int, int, int]] = {
    "deck": (1280, 800, 60),        # Steam Deck native (LCD; OLED can do 90)
    "1080p60": (1920, 1080, 60),
    "1080p120": (1920, 1080, 120),
    "1440p60": (2560, 1440, 60),
    "4k60": (3840, 2160, 60),
}


def parse_dimensions(spec: str) -> tuple[int, int, int]:
    """Resolve a preset key or a 'WxH@R' string to (width, height, refresh)."""
    if spec in RESOLUTION_PRESETS:
        return RESOLUTION_PRESETS[spec]
    wh, _, r = spec.partition("@")
    w, _, h = wh.partition("x")
    return int(w), int(h), int(r or 60)


_VALID_CLIENT_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_-]*$")


def validate_client_name(name: str) -> str:
    """Guard a client/profile name: it becomes a systemd instance
    (``podstage-runtime@<name>``) and a sandbox directory (``homes/<name>``),
    so it must not contain path separators, ``..`` or systemd-escape
    characters. Returns the name unchanged; raises ``ValueError`` otherwise.
    """
    if not _VALID_CLIENT_NAME.match(name):
        raise ValueError(
            f"invalid client name {name!r} — use letters, digits, '-' and '_' "
            "only (must start with a letter or digit)")
    return name


GAME_KINDS = ("proton", "native", "umu")
ART_SLOTS = ("grid", "wide", "hero", "logo", "icon")
_GAME_ID = re.compile(r"^[a-z0-9][a-z0-9-]{0,62}$")


@dataclass
class SavePair:
    """One save folder synced between the host and the session.

    ``host`` is a host folder (``~``, ``${HOST_HOME}``). ``sandbox`` is the
    path inside the session (``${SANDBOX_HOME}``, ``${PREFIX}`` for the
    game's Wine prefix root); empty derives it from ``host``
    (core.games.default_sandbox_path).
    """

    host: str = ""
    sandbox: str = ""

    @classmethod
    def from_dict(cls, data: dict) -> "SavePair":
        """Unknown keys dropped, missing ones empty: a broken pair loads and
        validation names it (core.games.save_problems)."""
        known = {f.name for f in fields(cls)}
        return cls(**{k: str(v) for k, v in data.items() if k in known})

    def to_dict(self) -> dict:
        return {"host": self.host, **({"sandbox": self.sandbox} if self.sandbox else {})}


@dataclass
class GameEntry:
    """One non-Steam game of a sandbox, written into its Steam as a shortcut.

    kind:
      * "proton": ``target`` is a Windows exe, run by Steam through a compat
        tool (``compat_tool``, empty = the sandbox's global default);
      * "native": ``target`` is a Linux program or script;
      * "umu": ``target`` is a Windows exe started by ``umu-run`` with
        ``WINEPREFIX=prefix``.
    Paths and values may use ``~`` and ``${HOST_HOME}`` (the host home) and
    ``${SANDBOX_HOME}`` (the sandbox home as the session sees it). Host paths
    keep their location inside the session. ``mounts`` uses the
    ``extra_mounts`` syntax; the folders of ``target``, ``workdir`` and
    ``prefix`` are added read-only on their own (core.games.game_mounts).

    Taken over from a desktop shortcut (proton only):
      * ``shared_prefix``: the host compat data folder (holding ``pfx/``),
        used in place and mounted writable. Excludes ``saves``: the saves
        are the desktop's.
      * ``own_files``: host files inside a live-shared folder that the
        sandbox keeps its own copy of (config.own_copy_path).
      * ``desktop_appid``: the host shortcut's appid, 0 for none; marks the
        entry as taken over, never used to find the prefix.
    """

    id: str
    name: str
    kind: str = "proton"
    target: str = ""
    args: str = ""
    workdir: str = ""
    env: dict[str, str] = field(default_factory=dict)
    compat_tool: str = ""
    prefix: str = ""
    mounts: list[str] = field(default_factory=list)
    # Paths per ART_SLOTS key; missing keys mean "no picture".
    art: dict[str, str] = field(default_factory=dict)
    # Regex searched in host command lines before a session starts; a match
    # means the game (or its prefix) is in use on the desktop.
    host_lock: str = ""
    autostart: bool = False
    # Save folders synced at game start and end (core.savesync);
    # [[sessions.games.saves]] in TOML.
    saves: list[SavePair] = field(default_factory=list)
    shared_prefix: str = ""
    own_files: list[str] = field(default_factory=list)
    desktop_appid: int = 0

    def __post_init__(self) -> None:
        # Entries that are not tables are dropped instead of failing the load.
        saves = self.saves if isinstance(self.saves, list) else []
        self.saves = [p if isinstance(p, SavePair) else SavePair.from_dict(p)
                      for p in saves if isinstance(p, (SavePair, dict))]

    @classmethod
    def from_dict(cls, data: dict) -> "GameEntry":
        known = {f.name for f in fields(cls)}
        return cls(**{k: v for k, v in data.items() if k in known})

    def to_dict(self) -> dict:
        """TOML form: empty optional fields left out."""
        out = asdict(self)
        out["saves"] = [p.to_dict() for p in self.saves]
        return {k: v for k, v in out.items()
                if k in ("id", "name", "kind") or v not in ("", [], {}, False)}

    def validate(self) -> None:
        """Raise ``ValueError`` for an entry podstage cannot write."""
        if not _GAME_ID.match(self.id):
            raise ValueError(f"invalid game id {self.id!r}: lower-case letters, "
                             "digits and '-' only")
        if not self.name.strip():
            raise ValueError(f"game {self.id!r} has no name")
        if self.kind not in GAME_KINDS:
            raise ValueError(f"game {self.id!r}: unknown kind {self.kind!r}")
        if not self.target.strip():
            raise ValueError(f"game {self.id!r} has no target")
        workdir = self.workdir.strip()
        if workdir:
            # Imported here: core.games imports this module.
            from .core import games
            # The launcher's `cd` exits 1 on a relative folder: the game
            # would not start, without a message.
            if not games.expand(workdir).startswith("/"):
                raise ValueError(f"game {self.id!r}: workdir must be an "
                                 f"absolute path (got {workdir!r})")
        unknown = set(self.art) - set(ART_SLOTS)
        if unknown:
            raise ValueError(f"game {self.id!r}: unknown art slot(s) "
                             + ", ".join(sorted(unknown)))
        if self.host_lock:
            try:
                re.compile(self.host_lock)
            except re.error as e:
                raise ValueError(f"game {self.id!r}: host_lock is not a "
                                 f"valid pattern ({e})") from None
        if self.shared_prefix.strip():
            if self.kind != "proton":
                raise ValueError(f"game {self.id!r}: shared_prefix needs kind "
                                 "proton")
            if self.saves:
                raise ValueError(f"game {self.id!r}: shared prefix: saves are "
                                 "the desktop's, no sync")
            if "STEAM_COMPAT_DATA_PATH" in self.env:
                raise ValueError(f"game {self.id!r}: STEAM_COMPAT_DATA_PATH in "
                                 "env contradicts shared_prefix")


def game_slug(name: str, taken: AbstractSet[str] = frozenset()) -> str:
    """A free ``GameEntry.id`` derived from ``name``."""
    base = re.sub(r"[^a-z0-9]+", "-", name.lower()).strip("-")[:56] or "game"
    slug, n = base, 2
    while slug in taken:
        slug, n = f"{base}-{n}", n + 1
    return slug


@dataclass
class SessionConfig:
    """One sandboxed Steam instance and how it streams (Big Picture).

    resolution:
      * a preset key ("deck", "1080p60", …) or "WxH@R", or
      * "ask" → chosen when you start the session.
      With dynamic_resolution (default) the session renders at the connecting
      client's resolution and the profile resolution is only the pre-connect
      canvas; without it, the session renders at the profile resolution.
    app_ids:
      * empty (default) → the *whole* installed library is shared into the sandbox
        (games are picked inside Big Picture), or
      * a list → only those apps are shared.
    home: overrides the isolated-Steam HOME directory name (defaults to `name`),
      so a renamed profile can reuse an already-logged-in sandbox.
    """

    name: str
    resolution: str = "deck"
    # Render at the connecting client's resolution (PS_DYNAMIC_RES). Off =
    # fixed profile resolution. sunshine locks the first client's mode until
    # the session restarts; moonshine rebuilds compositor and gamescope per
    # session, so there it follows every reconnect (backends.res_locked).
    dynamic_resolution: bool = True
    app_ids: list[int] = field(default_factory=list)
    # Streaming backend: "sunshine" (default) or "moonshine". See
    # core/backends.py; moonshine needs a GPU with a Vulkan video-encode
    # queue and has no live config API.
    backend: str = "sunshine"
    # moonlight base port; the rest of the port block derives from it. The
    # key keeps its historical name so existing config.toml files keep their
    # ports (an unknown key would silently fall back to the default).
    sunshine_port_base: int = 47989
    home: str = ""
    # Extra sunshine.conf lines (key → value), e.g. {"nvenc_preset": "1"}.
    # Injected via PS_SUNSHINE_EXTRA on every start — the durable counterpart
    # to live changes through the web API (which die with the container).
    # sunshine backend only; moonshine has its own two settings below.
    sunshine_extra: dict[str, str] = field(default_factory=dict)
    # moonshine ignores unknown config keys silently.
    #
    # Forward error correction in percent (stream.video.fec_percentage).
    # -1 keeps moonshine's own default, which is deliberate: the value is not
    # readable from the outside, and 0 is a legitimate setting of its own
    # ("no FEC", fine on a wired LAN) rather than a stand-in for "unset".
    moonshine_fec_percent: int = -1
    # XKB layout of the streamed session (compositor.keyboard). Empty keeps
    # moonshine's default, which is "us". The sunshine pipeline has no
    # equivalent setting.
    moonshine_keyboard_layout: str = ""
    moonshine_keyboard_variant: str = ""
    # Minutes moonshine keeps a session without a client (stream.timeout).
    # When it runs out, moonshine ends the session and with it Steam and the
    # running game, unsaved progress included: a client that sleeps or drops
    # its WiFi must be able to come back within this window.
    moonshine_disconnect_grace_min: int = 10
    # Seconds between in-container preview-thumbnail captures; 0 disables the
    # preview. Applied at container start via PS_THUMBNAIL(_INTERVAL).
    preview_interval_s: int = 10
    # Extra host directories mounted into the session (non-Steam games or
    # launchers, started from Big Picture via non-Steam shortcuts). Entries
    # are "/abs/path" (read-only overlay like the shared Steam libraries;
    # the sandbox's writes land in per-sandbox overlay storage) or
    # "/abs/path:rw" (plain writable bind, for launchers that update
    # themselves in place). Container path = host path, so shortcut paths
    # keep working.
    extra_mounts: list[str] = field(default_factory=list)
    # Mount the shared host Steam libraries plain read/write instead of as
    # overlays: game updates from the sandbox persist to the host library.
    # The sandbox keeps its own manifest copy, so the host Steam sees the new
    # build only after its own (quick, files already current) update pass.
    library_rw: bool = False
    # Name moonlight lists and the backend announces (sunshine_name, i.e.
    # PS_SUNSHINE_NAME / PS_MOONSHINE_NAME). Empty derives
    # `{profile}-{backend}` via runtime.advertised_name, which keeps the
    # backend in the name: the two servers keep separate pairings, so two
    # identically named entries silently connect to the wrong one.
    stream_name: str = ""
    # Non-Steam games written into this sandbox's Steam at session start
    # (core.games.sync); [[sessions.games]] in TOML.
    games: list[GameEntry] = field(default_factory=list)

    def __post_init__(self) -> None:
        self.games = [g if isinstance(g, GameEntry) else GameEntry.from_dict(g)
                      for g in self.games]
        # "ask" is an explicit resolution choice at start; the dynamic
        # override would make that choice meaningless.
        if self.resolution == "ask":
            self.dynamic_resolution = False
        # Same policy as AppConfig.load's unknown keys: a profile written by a
        # newer podstage (or hand-edited) must not crash the app at startup.
        # CLI and GUI validate their own input up front via backends.get().
        if self.backend not in backends.BACKENDS:
            self.backend = backends.DEFAULT

    def validate_games(self) -> None:
        """Raise ``ValueError`` unless the game list can be written as is."""
        ids: set[str] = set()
        desktop: dict[int, str] = {}
        for g in self.games:
            g.validate()
            if g.id in ids:
                raise ValueError(f"game id {g.id!r} used twice in {self.name!r}")
            ids.add(g.id)
            first = desktop.setdefault(g.desktop_appid, g.id)
            if g.desktop_appid and first != g.id:
                raise ValueError(f"game {g.id!r}: desktop shortcut "
                                 f"{g.desktop_appid} taken over twice in "
                                 f"{self.name!r} (also {first!r})")
        auto = [g.id for g in self.games if g.autostart]
        if len(auto) > 1:
            raise ValueError(f"{self.name!r}: only one game may start with the "
                             f"session (set on {', '.join(auto)})")
        # Imported here: core.games imports this module.
        from .core import games
        kept_by: dict[str, str] = {}
        for g in self.games:
            problems = (games.save_problems(g, self.extra_mounts)
                        + games.shared_prefix_problems(g, self.home_dir())
                        + games.own_file_problems(g))
            if problems:
                raise ValueError(problems[0])
            # Each own file is one bind destination; podman refuses a second
            # mount on it and the whole session fails to start.
            mine: set[str] = set()
            for f in filter(None, map(games.own_file_path, g.own_files)):
                if f in mine:
                    raise ValueError(f"game {g.id!r}: own file {f} listed twice")
                mine.add(f)
                first = kept_by.setdefault(f, g.id)
                if first != g.id:
                    raise ValueError(f"game {g.id!r}: own file {f} is also kept "
                                     f"by {first!r}")
            # A proton game's wrapper shares the launcher folder; a launcher
            # of the same name would overwrite it.
            other = self.game(f"{g.id}-wrap")
            if g.kind == "proton" and other and other.kind != "proton":
                raise ValueError(f"game id {other.id!r} clashes with the "
                                 f"wrapper of {g.id!r}")

    def game(self, game_id: str) -> GameEntry | None:
        return next((g for g in self.games if g.id == game_id), None)

    def is_ask(self) -> bool:
        """True for an "ask" profile (resolution chosen at start, not fixed)."""
        return self.resolution == "ask"

    def dimensions(self, override: str | None = None) -> tuple[int, int, int]:
        """Resolve (width, height, refresh).

        An ``override`` (WxH@R) wins; otherwise the profile's resolution is
        used. Raises for an "ask" profile with no override.
        """
        if override:
            return parse_dimensions(override)
        if self.is_ask():
            raise ValueError(
                f"Profile '{self.name}' has no fixed resolution; pass one when starting"
            )
        return parse_dimensions(self.resolution)

    def home_dir(self) -> Path:
        # `home` may be an absolute (or ~) path to reuse an existing sandbox
        # anywhere on disk; a bare name lives under SESSIONS_HOME_ROOT.
        if self.home and ("/" in self.home or self.home.startswith("~")):
            return Path(self.home).expanduser()
        return SESSIONS_HOME_ROOT / (self.home or self.name)


@dataclass
class AppConfig:
    """Top-level podstage configuration."""

    sessions: list[SessionConfig] = field(default_factory=list)
    # UI language: "auto" (follow the system locale / PS_LANG), "en" or "de".
    # Only the management GUI reads this; the CLI/core stay English.
    language: str = "auto"
    # Absolute path where sandbox HOMEs live. "" = the built-in default
    # (`homes/` next to the source in a checkout, else the data dir).
    # Change via set_sessions_home_root().
    sessions_home_root: str = ""
    # Shut the desktop Steam down when a session starts. Off lets a second
    # (different) Steam account run the stream while the desktop Steam keeps
    # running its own.
    close_desktop_steam: bool = True
    # Keep the last preview frame during static scenes (wlr-screencopy only
    # delivers frames while the picture changes). Off hides it after ~45 s.
    preview_keep_last: bool = True
    # Stream the client's mouse AND keyboard into the session
    # (PS_MOUSE_INPUT). Off for controller-only setups (default).
    mouse_keyboard: bool = False
    # Game FPS from the compositor on the Session page (PS_PERF_METRICS).
    # Read-only probe, vendor-neutral; stable since 0.2.2, on by default.
    perf_metrics: bool = True
    # Hold Select/Back this long (ms) to press the Guide button (Steam
    # menu); 0 disables. Both backends read it (sunshine back_button_timeout,
    # moonshine home_button.hold_ms). Needed by clients that cannot send
    # Guide themselves: on a Steam Deck the local Steam consumes the button.
    guide_hold_ms: int = 2000
    # Folders the non-Steam game scan looks through (core.gamescan).
    game_dirs: list[str] = field(default_factory=list)
    # Enabled experimental features (keys from EXPERIMENTAL_FEATURES),
    # toggled on the Setup page, applied at the next session start.
    experimental: dict[str, bool] = field(default_factory=dict)

    def experimental_env(self) -> dict[str, str]:
        """Container env for the enabled experimental features."""
        return {EXPERIMENTAL_FEATURES[key]: "enabled"
                for key, on in self.experimental.items()
                if on and key in EXPERIMENTAL_FEATURES}

    @classmethod
    def load(cls, path: Path = CONFIG_FILE) -> "AppConfig":
        if not path.exists():
            return cls()
        data = tomllib.loads(path.read_text())
        # Ignore unknown keys so a config written by a newer/older podstage
        # (e.g. a since-removed field like `hdr`) still loads instead of
        # crashing the whole app at startup.
        known = {f.name for f in fields(SessionConfig)}
        sessions = [SessionConfig(**{k: v for k, v in s.items() if k in known})
                    for s in data.get("sessions", [])]
        # Unknown experimental keys (older/newer podstage) are dropped too.
        experimental = {k: bool(v)
                        for k, v in data.get("experimental", {}).items()
                        if k in EXPERIMENTAL_FEATURES}
        return cls(sessions=sessions, language=data.get("language", "auto"),
                   sessions_home_root=data.get("sessions_home_root", ""),
                   close_desktop_steam=data.get("close_desktop_steam", True),
                   preview_keep_last=data.get("preview_keep_last", True),
                   # Legacy experimental keys: still honoured when loading older configs.
                   mouse_keyboard=bool(data.get(
                       "mouse_keyboard",
                       data.get("experimental", {}).get("mouse_input", False))),
                   perf_metrics=bool(data.get(
                       "perf_metrics",
                       data.get("experimental", {}).get("perf_metrics", True))),
                   guide_hold_ms=int(data.get("guide_hold_ms", 2000)),
                   game_dirs=[str(d) for d in data.get("game_dirs", [])],
                   experimental=experimental)

    @classmethod
    def load_or_seed(cls, path: Path = CONFIG_FILE) -> "AppConfig":
        """Load the config, seeding one generic bring-up profile on first use
        (the session renders at whatever client connects first)."""
        cfg = cls.load(path)
        if not cfg.sessions:
            cfg = cls(sessions=[
                # No underscore: the name reaches the announced mDNS service
                # name, and one there makes moonlight-qt drop the session
                # without a word (see backends.safe_name). safe_name catches it
                # anyway, but a seed that needs rewriting is a poor default.
                SessionConfig(name="sandbox-steam", resolution="1080p60",
                              sunshine_port_base=47989),
            ])
            cfg.save(path)
        return cfg

    def save(self, path: Path = CONFIG_FILE) -> None:
        # Imported lazily so read-only commands (e.g. `podstage doctor`) still
        # run when only the write dependency is missing — with a clear message
        # instead of a bare ModuleNotFoundError.
        try:
            import tomli_w
        except ModuleNotFoundError as e:
            raise RuntimeError(
                "Saving the config needs the 'tomli-w' package — install "
                "podstage with 'pip install -e .' (or 'pip install tomli-w')."
            ) from e
        path.parent.mkdir(parents=True, exist_ok=True)
        data: dict = {"language": self.language}
        if self.sessions_home_root:
            data["sessions_home_root"] = self.sessions_home_root
        if not self.close_desktop_steam:
            data["close_desktop_steam"] = False
        if not self.preview_keep_last:
            data["preview_keep_last"] = False
        if self.mouse_keyboard:
            data["mouse_keyboard"] = True
        if not self.perf_metrics:
            data["perf_metrics"] = False
        if self.guide_hold_ms != 2000:
            data["guide_hold_ms"] = self.guide_hold_ms
        enabled = {k: True for k, v in self.experimental.items() if v}
        if enabled:
            data["experimental"] = enabled
        if self.game_dirs:
            data["game_dirs"] = list(self.game_dirs)
        data["sessions"] = []
        for s in self.sessions:
            entry = asdict(s)
            entry["games"] = [g.to_dict() for g in s.games]
            if not entry["games"]:
                del entry["games"]
            data["sessions"].append(entry)
        path.write_text(tomli_w.dumps(data))

    def get(self, name: str) -> SessionConfig | None:
        return next((s for s in self.sessions if s.name == name), None)

    def upsert(self, session: SessionConfig) -> None:
        """Add or replace the profile with this name (order preserved)."""
        validate_client_name(session.name)
        for i, s in enumerate(self.sessions):
            if s.name == session.name:
                self.sessions[i] = session
                return
        self.sessions.append(session)

    def remove(self, name: str) -> bool:
        """Drop a profile (the sandbox HOME on disk is NOT touched)."""
        before = len(self.sessions)
        self.sessions = [s for s in self.sessions if s.name != name]
        return len(self.sessions) < before


def pin_sessions_home_root() -> bool:
    """Write a checkout's default sandbox location into config.toml.

    The default differs per install kind: ``homes/`` beside the source in a
    checkout, the data dir for a wheel or the AppImage. Unpinned, switching
    from a checkout to the AppImage shows no sandboxes at all, while their
    logins and saves still sit in the checkout. Writes only for a checkout
    with sandbox profiles and no explicit value; returns whether it wrote.
    """
    if not resources.IS_CHECKOUT or not CONFIG_FILE.exists():
        return False
    cfg = AppConfig.load(CONFIG_FILE)
    if cfg.sessions_home_root or not cfg.sessions:
        return False
    cfg.sessions_home_root = str(SESSIONS_HOME_ROOT)
    cfg.save(CONFIG_FILE)
    return True


def set_sessions_home_root(new_root: Path | str, *, move: bool = True) -> Path:
    """Point the sandbox root at ``new_root``, persist it in config.toml, and
    update the live module value so home_dir() follows suit.

    With ``move`` (default), existing sandboxes are relocated from the old root
    to the new one — a same-filesystem move is an instant rename. Returns the
    resolved new root.

    The caller MUST ensure no session is running first. Raises RuntimeError if
    a same-named sandbox already exists at the target.
    """
    global SESSIONS_HOME_ROOT
    new_root = Path(new_root).expanduser().resolve()
    old_root = SESSIONS_HOME_ROOT.resolve()
    if new_root != old_root and move and old_root.exists() and any(old_root.iterdir()):
        new_root.parent.mkdir(parents=True, exist_ok=True)
        if not new_root.exists():
            shutil.move(str(old_root), str(new_root))
        else:
            for child in old_root.iterdir():
                dest = new_root / child.name
                if dest.exists():
                    raise RuntimeError(f"{dest} already exists — move it aside first")
                shutil.move(str(child), str(dest))
            try:
                old_root.rmdir()
            except OSError:
                pass
    new_root.mkdir(parents=True, exist_ok=True)
    SESSIONS_HOME_ROOT = new_root
    cfg = AppConfig.load(CONFIG_FILE)
    cfg.sessions_home_root = str(new_root)
    cfg.save(CONFIG_FILE)
    return new_root
