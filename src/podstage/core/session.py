"""One client profile mapped onto the runtime container.

The podman work lives in :mod:`podstage.core.runtime`; this module binds it to
a :class:`~podstage.config.SessionConfig` and adds the host-side bring-up
steps (see the method docstrings below).

Only one session runs at a time, because games can only run from one Steam
instance. ``runtime.start()`` enforces it.
"""

import shutil
import subprocess
import time

from .. import config
from . import backends, games, provisioner, runtime, sandbox, savesync

# Upper bound for one engine run through podman exec (copies whole save
# folders). Past it the stop goes on; the snapshot taken before every
# mirror covers an interrupted one.
SAVES_EXEC_TIMEOUT = 60


def _pgrep_steam() -> str:
    """Command lines of all running steamwebhelper processes ("" on error)."""
    try:
        return subprocess.run(["pgrep", "-af", "steamwebhelper"],
                              capture_output=True, text=True, check=False,
                              timeout=10).stdout
    except (OSError, subprocess.SubprocessError):
        return ""


def _steam_shutdown(env: dict | None = None) -> None:
    """Fire ``steam -shutdown`` (returns quickly; the actual shutdown is
    asynchronous — callers poll). Never raises: a hung/failed command just
    means the poll loop reports Steam as still running."""
    try:
        subprocess.run(["steam", "-shutdown"], env=env, capture_output=True,
                       check=False, timeout=30)
    except (OSError, subprocess.SubprocessError):
        pass


class HostLockError(RuntimeError):
    """A non-Steam game the session would start runs on the desktop."""

    def __init__(self, hits: list[games.LockHit]):
        self.hits = hits
        lines = [f"{h.game.name}: pid {h.pid} matches {h.game.host_lock!r}"
                 for h in hits]
        force = "start anyway with --force"
        if any(h.game.saves for h in hits):
            force += ", its saves are then not synced in that session"
        super().__init__("running on the desktop, a shared prefix or save "
                         "would be used twice: " + "; ".join(lines)
                         + f" (stop it, or {force})")


