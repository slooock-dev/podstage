"""One client profile mapped onto the runtime container.

The podman work lives in :mod:`podstage.core.runtime`; this module binds it to
a :class:`~podstage.config.SessionConfig` and adds the host-side bring-up
steps (see the method docstrings below).

Only one session runs at a time, because games can only run from one Steam
instance. ``runtime.start()`` enforces it.
"""

import dataclasses
import shutil
import subprocess
import time

from .. import config
from . import backends, games, provisioner, runtime, sandbox, savesync, steam, udev
from . import log as _logmod

_log = _logmod.get("session")

# Upper bound for one engine run through podman exec (copies whole save
# folders). Past it the stop goes on; the snapshot taken before every
# mirror covers an interrupted one.
SAVES_EXEC_TIMEOUT = 60


def _steam_shutdown(env: dict | None = None) -> None:
    """Fire ``steam -shutdown`` (returns quickly; the actual shutdown is
    asynchronous: callers poll). Never raises: a hung/failed command just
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
        lines = [f"{h.game.name}: pid {h.pid} uses the shared prefix"
                 if h.via == "prefix" else
                 f"{h.game.name}: pid {h.pid} matches {h.game.host_lock!r}"
                 for h in hits]
        force = "start anyway with --force"
        if any(h.game.saves for h in hits):
            force += ", its saves are then not synced in that session"
        if any(h.game.shared_prefix.strip() for h in hits):
            force += ", it is then left out of the session"
        super().__init__("running on the desktop, a shared prefix or save "
                         "would be used twice: " + "; ".join(lines)
                         + f" (stop it, or {force})")


# Refusal of DesktopSteamError, and the warning while desktop Steam runs
# with the sandbox's account (Session.start, Session.desktop_warnings).
DESKTOP_STEAM_REFUSAL = ("desktop Steam runs with the same account; taken-over "
                         "games would fail on both sides (close it, or --force "
                         "to leave them out)")
# The streamed login has no force path: it writes no shortcuts, so the
# shortcuts of the last session stay and would launch next to desktop Steam.
DESKTOP_STEAM_LOGIN_REFUSAL = ("desktop Steam runs with the same account; "
                               "taken-over games would fail on both sides "
                               "(close it first)")
# close_desktop_steam on and the close failed: refused even when forced,
# the GUI asks nothing with the setting on, so leaving the taken-over games
# out would be silent.
DESKTOP_STEAM_CLOSE_FAILED = ("desktop Steam did not close; taken-over games "
                              "would fail on both sides (close it and start "
                              "again)")
DESKTOP_STEAM_WARNING = ("Desktop Steam is running with the same account. "
                         "Desktop game starts fail until it is restarted "
                         "after the session.")


class DesktopSteamError(RuntimeError):
    """Desktop Steam runs with the sandbox's account while the sandbox has
    taken-over (``shared_prefix``) games."""

    def __init__(self, message: str = DESKTOP_STEAM_REFUSAL) -> None:
        super().__init__(message)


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
        """See :func:`steam.desktop_steam_running`."""
        return steam.desktop_steam_running(self.home)

    def _desktop_same_account(self) -> bool:
        # Running first: the account reads touch the host Steam and the
        # sandbox home, needless while no desktop Steam runs.
        return (steam.desktop_steam_running(self.home)
                and games.same_steam_account(self.home))

    def sandbox_steam_running(self) -> bool:
        """True if the sandbox Steam (the visible login/settings instance)
        is open on the desktop. Steam is single-instance per HOME, so the
        container cannot start while it runs."""
        out = steam.pgrep_steam()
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

    def close_desktop_steam(self, timeout: int = 20) -> bool:
        """Gracefully shut down the desktop Steam, whatever the setting.
        True once it is gone (or none ran)."""
        if not self._host_steam_running():
            return True
        if shutil.which("steam") is None:
            return False
        _log.info("Closing desktop Steam (games can only run from one Steam instance at a time)…")
        _steam_shutdown()
        for _ in range(timeout):
            if not self._host_steam_running():
                return True
            time.sleep(1)
        _log.info("  (desktop Steam still running: close it manually if login conflicts)")
        return False

    def close_host_steam(self, timeout: int = 20) -> None:
        """:meth:`close_desktop_steam`, unless the user disabled it
        (``close_desktop_steam`` off: a second Steam account can stream while
        the desktop Steam keeps running)."""
        if self.app_config().close_desktop_steam:
            self.close_desktop_steam(timeout)

    def desktop_steam_conflict(self, *, close: bool = True) -> bool:
        """True when desktop Steam runs with the sandbox's account and the
        sandbox has taken-over (``shared_prefix``) games: a desktop start of
        one dies and host Steam relaunches it until it restarts, and the
        session's copy fails the same way.

        With ``close_desktop_steam`` on, ``close`` shuts desktop Steam down
        first and the check runs after it; without ``close`` there is no
        conflict, :meth:`start` closes it itself (the GUI asks only when
        the setting is off).
        """
        if not any(games.takes_over(g) for g in self.cfg.games):
            return False
        if self.app_config().close_desktop_steam:
            if not close:
                return False
            self.close_desktop_steam()
        return self._desktop_same_account()

    def desktop_warnings(self) -> list[str]:
        """What runs on the desktop next to the session
        (:func:`games.desktop_conflicts`), one English line each."""
        dc = games.desktop_conflicts(self.cfg)
        lines = [DESKTOP_STEAM_WARNING] if dc.steam_same_account else []
        return lines + [f"{name} runs on the desktop and is available in this "
                        "session. Quit one side now." for name in dc.games]

    def provision_apps(self) -> None:
        """Share games into the sandbox (idempotent).

        Empty ``app_ids`` → share the whole installed library (per-client model);
        otherwise share only the listed apps.
        """
        if not self.cfg.app_ids:
            res = provisioner.ensure_all(self.home)
            _log.info(f"  shared whole library: {len(res.games)} game(s), "
                      f"{res.steam_tools} Steam + {len(res.custom_tools)} custom compat tool(s)")
            return
        for app_id in self.cfg.app_ids:
            r = provisioner.ensure_app(app_id, self.home)
            _log.info(f"  provisioned {app_id} ({r.app.installdir}); "
                      f"{len(r.shared_tools)} Steam compat tool(s) shared")
        custom = provisioner.share_custom_compat_tools(self.home)
        if custom:
            _log.info(f"  shared {len(custom)} custom Proton tool(s)")

    def _resolution_str(self, override: str | None) -> str:
        w, h, r = self.cfg.dimensions(override)  # raises if dynamic w/o override
        return f"{w}x{h}@{r}"

    def _options(self, resolution: str | None = None, *, app: str = "",
                 attach: bool = False, mode: str = "pipeline",
                 locked: frozenset[str] = frozenset(),
                 leave_out: frozenset[str] = frozenset()) -> runtime.RuntimeOptions:
        """The runtime options for this profile. ``locked``: ids whose host
        lock matched at a forced start; ``leave_out``: ids to leave out
        because desktop Steam runs with the same account. Both drop
        ``shared_prefix`` games from the session (games.session_games)."""
        backend = backends.get(self.cfg.backend)
        self.cfg.validate_games()
        kept, left_out = games.session_games(self.cfg, locked, leave_out)
        for msg in left_out:
            _log.info(f"[podstage] {msg}")
        auto = games.autostart_app(self.cfg, kept)
        if app and auto:
            raise ValueError(
                f"a non-Steam game of '{self.cfg.name}' starts with the "
                "session; drop the app id or that game's autostart")
        app = app or auto
        mounts, missing = games.session_mounts(self.cfg, kept)
        for path in missing:
            _log.info(f"[podstage] non-Steam game folder missing, not mounted: {path}")
        save, pending = games.save_binds(
            self.cfg.name, dataclasses.replace(self.cfg, games=kept), locked)
        for msg in pending:
            _log.info(f"[podstage] save sync: {msg}")
        binds = [(str(host), dest) for host, dest in save]
        own, skipped = games.own_binds(self.cfg.name, kept)
        for msg in skipped:
            _log.info(f"[podstage] {msg}")
        binds += [(str(copy), dest) for copy, dest in own]
        link = games.home_link()
        if link is not None:
            # /home/<user>/... spellings resolve in the session only through
            # this root; without it they name nothing and the game fails to
            # find its files, with no error from podman.
            binds.append((str(runtime.ensure_home_root(link)), "/home"))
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
        if save:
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
            games=kept,
            binds=binds,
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

        The gates and both halves around the spawn are
        ``actions.sandboxes.host_login_prepare`` and ``host_login_finish``,
        shared with the desktop app and the web service; the blocking spawn
        is the CLI's own. Raises their refusals (``ActionError``).
        """
        # Imported here: the actions import this module.
        from .actions import sandboxes as _actions
        launch = _actions.prepare_host_login(self)
        _log.info(f"Launching isolated Steam under HOME={self.home} …")
        # Deliberately no timeout: this blocks for the whole visible Steam
        # session (login, settings) until the user closes it.
        rc = subprocess.run(launch["argv"], env=launch["env"], check=False).returncode

        # After first-run login the library dir now exists → provision for next time.
        try:
            _actions.finish_host_login(self)
        except RuntimeError:
            pass
        if self.is_bootstrapped():
            _log.info(f"\nDone. Games provisioned into '{self.cfg.name}'.")
            _log.info(f"Stream with: podstage session start {self.cfg.name}")
        return rc

    def seat_rule_refusal(self) -> str | None:
        """:func:`udev.seat_rule_refusal` for a backend whose client input
        arrives as host evdev devices, else None. Checked before any side
        effect of a start (desktop Steam close, provisioning); runtime.start
        repeats it for the paths that bypass this class."""
        if not backends.get_or_default(self.cfg.backend).seat_rules:
            return None
        return udev.seat_rule_refusal()

    def login(self, resolution: str | None = None) -> runtime.RuntimeStatus:
        """Start the session for a streamed Steam login (first or repeat).

        Unlike ``start`` this skips the bootstrap/login gates: a fresh
        sandbox bootstraps Steam entirely in-container and boots into Big
        Picture's sign-in over the stream (QR code via the Steam Mobile App,
        or the on-screen keyboard). Provisioning is skipped, the sandbox
        library does not exist yet; the next regular ``start`` provisions.
        The visible host login (``setup``) stays available for settings Big
        Picture does not expose.

        Raises :class:`DesktopSteamError` on :meth:`desktop_steam_conflict`,
        with no force path, and RuntimeError on :meth:`seat_rule_refusal`.
        """
        if refusal := self.seat_rule_refusal():
            raise RuntimeError(refusal)
        if self.sandbox_steam_running():
            raise RuntimeError(
                "the sandbox Steam is still open on the desktop; close it "
                "before starting the streamed login"
            )
        if self.desktop_steam_conflict():
            raise DesktopSteamError(DESKTOP_STEAM_LOGIN_REFUSAL)
        self.home.mkdir(parents=True, exist_ok=True)
        locked = frozenset(h.game.id for h in games.host_lock_hits(self.cfg.games))
        opts = self._options(resolution, locked=locked)
        opts.provision = False
        opts.login = True
        (self.home / ".cache/podstage/client-mode").unlink(missing_ok=True)
        self.close_host_steam()
        return runtime.start(opts)  # raises if another session already runs

    def start(self, resolution: str | None = None, *, app: str = "",
              attach: bool = False, mode: str = "pipeline",
              force: bool = False,
              leave_out_taken_over: bool | None = None) -> runtime.RuntimeStatus:
        """Start the runtime container for this profile.

        ``resolution`` (WxH@R) is required for an "ask" profile and overrides
        a fixed one. Raises :class:`HostLockError` while a game's
        ``host_lock`` matches a desktop process or a desktop process uses
        its ``shared_prefix`` (:func:`games.host_lock_hits`), unless
        ``force``; forced, the matching games start without save sync for
        this session (:func:`games.save_binds`), a matching
        ``shared_prefix`` game is left out (:func:`games.session_games`).

        Raises :class:`DesktopSteamError` on :meth:`desktop_steam_conflict`,
        unless ``leave_out_taken_over`` (default: ``force``); then every
        ``shared_prefix`` game is left out. The actions pass it apart from
        ``force``: they force the host lock they checked, and a desktop
        Steam started since their check must refuse, not drop the games.
        With ``close_desktop_steam`` on the conflict means the close failed:
        refused even when forced.
        Desktop Steam with the sandbox's account and nothing taken over
        prints a warning only.

        Raises RuntimeError on :meth:`seat_rule_refusal` before anything
        else, ``force`` or not.
        """
        if refusal := self.seat_rule_refusal():
            raise RuntimeError(refusal)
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
        conflict = self.desktop_steam_conflict()
        if conflict and self.app_config().close_desktop_steam:
            raise DesktopSteamError(DESKTOP_STEAM_CLOSE_FAILED)
        leave = force if leave_out_taken_over is None else leave_out_taken_over
        if conflict and not leave:
            raise DesktopSteamError()
        taken = frozenset(g.id for g in self.cfg.games if games.takes_over(g))
        leave_out = taken if conflict else frozenset()
        # Taken-over games without a conflict: the check above found no
        # Steam with the same account, or desktop Steam was closed.
        if conflict or (not taken and not self.app_config().close_desktop_steam
                        and self._desktop_same_account()):
            _log.info(f"[podstage] {DESKTOP_STEAM_WARNING}")
        # sunshine rejects a client whose certificate sits in more than one
        # paired record, so a sandbox that collected duplicates (any
        # re-pairing before podstage healed them) would refuse every client
        # with a 401 and a locked host in moonlight. Prune before the
        # container starts: sunshine reads the file at startup and owns it
        # afterwards.
        if self.cfg.backend != backends.MOONSHINE.name:
            for name, uuid in sandbox.prune_duplicate_client_certs(self.home):
                _log.info(f"  dropped a duplicate pairing record: {name} ({uuid})")
        opts = self._options(resolution, app=app, attach=attach, mode=mode,
                             locked=locked, leave_out=leave_out)
        # Stale from the previous session until the entrypoint rewrites it.
        (self.home / ".cache/podstage/client-mode").unlink(missing_ok=True)
        self.close_host_steam()
        return runtime.start(opts)  # raises if another session already runs

    def stop(self, *, started: int | None = None) -> bool:
        """Stop the container; first end games still open and push their
        saves, and those of games that ended without their game-end hook
        (:meth:`reconcile_saves` with ``final``). Games whose ``host_lock``
        matches are left alone. ``started``: see :func:`runtime.stop`.

        A sync failure is printed and never blocks the stop.
        """
        st = runtime.status()
        if st.running and st.client and st.client != self.cfg.name:
            raise RuntimeError(
                f"the running session belongs to '{st.client}' — "
                f"stop it with: podstage session stop {st.client}"
            )
        # Before the final reconcile: it ends the open games, which must not
        # happen to a session that replaced the checked one. runtime.stop
        # checks again under the lock.
        if started is not None and (runtime.load_state() or {}).get("started") != started:
            raise runtime.SessionChanged("the session was replaced since it was checked")
        if st.running and any(g.saves for g in self.cfg.games):
            try:
                out = self.reconcile_saves(final=True)
                if out:
                    _log.info(out)
            except Exception as e:  # noqa: BLE001 - the stop must go on
                _log.info(f"[podstage] save sync before stop failed, stopping anyway: {e}")
        return runtime.stop(started=started) if started is not None else runtime.stop()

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