class Session:
    def __init__(self, cfg: config.SessionConfig,
                 app_config: config.AppConfig | None = None):
        self.cfg = cfg
        self.home = cfg.home_dir()
        # Injected by GUI/CLI (they hold a loaded config); loaded lazily else.
        self._app_config = app_config

    def app_config(self) -> config.AppConfig:
        if self._app_config is None:
            self._app_config = config.AppConfig.load()
        return self._app_config

    # -- helpers ---------------------------------------------------------

    def is_bootstrapped(self) -> bool:
        return provisioner.stream_steamapps(self.home).exists()

    def _host_steam_running(self) -> bool:
        """True if a Steam is running under a HOME other than this session's.

        The container's own Steam shows up in a host pgrep too, with
        ``/home/player/...`` paths (the in-container HOME) — that one is
        neither the desktop nor the sandbox Steam, so it never counts.
        """
        out = _pgrep_steam()
        return any(str(self.home) not in ln and "/home/player/" not in ln
                   for ln in out.splitlines() if ln.strip())

    def sandbox_steam_running(self) -> bool:
        """True if the sandbox Steam (the visible login/settings instance)
        is open on the desktop. Steam is single-instance per HOME, so the
        container cannot start while it runs."""
        out = _pgrep_steam()
        return any(str(self.home) in ln for ln in out.splitlines() if ln.strip())

    def close_sandbox_steam(self, timeout: int = 30) -> bool:
        """Gracefully shut down the sandbox Steam on the desktop. Returns
        True once it is gone (shutdown can take a while after games ran)."""
        if not self.sandbox_steam_running():
            return True
        if shutil.which("steam") is None:
            return False
        _steam_shutdown(env=sandbox.steam_env(self.home))
        for _ in range(timeout):
            if not self.sandbox_steam_running():
                return True
            time.sleep(1)
        return False

    def close_host_steam(self, timeout: int = 20) -> None:
        """Gracefully shut down the desktop Steam, unless the user disabled it
        (``close_desktop_steam`` off → a second Steam account can stream while
        the desktop Steam keeps running)."""
        if not self.app_config().close_desktop_steam:
            return
        if shutil.which("steam") is None or not self._host_steam_running():
            return
        print("Closing desktop Steam (games can only run from one Steam instance at a time)…")
        _steam_shutdown()
        for _ in range(timeout):
            if not self._host_steam_running():
                return
            time.sleep(1)
        print("  (desktop Steam still running — close it manually if login conflicts)")

    def provision_apps(self) -> None:
        """Share games into the sandbox (idempotent).

        Empty ``app_ids`` → share the whole installed library (per-client model);
        otherwise share only the listed apps.
        """
        if not self.cfg.app_ids:
            res = provisioner.ensure_all(self.home)
            print(f"  shared whole library: {len(res.games)} game(s), "
                  f"{res.steam_tools} Steam + {len(res.custom_tools)} custom compat tool(s)")
            return
        for app_id in self.cfg.app_ids:
            r = provisioner.ensure_app(app_id, self.home)
            print(f"  provisioned {app_id} ({r.app.installdir}); "
                  f"{len(r.shared_tools)} Steam compat tool(s) shared")
        custom = provisioner.share_custom_compat_tools(self.home)
        if custom:
            print(f"  shared {len(custom)} custom Proton tool(s)")

    def _resolution_str(self, override: str | None) -> str:
        w, h, r = self.cfg.dimensions(override)  # raises if dynamic w/o override
        return f"{w}x{h}@{r}"

    def _options(self, resolution: str | None = None, *, app: str = "",
                 attach: bool = False, mode: str = "pipeline",
                 locked: frozenset[str] = frozenset()) -> runtime.RuntimeOptions:
        backend = backends.get(self.cfg.backend)
        self.cfg.validate_games()
        auto = games.autostart_app(self.cfg)
        if app and auto:
            raise ValueError(
                f"a non-Steam game of '{self.cfg.name}' starts with the "
                "session; drop the app id or that game's autostart")
        app = app or auto
        mounts, missing = games.session_mounts(self.cfg)
        for path in missing:
            print(f"[podstage] non-Steam game folder missing, not mounted: {path}")
        binds, pending = games.save_binds(self.cfg.name, self.cfg, locked)
        for msg in pending:
            print(f"[podstage] save sync: {msg}")
        if backend.name != backends.SUNSHINE.name and mode != "pipeline":
            raise RuntimeError(
                f"the {backend.label} backend only supports mode=pipeline "
                f"(got {mode!r}). desktop/steam/probe are sunshine-only")
        env: dict[str, str] = {}
        # Both backends run a preview loop into the same file, each capturing
        # the way its compositor allows (see containers/moonshine/entrypoint.sh).
        if self.cfg.preview_interval_s <= 0:
            env["PS_THUMBNAIL"] = "disabled"
        else:
            env["PS_THUMBNAIL_INTERVAL"] = str(self.cfg.preview_interval_s)
        # Both render at the connecting client's mode, each in its own way:
        # sunshine waits for the first client and locks that mode, moonshine
        # sizes the nested gamescope per session from MOONSHINE_CLIENT_*.
        env["PS_DYNAMIC_RES"] = ("enabled" if self.cfg.dynamic_resolution
                                 else "disabled")
        # Hold Select/Back to press Guide (Steam menu): both backends read
        # it, each through its own config key (see runtime._COMMON_ENV).
        env["PS_GUIDE_HOLD_MS"] = str(self.app_config().guide_hold_ms)
        # PlayStation pads are kernel HID devices (libvirtualhid → /dev/uhid),
        # not uinput ones: pinning ds4/ds5 needs the host /dev in the container
        # or sunshine silently creates no pad at all.
        pinned_pad = self.cfg.sunshine_extra.get("gamepad", "")
        if pinned_pad in ("ds4", "ds5"):
            env["PS_NEEDS_UHID"] = "enabled"
        # Settings that only exist on the labwc + sunshine pipeline. Setting
        # them for moonshine would be dead env, and silently pretending they
        # apply is worse than the honest gap (see containers/moonshine/).
        if backend.name == backends.SUNSHINE.name:
            if self.cfg.sunshine_extra:
                env["PS_SUNSHINE_EXTRA"] = runtime.sunshine_extra_env(self.cfg.sunshine_extra)
            if self.app_config().mouse_keyboard:
                env["PS_MOUSE_INPUT"] = "enabled"
        else:
            # The advertised name comes from runtime.container_env for both
            # backends (Backend.advertised_name), so it is not set here.
            # Only forwarded when set, so an untouched profile keeps
            # moonshine's own defaults rather than ours.
            env["PS_MOONSHINE_TIMEOUT"] = str(
                max(1, self.cfg.moonshine_disconnect_grace_min) * 60)
            if self.cfg.moonshine_fec_percent >= 0:
                env["PS_MOONSHINE_FEC"] = str(self.cfg.moonshine_fec_percent)
            if self.cfg.moonshine_keyboard_layout:
                env["PS_MOONSHINE_KB_LAYOUT"] = self.cfg.moonshine_keyboard_layout
                if self.cfg.moonshine_keyboard_variant:
                    env["PS_MOONSHINE_KB_VARIANT"] = self.cfg.moonshine_keyboard_variant
        experimental = self.app_config().experimental_env()
        if pinned_pad:
            # The profile's pad pin and the gamepad_ds5 switch both end up as a
            # `gamepad` line in sunshine.conf, and only one of them is read.
            # The explicit pin is the more specific choice, so it wins.
            experimental.pop("PS_GAMEPAD_DS5", None)
        if backend.name != backends.SUNSHINE.name:
            # gamepad_ds5 configures SUNSHINE's emulated pad; moonshine's
            # inputtino has its own gamepad model and ignores the flag.
            experimental.pop("PS_GAMEPAD_DS5", None)
            # The mirror covers only evdev under /dev/input; inputtino's uhid
            # pads reach Steam via hidraw, a bounce would be a silent no-op.
            experimental.pop("PS_GAMEPAD_RECONNECT", None)
        env.update(experimental)
        if self.app_config().perf_metrics:
            env["PS_PERF_METRICS"] = "enabled"
        if binds:
            env["PS_SAVES_VAULT"] = str(config.SAVES_ROOT / self.cfg.name)
        return runtime.RuntimeOptions(
            home_dir=self.home,
            resolution=self._resolution_str(resolution),
            mode=mode,
            app=app,
            attach=attach,
            backend=backend.name,
            stream_port=self.cfg.sunshine_port_base,
            client=self.cfg.name,
            app_ids=self.cfg.app_ids,
            env=env,
            extra_mounts=mounts,
            games=list(self.cfg.games),
            binds=[(str(host), dest) for host, dest in binds],
            library_rw=self.cfg.library_rw,
            stream_name=self.cfg.stream_name,
        )

    # -- lifecycle -------------------------------------------------------

    def setup(self) -> int:
        """Launch the isolated Steam visibly for first-time login (blocks).

        Steam's desktop UI (not Big Picture), so the first-time login and
        setting each game's Proton compatibility tool are easy with keyboard
        and mouse. Also the way to edit sandbox Steam settings later. This
        runs on the HOST with an isolated HOME and isolated XDG dirs (see
        :func:`sandbox.steam_env`), not in the container: the container's
        ``desktop`` mode is a debug path and nothing here uses it.
        """
        if runtime.is_running():
            raise RuntimeError(
                "a streaming session is running; stop it before opening the "
                "sandbox Steam (Steam is single-instance per HOME)")
        self.home.mkdir(parents=True, exist_ok=True)
        dropped = sandbox.drop_foreign_steam_links(self.home)
        if dropped:
            print(f"Repaired {len(dropped)} sandbox Steam link(s) pointing "
                  f"outside {self.home}")
        self.close_host_steam()
        env = sandbox.steam_env(self.home)

        if self.is_bootstrapped():
            # Already logged in once: make games appear now so Proton can be set.
            print("Provisioning configured apps into the isolated library…")
            try:
                self.provision_apps()
            except RuntimeError as e:
                print(f"  (skipped) {e}")
            print("In Steam: right-click each game → Properties → Compatibility →")
            print("force a Proton version. Close Steam when done.")
        else:
            print("First run: Steam bootstraps its runtime and asks you to log in.")
            print("Just log in and close Steam — games get provisioned automatically.")

        print(f"Launching isolated Steam under HOME={self.home} …")
        # Deliberately no timeout: this blocks for the whole visible Steam
        # session (login, settings) until the user closes it.
        rc = subprocess.run(["steam"], env=env, check=False).returncode

        # After first-run login the library dir now exists → provision for next time.
        if self.is_bootstrapped():
            try:
                self.provision_apps()
            except RuntimeError:
                pass
            print(f"\nDone. Games provisioned into '{self.cfg.name}'.")
            print(f"Stream with: podstage session start {self.cfg.name}")
        return rc

    def login(self, resolution: str | None = None) -> runtime.RuntimeStatus:
        """Start the session for a streamed Steam login (first or repeat).

        Unlike ``start`` this skips the bootstrap/login gates: a fresh
        sandbox bootstraps Steam entirely in-container and boots into Big
        Picture's sign-in over the stream (QR code via the Steam Mobile App,
        or the on-screen keyboard). Provisioning is skipped, the sandbox
        library does not exist yet; the next regular ``start`` provisions.
        The visible host login (``setup``) stays available for settings Big
        Picture does not expose.
        """
        if self.sandbox_steam_running():
            raise RuntimeError(
                "the sandbox Steam is still open on the desktop; close it "
                "before starting the streamed login"
            )
        self.home.mkdir(parents=True, exist_ok=True)
        locked = frozenset(h.game.id for h in games.host_lock_hits(self.cfg.games))
        opts = self._options(resolution, locked=locked)
        opts.provision = False
        (self.home / ".cache/podstage/client-mode").unlink(missing_ok=True)
        self.close_host_steam()
        return runtime.start(opts)  # raises if another session already runs

    def start(self, resolution: str | None = None, *, app: str = "",
              attach: bool = False, mode: str = "pipeline",
              force: bool = False) -> runtime.RuntimeStatus:
        """Start the runtime container for this profile.

        ``resolution`` (WxH@R) is required for an "ask" profile and overrides
        a fixed one. Raises :class:`HostLockError` while a game's
        ``host_lock`` matches a desktop process, unless ``force``; forced,
        the matching games start without save sync for this session
        (:func:`games.save_binds`).
        """
        hits = games.host_lock_hits(self.cfg.games)
        if hits and not force:
            raise HostLockError(hits)
        locked = frozenset(h.game.id for h in hits)
        if not self.is_bootstrapped():
            raise RuntimeError(
                f"Session '{self.cfg.name}' not set up — run 'podstage sandbox setup {self.cfg.name}' first"
            )
        if not sandbox.steam_logged_in(self.home):
            raise RuntimeError(
                f"Session '{self.cfg.name}' has no Steam login yet: run "
                f"'podstage sandbox setup {self.cfg.name}' (or the GUI's Steam "
                f"login) and log in first"
            )
        if self.sandbox_steam_running():
            raise RuntimeError(
                "the sandbox Steam is still open on the desktop; close it "
                "before starting the stream"
            )
        # sunshine rejects a client whose certificate sits in more than one
        # paired record, so a sandbox that collected duplicates (any
        # re-pairing before podstage healed them) would refuse every client
        # with a 401 and a locked host in moonlight. Prune before the
        # container starts: sunshine reads the file at startup and owns it
        # afterwards.
        if self.cfg.backend != backends.MOONSHINE.name:
            for name, uuid in sandbox.prune_duplicate_client_certs(self.home):
                print(f"  dropped a duplicate pairing record: {name} ({uuid})")
        opts = self._options(resolution, app=app, attach=attach, mode=mode,
                             locked=locked)
        # Stale from the previous session until the entrypoint rewrites it.
        (self.home / ".cache/podstage/client-mode").unlink(missing_ok=True)
        self.close_host_steam()
        return runtime.start(opts)  # raises if another session already runs

    def stop(self) -> bool:
        """Stop the container; first end games still open and push their
        saves, and those of games that ended without their game-end hook
        (:meth:`reconcile_saves` with ``final``). Games whose ``host_lock``
        matches are left alone.

        A sync failure is printed and never blocks the stop.
        """
        st = runtime.status()
        if st.running and st.client and st.client != self.cfg.name:
            raise RuntimeError(
                f"the running session belongs to '{st.client}' — "
                f"stop it with: podstage session stop {st.client}"
            )
        if st.running and any(g.saves for g in self.cfg.games):
            try:
                out = self.reconcile_saves(final=True)
                if out:
                    print(out)
            except Exception as e:  # noqa: BLE001 - the stop must go on
                print(f"[podstage] save sync before stop failed, stopping anyway: {e}")
        return runtime.stop()

    # -- save sync (core.savesync, run in the container) -------------------

    def _engine(self, *args: str) -> str:
        rc, out = runtime.exec_in(["python3", games.ENGINE_PATH, *args],
                                  timeout=SAVES_EXEC_TIMEOUT)
        if rc != 0:
            raise RuntimeError(f"save sync: {out or f'exit {rc}'}")
        return out

    def reconcile_saves(self, only: str = "", final: bool = False) -> str:
        """Run the engine's reconcile in the running session: apply pending
        resolutions, push the saves of games whose game-end hook did not run.

        Through ``podman exec``: the host save folders are mounted only in
        the container. Games whose ``host_lock`` matches on the host are
        skipped (podstage never writes a host save folder while the host
        game runs); ``only`` limits the run to one game id. ``final`` (stop):
        the engine terminates games still open, then posts their saves.
        """
        root = config.SAVES_ROOT / self.cfg.name
        skip = {h.game.id for h in games.host_lock_hits(self.cfg.games)}
        if only:
            try:
                skip |= {d.name for d in root.iterdir() if d.is_dir()} - {only}
            except OSError:
                pass
        args = ["reconcile", str(root)]
        if final:
            args.append("--final")
        if skip:
            args += ["--skip", ",".join(sorted(skip))]
        return self._engine(*args)

    def save_command(self, game_id: str, action: str, arg: str = "") -> str:
        """``resolve`` (arg host or sandbox), ``restore`` (arg a snapshot
        name) or ``sync`` for one game's saves; returns the engine output.

        Raises RuntimeError when refused: a ``host_lock`` matches on the
        host, the game runs in the session, or the session is stopped
        (``resolve`` is then recorded and applies at the next session
        start). A running session first reconciles the game, so a stale
        running marker of a game that ended is cleared before the check.
        """
        g = self.cfg.game(game_id)
        if g is None:
            raise RuntimeError(f"no game '{game_id}' in '{self.cfg.name}'")
        vault = config.saves_vault(self.cfg.name, g.id)
        if action == "resolve":
            if arg not in ("host", "sandbox"):
                raise ValueError(f"keep must be 'host' or 'sandbox', not {arg!r}")
            if savesync.status(vault)["status"] != "conflict":
                raise RuntimeError(f"{g.name}: no open save conflict")
        elif action == "restore":
            if not arg or not (vault / "snapshots" / arg).is_dir():
                raise RuntimeError(f"{g.name}: no snapshot {arg!r}")
        elif action != "sync":
            raise ValueError(f"unknown save sync action {action!r}")
        for hit in games.host_lock_hits([g]):
            raise RuntimeError(f"{g.name} runs on the desktop (pid {hit.pid}); "
                               "quit it first")
        if self.status() != "running":
            if action == "resolve":
                savesync.request(vault, arg)
                return (f"{g.name}: keeping {arg}, applies at the next "
                        "session start.")
            raise RuntimeError("the session is not running; start the session first")
        out = self.reconcile_saves(only=g.id)
        running = savesync.status(vault)["running"]
        if running and running.get("failed_at"):
            raise RuntimeError(f"{g.name}: the sync after the game ended failed "
                               f"({running.get('error')}); see {vault / 'log.txt'}")
        if running:
            raise RuntimeError(f"{g.name} runs in the session; quit it first")
        if action == "sync":
            return out
        return "\n".join(x for x in (out, self._engine(action, str(vault), arg)) if x)

    def status(self) -> str:
        st = runtime.status()
        if not st.running:
            return "stopped"
        # One container serves one client: report "running" only for the
        # owning profile. An unknown owner (started outside podstage's CLI)
        # is reported everywhere — honest, and better than hiding it.
        if st.client in (None, "", self.cfg.name):
            return "running"
        return "stopped"
