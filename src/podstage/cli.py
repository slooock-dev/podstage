"""podstage command-line interface.

Everything the desktop app does is reachable here too: ``doctor`` validates
the machine, ``setup``/``uninstall`` cover the one-time host steps,
``runtime`` builds and drives the container directly (by HOME dir),
``sandbox`` manages the profiles, ``session`` starts, stops and pairs them,
``game`` the non-Steam games, ``serve`` runs the web service and ``web``
manages its unit and devices, plus ``provision``, ``experimental``,
``config`` and ``desktop`` for the smaller knobs. Only the first Steam login
on the desktop (``sandbox setup``) opens a window; the rest runs headless.
"""

import argparse
import os
import sys
import time
from pathlib import Path

from . import __version__, cli_games, config
from .config import AppConfig
from .core import (
    backends,
    desktop,
    doctor,
    locks,
    log,
    provisioner,
    runtime,
)
from .core.actions import (
    ActionError,
    Blocked,
    FieldErrors,
    StartRequest,
    play,
    sandboxes,
    setup,
)
from .core.session import Session

# ANSI colours; disabled when stdout is not a TTY.
_COLOR = sys.stdout.isatty()


def _c(text: str, code: str) -> str:
    return f"\033[{code}m{text}\033[0m" if _COLOR else text


_STATUS_COLOR = {
    doctor.Status.OK: "32",     # green
    doctor.Status.WARN: "33",   # yellow
    doctor.Status.FAIL: "31",   # red
    doctor.Status.INFO: "90",   # grey: neither good nor bad
}
_STATUS_GLYPH = {
    doctor.Status.OK: "✔",    # ✔
    doctor.Status.WARN: "▲",  # ▲
    doctor.Status.FAIL: "✖",  # ✖
    doctor.Status.INFO: "○",  # ○
}


def _render_checks(checks: list[dict], title: str) -> None:
    """``checks`` as :func:`setup.doctor` gives them."""
    width = max(len(c["name"]) for c in checks)
    print(_c(title, "1"))
    for c in checks:
        status = doctor.Status(c["status"])
        glyph = _c(_STATUS_GLYPH[status], _STATUS_COLOR[status])
        label = _c(status.value.ljust(4), _STATUS_COLOR[status])
        print(f"  {glyph} {label} {c['name'].ljust(width)}  {c['detail']}")


def cmd_doctor(_args: argparse.Namespace) -> int:
    checks = [c for group in setup.doctor() for c in group["checks"]]
    _render_checks(checks, "podstage doctor")

    fails = [c for c in checks if c["status"] == doctor.Status.FAIL.value]
    warns = [c for c in checks if c["status"] == doctor.Status.WARN.value]
    print()
    if fails:
        print(_c(f"{len(fails)} blocking issue(s); streaming will not work until fixed.", "31"))
        print("Guided fixes: podstage setup")
        return 1
    if warns:
        print(_c(f"Ready with {len(warns)} warning(s) to verify during bring-up.", "33"))
        print("Guided fixes: podstage setup")
        return 0
    print(_c("All checks passed.", "32"))
    return 0


def _print_web_default(web: dict) -> None:
    """The web service part of ``setup``: a new install's unit was created,
    an existing one is named as undecided and left alone."""
    from .web import service
    if "error" in web:
        print(f"Web service not set up: {web['error']}", file=sys.stderr)
        print()
        return
    decision = web["decision"]
    if decision == "ask":
        print("Web service not decided: podstage web enable | podstage web disable")
        print()
    elif decision == "enabled":
        print(f"Web service enabled ({service.UNIT_NAME}).")
        print()
    elif decision == "updated":
        print(f"Web service unit now starts this install ({service.UNIT_NAME}).")
        print()


def _setup_fix_all() -> int:
    res = setup.fix_all(None)
    for name in res["done"]:
        print(_c(f"fixed: {name}", "32"))
    for name, err in res["failed"].items():
        print(_c(f"failed: {name}: {err}", "31"))
    for name, why in res["skipped"].items():
        print(f"skipped: {name} ({why})")
    if res["root_shells"]:
        print(_c("Run this as your user to finish (root steps: "
                 + ", ".join(res["root_names"]) + "):", "1"))
        print(f"  {setup.root_line(res['root_shells'])}")
        print("Then verify with: podstage doctor")
    elif not (res["done"] or res["failed"] or res["skipped"]):
        print(_c("Nothing to fix.", "32"))
    return 1 if res["failed"] else 0


def cmd_setup(args: argparse.Namespace) -> int:
    """Guided setup: run the checks, stage the host udev rules (the one
    root-gated piece of podstage), and print ready-made commands for
    everything sudo-gated. Nothing is executed with elevated rights:
    copy/paste and review. ``--fix-all`` runs the user-level fixes and
    prints the root ones as one ``sudo`` line."""
    if getattr(args, "fix_all", False):
        return _setup_fix_all()
    plan = setup.setup_plan()
    _print_web_default(plan["web"])
    _render_checks(plan["checks"], "podstage setup: preflight")
    print()

    staged = plan["staged"]
    print("Host udev rules (review them, then install):")
    print(f"  seat rule (static):     {staged['static']}")
    print(f"  owner rule (generated): {staged['owner']}")
    print(f"  modules-load (cuse):    {staged['modules']}")
    print()
    if desktop.autostart_mode() == "off":
        print("Start at login: podstage desktop autostart tray")
        print()

    # ufw keeps its rule list root-only, so these are the fixes podstage cannot
    # verify later. ``--applied`` is the user telling us they ran them.
    ufw_checks = plan["ufw_checks"]
    if getattr(args, "applied", False) and ufw_checks:
        for name in ufw_checks:
            setup.mark_applied(name)
        print(_c("Recorded as applied: " + ", ".join(ufw_checks) + ".", "32"))
        print()
        return 0

    fixes = plan["commands"]
    if not fixes:
        print(_c("Everything is set up; nothing to do.", "32"))
        return 0
    print(_c("Run these commands to finish setup:", "1"))
    for f in fixes:
        print(f"  {f}")
    print()
    print("Then verify with: podstage doctor")
    if ufw_checks:
        print("ufw keeps its rule list root-only: after running them, "
              "`podstage setup --applied` records them so the doctor stops "
              "asking for root.")
    return 0


def _load_or_seed_config() -> AppConfig:
    return AppConfig.load_or_seed()


def _resolve_session(name: str) -> Session | None:
    cfg = _load_or_seed_config()
    sc = cfg.get(name)
    if sc is None:
        print(f"No sandbox '{name}'. Known: "
              f"{', '.join(s.name for s in cfg.sessions)}", file=sys.stderr)
        return None
    return Session(sc, app_config=cfg)


def cmd_sandbox_list(_args: argparse.Namespace) -> int:
    cfg = _load_or_seed_config()
    for sc in cfg.sessions:
        if sc.dynamic_resolution:
            res = "client (auto)"
        elif sc.is_ask():
            res = "pick at startup"
        else:
            res = "{}x{}@{}".format(*sc.dimensions())
        state = Session(sc).status()
        library = "whole library" if not sc.app_ids else ",".join(map(str, sc.app_ids))
        print(f"  {sc.name:10} {state:8} {res:16}  {library}  "
              f"port={sc.sunshine_port_base}  backend={sc.backend}")
    return 0


def cmd_sandbox_add(args: argparse.Namespace) -> int:
    """Create a client profile headlessly (CLI counterpart of the Sandboxes
    page dialog). The checks are ``sandboxes.save_sandbox``'s."""
    before = _load_or_seed_config()
    try:
        app_ids = [int(a) for a in args.apps.split(",") if a.strip()] if args.apps else []
    except ValueError:
        print(f"invalid --apps value {args.apps!r}; expected comma-separated "
              "Steam AppIDs", file=sys.stderr)
        return 1
    data = {"name": args.name, "resolution": args.resolution,
            "dynamic_resolution": not args.fixed_resolution, "backend": args.backend,
            "app_ids": app_ids, "extra_mounts": args.mount or [],
            "library_rw": args.library_rw}
    if args.port is not None:
        data["sunshine_port_base"] = args.port
    try:
        port = sandboxes.save_sandbox(data)["sunshine_port_base"]
    except FieldErrors as e:
        for field_name, msg in e.fields.items():
            print(f"{field_name}: {msg}", file=sys.stderr)
        return 1
    if args.resolution == "ask":
        res_note = "chosen at start (dynamic resolution off)"
    elif args.fixed_resolution:
        res_note = args.resolution
    else:
        res_note = f"client-driven, fallback {args.resolution}"
    print(f"Sandbox '{args.name}' created (resolution={res_note}, port={port}, "
          f"backend={args.backend}).")
    if sandboxes.port_base_retired(before, port):
        print(f"Warning: a removed sandbox used port {port}; Moonlight may still know "
              "its host there. If pairing fails, delete that host in Moonlight.",
              file=sys.stderr)
    spec = backends.get(args.backend)
    if spec.vulkan_video:
        print(f"  {spec.label} encodes with Vulkan Video (NVIDIA RTX, AMD "
              "RDNA2+ or Intel Arc); check with: podstage doctor")
        if not runtime.image_exists(spec.image):
            print(f"  Build its image once: podstage runtime build --backend {spec.name}")
    print(f"Next: podstage sandbox login {args.name}   (streamed first Steam login)")
    return 0


def cmd_sandbox_remove(args: argparse.Namespace) -> int:
    """Remove a profile, with ``--data`` its sandbox HOME too. The guards are
    ``sandboxes.delete_sandbox``'s; asked once before the confirmation so a
    refused removal does not ask first."""
    if _load_or_seed_config().get(args.name) is None:
        print(f"No sandbox '{args.name}'.", file=sys.stderr)
        return 1
    try:
        sandboxes.check_delete(args.name, bool(args.data))
    except FieldErrors as e:
        print("; ".join(e.fields.values()), file=sys.stderr)
        return 1
    except ActionError as e:
        print(e.detail or e.code, file=sys.stderr)
        return 1
    if args.data and not args.yes:
        answer = input(f"Delete the sandbox HOME of '{args.name}' "
                       f"(Steam login, saves, overlays)? Type the name to confirm: ")
        if answer.strip() != args.name:
            print("aborted")
            return 1
    try:
        sandboxes.delete_sandbox(args.name, bool(args.data))
    except FieldErrors as e:
        print("; ".join(e.fields.values()), file=sys.stderr)
        return 1
    except ActionError as e:
        # delete_failed keeps the profile; its detail names the directory.
        print(e.detail or e.code, file=sys.stderr)
        return 1
    print(f"Sandbox '{args.name}' removed" + (" (including data)." if args.data else
                                              " (sandbox HOME kept)."))
    return 0


def cmd_sandbox_clear_overlay(args: argparse.Namespace) -> int:
    if _load_or_seed_config().get(args.name) is None:
        print(f"No sandbox '{args.name}'.", file=sys.stderr)
        return 1
    try:
        sandboxes.clear_overlay(args.name)
    except ActionError as e:
        print(e.detail or e.code, file=sys.stderr)
        return 1
    except RuntimeError as e:
        print(e, file=sys.stderr)
        return 1
    print(f"Overlay writes of '{args.name}' cleared; Steam re-applies game "
          f"updates on the next session.")
    return 0


def cmd_sandbox_setup(args: argparse.Namespace) -> int:
    s = _resolve_session(args.name)
    if s is None:
        return 1
    try:
        return s.setup()
    except Blocked as e:
        print(f"setup failed: {e.blockers[0].detail}", file=sys.stderr)
        return 1
    except ActionError as e:
        print(f"setup failed: {e.detail or e.code}", file=sys.stderr)
        return 1


def cmd_session_start(args: argparse.Namespace) -> int:
    s = _resolve_session(args.name)
    if s is None:
        return 1
    # --force answers both overridable gates a CLI start meets: the host
    # lock and the desktop Steam with the sandbox's account (left out).
    req = StartRequest(args.name, resolution=args.resolution, force=args.force,
                       leave_out_taken_over=args.force, app=args.app or "",
                       attach=args.attach, mode=args.mode)
    try:
        play.start(req, s.app_config())
    except Blocked as e:
        print(f"start failed: {e.blockers[0].detail}", file=sys.stderr)
        return 1
    except (RuntimeError, ValueError) as e:
        print(f"start failed: {e}", file=sys.stderr)
        return 1
    if not args.attach:
        print(f"Session '{args.name}' started (container podstage-runtime).")
        for line in _pair_hints(args.name, s.app_config()):
            print(line)
        print("  Logs: journalctl -f CONTAINER_NAME=podstage-runtime")
    return 0


def _pair_hints(name: str, cfg: AppConfig) -> list[str]:
    """How to pair with this profile's backend. Only sunshine has a web UI."""
    info = play.connect_info(name, cfg)
    # The name carries the backend, so a profile's two backends are two hosts
    # in the client with two pairings; say which one to pick.
    lines = [f"  Moonlight lists it as: {info['name']}"]
    if info["web_port"] is not None:
        lines.append(f"  Pair once at https://localhost:{info['web_port']}  (sunshine web UI)")
        lines.append(f"  or: podstage session pair {name} <PIN>  (PIN shown by Moonlight)")
    else:
        lines.append(f"  Pair once: podstage session pair {name} <PIN>  "
                     "(PIN shown by Moonlight)")
    return lines


def cmd_sandbox_login(args: argparse.Namespace) -> int:
    """Streamed Steam login: boot the sandbox into Big Picture's sign-in
    over the stream (QR code or on-screen keyboard), no window on the host.
    Works for a completely fresh sandbox (Steam bootstraps in-container)."""
    s = _resolve_session(args.name)
    if s is None:
        return 1
    try:
        play.login(StartRequest(args.name, resolution=args.resolution),
                   s.app_config())
    except Blocked as e:
        print(f"login start failed: {e.blockers[0].detail}", file=sys.stderr)
        return 1
    except (RuntimeError, ValueError) as e:
        print(f"login start failed: {e}", file=sys.stderr)
        return 1
    print(f"Login session for '{args.name}' started (container podstage-runtime).")
    print("  Connect with Moonlight; Big Picture shows the Steam sign-in")
    print("  (QR code via the Steam Mobile App, or the on-screen keyboard).")
    for line in _pair_hints(args.name, s.app_config()):
        print(line)
    print(f"  Afterwards: podstage session stop {args.name}  (the next regular "
          "start provisions the library)")
    return 0


def cmd_session_pair(args: argparse.Namespace) -> int:
    """Complete a Moonlight pairing, verified against the sandbox pairing
    state on both backends (see the pair_verified helpers). moonshine records
    no client names, so --device is sunshine-only there."""
    s = _resolve_session(args.name)
    if s is None:
        return 1
    device = args.device or args.name
    try:
        ok = play.pair(args.name, args.pin, name=device, cfg=s.app_config())
    except FieldErrors as e:
        print(f"pair failed: {e}", file=sys.stderr)
        return 1
    except ActionError as e:
        print(f"pair failed: {e} (is the session running?)", file=sys.stderr)
        return 1
    if not ok:
        print("PIN submitted, but no new pairing appeared; wrong/expired PIN, "
              "or a stale pairing attempt swallowed it (the server answers the "
              "oldest one). Restart pairing in Moonlight and retry; if it "
              "keeps failing, restart the session.", file=sys.stderr)
        return 1
    if s.cfg.backend == backends.MOONSHINE.name:
        print(f"Paired with session '{args.name}'.")
    else:
        print(f"Paired '{device}' with session '{args.name}'.")
    return 0


def cmd_session_stop(args: argparse.Namespace) -> int:
    s = _resolve_session(args.name)
    if s is None:
        return 1
    try:
        stopped = play.stop(args.name, s.app_config())
    except RuntimeError as e:   # ActionError and Blocked carry the sentence
        print(f"stop failed: {e}", file=sys.stderr)
        return 1
    print(f"Session '{args.name}' {'stopped' if stopped else 'was not running'}.")
    return 0


def cmd_session_gamepad_reconnect(args: argparse.Namespace) -> int:
    """Fake an unplug/replug of the streamed gamepads (gamepad_reconnect
    experimental feature). Acts on the one running container, so no profile
    name is needed."""
    try:
        runtime.gamepad_reconnect(args.hold_ms)
    except RuntimeError as e:
        print(str(e), file=sys.stderr)
        return 1
    print("Gamepads disconnected and reconnected.")
    return 0


def cmd_session_status(args: argparse.Namespace) -> int:
    s = _resolve_session(args.name)
    if s is None:
        return 1
    state = s.status()
    print(state)
    if state == "running":
        for line in s.desktop_warnings():
            print(line)
    return 0


def cmd_experimental(args: argparse.Namespace) -> int:
    """List or toggle the experimental features (config.EXPERIMENTAL_FEATURES).
    Same store as the GUI's Setup card; changes apply at the next session
    start."""
    cfg = _load_or_seed_config()
    if args.action in ("enable", "disable"):
        try:
            setup.update_settings({"experimental": {args.feature: args.action == "enable"}})
        except FieldErrors:
            print(f"unknown feature {args.feature!r}, known: "
                  f"{', '.join(config.EXPERIMENTAL_FEATURES)}", file=sys.stderr)
            return 1
        print(f"{args.feature} {args.action}d (applies at the next session start)")
        return 0
    enabled = setup.settings(cfg)["experimental"]
    for key, env_var in config.EXPERIMENTAL_FEATURES.items():
        state = "enabled " if enabled[key] else "disabled"
        print(f"  {key:20} {state}  ({env_var})")
    return 0


def cmd_config(args: argparse.Namespace) -> int:
    """Get or set app settings headlessly. Same store as the GUI's Setup
    page; applies at the next session start."""
    attr = args.key.replace("-", "_")  # mouse-keyboard | perf-metrics
    cfg = _load_or_seed_config()
    if args.value is None:
        print("on" if setup.settings(cfg)[attr] else "off")
        return 0
    setup.update_settings({attr: args.value == "on"})
    print(f"{args.key} {args.value} (applies at the next session start)")
    return 0


def cmd_desktop(args: argparse.Namespace) -> int:
    """Install or remove the two user-level .desktop integrations headlessly
    (same files as the GUI's Desktop integration card): the application-menu
    entry and the login autostart (``autostart tray``: tray only, no window).
    Bare ``desktop`` prints both states."""

    ops = {
        "menu": (desktop.menu_is_installed, desktop.menu_install,
                 desktop.menu_remove, desktop.MENU_FILE),
        "autostart": (desktop.autostart_is_enabled, desktop.autostart_enable,
                      desktop.autostart_disable, desktop.AUTOSTART_FILE),
    }
    if args.target == "refresh":
        done = desktop.refresh_entries()
        for path in done:
            print(f"rewrote {path}")
        if not done:
            print("entries already start this install")
        return 0
    if args.target == "status":
        for name, (is_on, _e, _d, path) in ops.items():
            state = "off"
            if is_on():
                state = "on (tray)" if (name == "autostart"
                                        and desktop.autostart_mode() == "tray") else "on"
            print(f"  {name:10} {state:3}  ({path})")
        return 0
    is_on, enable, disable, path = ops[args.target]
    if args.value == "tray" and args.target != "autostart":
        print("desktop: 'tray' applies to autostart only", file=sys.stderr)
        return 2
    if args.value is None:
        mode = desktop.autostart_mode() if args.target == "autostart" else ""
        print("on" if mode == "window" else mode or ("on" if is_on() else "off"))
        return 0
    try:
        if args.value == "tray":
            desktop.autostart_enable(tray=True)
        else:
            enable() if args.value == "on" else disable()
    except (OSError, RuntimeError) as e:
        print(f"{args.target} {args.value} failed: {e}", file=sys.stderr)
        return 1
    print(f"{args.target} {args.value} ({path})")
    return 0


def cmd_serve(args: argparse.Namespace) -> int:
    from .web import server
    return server.serve(args.bind, args.port)


def cmd_web_enable(_args: argparse.Namespace) -> int:
    from .web import service
    try:
        service.enable()
    except config.ConfigInvalid:
        raise
    except (OSError, RuntimeError) as exc:
        print(f"podstage web enable: {exc}", file=sys.stderr)
        return 1
    print(f"Web service enabled ({service.UNIT_NAME}).")
    for url in service.base_urls(AppConfig.load(config.CONFIG_FILE).web):
        print(f"  {url}")
    print("Add a device: podstage web invite")
    return 0


def cmd_web_disable(_args: argparse.Namespace) -> int:
    from .web import service
    try:
        service.disable()
    except config.ConfigInvalid:
        raise
    except (OSError, RuntimeError) as exc:
        print(f"podstage web disable: {exc}", file=sys.stderr)
        return 1
    print("Web service disabled.")
    return 0


def cmd_web_status(_args: argparse.Namespace) -> int:
    from .web import service
    st = service.status()
    decided = {True: "on", False: "off", None: "not decided"}[st["enabled"]]
    unit = ("running" if st["active"] else "stopped") if st["unit"] else "none"
    print(f"Web service: {decided}")
    print(f"  unit:   {service.UNIT_NAME} ({unit})")
    print(f"  listen: {st['bind']} port {st['port']}")
    if st["url"]:
        print(f"  url:    {st['url']}")
    return 0


def cmd_web_invite(_args: argparse.Namespace) -> int:
    """One URL per address, from ``[web]``: the settings the unit's
    ``serve`` reads at start."""
    from .web import auth, service
    web = AppConfig.load(config.CONFIG_FILE).web
    try:
        inv = auth.create_invite()
    except locks.LockBusy as exc:
        print(f"podstage web invite: {exc}", file=sys.stderr)
        return 1
    print(f"Invite code: {inv['code']} (valid {auth.INVITE_TTL // 60} minutes, single use)")
    print("Open on the new device:")
    for url in service.base_urls(web):
        print(f"  {url}/i/{inv['code']}")
    return 0


def cmd_web_devices(_args: argparse.Namespace) -> int:
    from .web import auth
    try:
        devices = auth.devices()
    except auth.AuthError as exc:
        print(f"podstage web devices: {exc}", file=sys.stderr)
        return 1
    if not devices:
        print("No devices signed in.")
    for d in devices:
        created = time.strftime("%Y-%m-%d %H:%M", time.localtime(d["created"]))
        print(f"  {d['id']}  {created}  {d['name']}")
    return 0


def cmd_web_revoke(args: argparse.Namespace) -> int:
    from .web import auth
    try:
        found = auth.revoke(args.device)
    except (locks.LockBusy, auth.AuthError) as exc:
        print(f"podstage web revoke: {exc}", file=sys.stderr)
        return 1
    if not found:
        print(f"No device with the id or name {args.device!r}.", file=sys.stderr)
        return 1
    print(f"Revoked {args.device}.")
    return 0


def cmd_web_requests(_args: argparse.Namespace) -> int:
    from .web import auth
    pending = auth.pending_requests()
    if not pending:
        print("No device is asking for access.")
    for r in pending:
        created = time.strftime("%Y-%m-%d %H:%M", time.localtime(r["created"]))
        print(f"  {r['id']}  {created}  {r['address']}  check {r['check']}  {r['name']}")
    if pending:
        print("Compare the check number with the device, then: podstage web allow <id>")
    return 0


def _access_requests_on() -> bool:
    try:
        return AppConfig.load(config.CONFIG_FILE).web.access_requests
    except config.ConfigInvalid:
        return False


def _web_answer(args: argparse.Namespace, verb: str) -> int:
    from .web import auth
    if verb == "allow" and not _access_requests_on():
        print("podstage web allow: [web] access_requests is off; "
              "no request is allowed.", file=sys.stderr)
        return 1
    answer = auth.allow_request if verb == "allow" else auth.deny_request
    try:
        found = answer(args.id)
    except locks.LockBusy as exc:
        print(f"podstage web {verb}: {exc}", file=sys.stderr)
        return 1
    if not found:
        print(f"No pending request with the id {args.id!r}.", file=sys.stderr)
        return 1
    print(f"{'Allowed' if verb == 'allow' else 'Denied'} {args.id}.")
    return 0


def cmd_web_allow(args: argparse.Namespace) -> int:
    return _web_answer(args, "allow")


def cmd_web_deny(args: argparse.Namespace) -> int:
    return _web_answer(args, "deny")


def cmd_web_fetch_client(_args: argparse.Namespace) -> int:
    """The only command that downloads the client package; nothing else in
    podstage requests the release."""
    import http.client

    from .web import clientpkg
    print(f"Downloading {clientpkg.asset_name(__version__)} from the GitHub release...")
    try:
        pkg = clientpkg.fetch()
    except (OSError, RuntimeError, http.client.HTTPException) as exc:
        print(f"podstage web fetch-client: {exc}", file=sys.stderr)
        return 1
    print(f"Client package {pkg.version} verified: {pkg.path}")
    print(f"  {pkg.size} bytes, sha256 {pkg.sha256}")
    return 0


def cmd_runtime_start(args: argparse.Namespace) -> int:
    """Profile-less container start (what run.sh wraps): takes a HOME dir
    directly instead of resolving a configured session profile."""
    opts = runtime.RuntimeOptions(
        home_dir=Path(args.home).expanduser(),
        resolution=args.resolution,
        mode=args.mode,
        app=args.app or "",
        attach=args.attach,
        backend=args.backend,
        image=os.environ.get("PS_IMAGE", ""),
        stream_port=int(os.environ.get("PS_SUNSHINE_PORT", runtime.DEFAULT_STREAM_PORT)),
        provision=not args.no_provision,
        client=args.client or "",
    )
    try:
        runtime.start(opts)
    except KeyboardInterrupt:
        print("\ninterrupted")
        return 130
    except RuntimeError as e:
        print(f"start failed: {e}", file=sys.stderr)
        return 1
    if not args.attach:
        print(f"Container {runtime.CONTAINER_NAME} started.")
        print("  Logs: journalctl -f CONTAINER_NAME=podstage-runtime")
    return 0


def cmd_runtime_build(args: argparse.Namespace) -> int:
    """Build a backend's image with the source-hash label doctor checks."""
    try:
        print(setup.build_image(args.backend, quiet=False))
    except ActionError as e:
        print(f"build failed: {e.detail}", file=sys.stderr)
        return 1
    return 0


def cmd_runtime_prune_images(_args: argparse.Namespace) -> int:
    """Remove images left over from earlier builds of the runtime images."""
    try:
        pruned = setup.prune_images()
    except ActionError as e:
        print(e.detail, file=sys.stderr)
        return 1
    count, freed = pruned["count"], pruned["freed"]
    if not count:
        print("No superseded podstage images.")
        return 0
    print(f"Removed {count} superseded podstage image(s), {freed / 1e9:.1f} GB.")
    return 0


def cmd_runtime_stop(_args: argparse.Namespace) -> int:
    try:
        print("stopped" if runtime.stop() else "was not running")
    except RuntimeError as e:
        print(f"stop failed: {e}", file=sys.stderr)
        return 1
    return 0


def cmd_runtime_status(_args: argparse.Namespace) -> int:
    st = runtime.status()
    owner = f"  client={st.client}" if st.client else ""
    print(f"{'running' if st.running else 'stopped'}  ({st.detail}){owner}")
    return 0


def cmd_provision(args: argparse.Namespace) -> int:
    s = _resolve_session(args.session)
    if s is None:
        return 1
    try:
        res = provisioner.ensure_app(args.app_id, s.home)
    except RuntimeError as e:
        print(f"provision failed: {e}", file=sys.stderr)
        return 1
    print(f"Provisioned {args.app_id} ({res.app.installdir}) into '{args.session}'.")
    print(f"  shared game files:   {res.app.common_path}")
    print(f"  separate prefix:     {res.compatdata}")
    print(f"  shared compat tools: {len(res.shared_tools)}")
    return 0


def cmd_uninstall(args: argparse.Namespace) -> int:
    """Detection-based teardown: list what podstage set up, remove it on
    confirmation. Shared artifacts (mDNS, CDI) stay unless --all."""
    arts = setup.uninstall_inventory()
    print("podstage uninstall: detected artifacts")
    for a in arts:
        mark = _c("•", "33") if a["present"] else "–"
        note = ""
        if a["shared"] and a["present"]:
            note = "  [shared, kept]" if not args.all else "  [shared, removing (--all)]"
        detail = f"  {a['detail']}" if a["present"] and a["detail"] else ""
        print(f"  {mark} {a['label']:22}{detail}{note}")

    if args.dry_run:
        steps = setup.uninstall_steps(args.all, arts)
        if steps:
            print("\nRoot steps that would run:")
            for s in steps:
                print(f"  sudo {s}")
        print("\nDry run: nothing removed.")
        return 0

    if not args.yes:
        prompt = "Remove the artifacts above"
        if not args.keep_sandboxes and any(a["key"] == "sandboxes" and a["present"] for a in arts):
            prompt += " INCLUDING all sandboxes (Steam logins, saves)"
        if input(f"{prompt}? Type 'yes': ").strip().lower() != "yes":
            print("Aborted.")
            return 1

    done = setup.uninstall(not args.keep_sandboxes, args.all)
    for r in done["results"]:
        print(f"  {r['label']}: {r['outcome']}")
    steps = done["commands"]
    if steps:
        print("\nRoot steps (run these to finish):")
        for s in steps:
            print(f"  sudo {s}")

    # Root-side pieces are pending the sudo lines above.
    if done["leftovers"]:
        print("\nStill present: " + ", ".join(done["leftovers"]))
        return 1
    print(_c("\nUser-level removal complete." if steps else "\npodstage removed; no residues found.", "32"))
    return 0


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(prog="podstage",
                                description=(__doc__ or "").splitlines()[0])
    p.add_argument("-V", "--version", action="version", version=f"podstage {__version__}")
    sub = p.add_subparsers(dest="command", required=True)

    d = sub.add_parser("doctor", help="validate that all streaming dependencies are usable")
    d.set_defaults(func=cmd_doctor)

    st = sub.add_parser("setup", help="guided setup: stage the udev rules + print the sudo commands")
    st.add_argument("--applied", action="store_true",
                    help="record the printed ufw fixes as already applied")
    st.add_argument("--fix-all", action="store_true",
                    help="run the user-level fixes, print the root ones as one sudo line")
    st.set_defaults(func=cmd_setup)

    un = sub.add_parser("uninstall", help="remove everything podstage set up (rules, image, data)")
    un.add_argument("--dry-run", action="store_true", help="only show what would be removed")
    un.add_argument("--keep-sandboxes", action="store_true",
                    help="keep the sandbox HOMEs (Steam logins, saves); save "
                         "sync snapshots go with the runtime data")
    un.add_argument("--all", action="store_true",
                    help="also remove shared artifacts (mDNS firewall service, NVIDIA CDI spec)")
    un.add_argument("--yes", action="store_true", help="skip the confirmation prompt")
    un.set_defaults(func=cmd_uninstall)

    rt = sub.add_parser("runtime", help="manage the runtime container directly (by HOME dir)")
    rt_sub = rt.add_subparsers(dest="action", required=True)
    rs = rt_sub.add_parser("start", help="start the runtime container for a sandbox HOME")
    rs.add_argument("--home", required=True, help="host dir holding the isolated Steam HOME")
    rs.add_argument("--resolution", default="1280x800@60", metavar="WxH@R")
    rs.add_argument("--mode", default="pipeline",
                    choices=["pipeline", "desktop", "steam", "probe", "shell"])
    rs.add_argument("--app", metavar="APPID", help="Steam AppID — boot straight into the game")
    rs.add_argument("--attach", action="store_true", help="stay attached in the foreground")
    rs.add_argument("--no-provision", action="store_true",
                    help="skip game/library provisioning (HOME not bootstrapped yet)")
    rs.add_argument("--client", help="profile name to record as the session owner")
    rs.add_argument("--backend", default=backends.DEFAULT, choices=backends.names(),
                    help=f"streaming backend (default: {backends.DEFAULT})")
    rs.set_defaults(func=cmd_runtime_start)
    rb = rt_sub.add_parser(
        "build", help="(re)build a backend's image from its containers/ dir")
    rb.add_argument("--backend", default=backends.DEFAULT, choices=backends.names(),
                    help=f"which image to build (default: {backends.DEFAULT})")
    rb.set_defaults(func=cmd_runtime_build)
    rt_sub.add_parser(
        "prune-images",
        help="remove images left over from earlier builds"
    ).set_defaults(func=cmd_runtime_prune_images)
    rt_sub.add_parser("stop", help="stop the runtime container").set_defaults(func=cmd_runtime_stop)
    rt_sub.add_parser("status", help="show runtime container status").set_defaults(func=cmd_runtime_status)

    ex = sub.add_parser("experimental",
                        help="list or toggle experimental features (Setup-card equivalent)")
    ex.add_argument("action", nargs="?", default="list",
                    choices=["list", "enable", "disable"])
    ex.add_argument("feature", nargs="?",
                    help="feature key, e.g. hdr (see 'list')")
    ex.set_defaults(func=cmd_experimental)

    cf = sub.add_parser("config",
                        help="get/set app settings (Setup-page equivalent)")
    cf.add_argument("key", choices=["mouse-keyboard", "perf-metrics"])
    cf.add_argument("value", nargs="?", choices=["on", "off"],
                    help="omit to print the current state")
    cf.set_defaults(func=cmd_config)

    dt = sub.add_parser("desktop",
                        help="application-menu entry and login autostart for the GUI")
    dt.add_argument("target", nargs="?", default="status",
                    choices=["status", "menu", "autostart", "refresh"])
    dt.add_argument("value", nargs="?", choices=["on", "off", "tray"],
                    help="omit to print the current state; tray (autostart "
                         "only) starts the GUI without a window; refresh "
                         "points existing entries at this install")
    dt.set_defaults(func=cmd_desktop)

    sv = sub.add_parser("serve", help="run the LAN web service in the foreground")
    sv.add_argument("--bind", choices=["lan", "127.0.0.1"],
                    help="listen on every interface or loopback only (default: [web] bind)")
    sv.add_argument("--port", type=int, help="TCP port (default: [web] port, 47800)")
    sv.set_defaults(func=cmd_serve)

    wb = sub.add_parser("web", help="the web service: user unit and signed-in devices")
    wb_sub = wb.add_subparsers(dest="action", required=True)
    wb_sub.add_parser("enable", help="install and start the user unit (no root)") \
        .set_defaults(func=cmd_web_enable)
    wb_sub.add_parser("disable", help="stop and remove the user unit") \
        .set_defaults(func=cmd_web_disable)
    wb_sub.add_parser("status", help="show whether the web service is on and where") \
        .set_defaults(func=cmd_web_status)
    wb_sub.add_parser("invite", help="create a one-time code for a new device") \
        .set_defaults(func=cmd_web_invite)
    wb_sub.add_parser("devices", help="list signed-in devices") \
        .set_defaults(func=cmd_web_devices)
    wr = wb_sub.add_parser("revoke", help="sign a device out for good")
    wr.add_argument("device", help="id or name from 'podstage web devices'")
    wr.set_defaults(func=cmd_web_revoke)
    wb_sub.add_parser("requests", help="list devices asking for access without a code") \
        .set_defaults(func=cmd_web_requests)
    wa = wb_sub.add_parser("allow", help="let a device that asks for access in")
    wa.add_argument("id", help="id from 'podstage web requests'")
    wa.set_defaults(func=cmd_web_allow)
    wd = wb_sub.add_parser("deny", help="turn a device that asks for access away")
    wd.add_argument("id", help="id from 'podstage web requests'")
    wd.set_defaults(func=cmd_web_deny)
    wb_sub.add_parser("fetch-client",
                      help="download this version's AppImage for clients (Linux, Steam Deck; needs internet)") \
        .set_defaults(func=cmd_web_fetch_client)

    prov = sub.add_parser("provision", help="make a Steam app available in a streaming session")
    prov.add_argument("app_id", type=int)
    prov.add_argument("session")
    prov.set_defaults(func=cmd_provision)

    sbx = sub.add_parser("sandbox", help="manage sandboxes (isolated Steam profiles)")
    sbx_sub = sbx.add_subparsers(dest="action", required=True)
    sbx_sub.add_parser("list").set_defaults(func=cmd_sandbox_list)
    sandbox_handlers = {
        "add": cmd_sandbox_add,
        "remove": cmd_sandbox_remove,
        "setup": cmd_sandbox_setup,
        "login": cmd_sandbox_login,
        "clear-overlay": cmd_sandbox_clear_overlay,
    }
    for action, handler in sandbox_handlers.items():
        sp = sbx_sub.add_parser(action)
        sp.add_argument("name")
        if action == "login":
            sp.add_argument("--resolution", metavar="WxH@R",
                            help="resolution (required for a 'pick at startup' profile)")
        if action == "add":
            sp.add_argument("--resolution", default="1080p60", metavar="PRESET|WxH@R|ask",
                            help="pre-connect canvas + fallback size (default: 1080p60)")
            sp.add_argument("--port", type=int,
                            help="Moonlight base port (default: first free block)")
            sp.add_argument("--backend", default=backends.DEFAULT,
                            choices=backends.names(),
                            help="streaming backend (default: "
                                 f"{backends.DEFAULT}; moonshine needs a GPU "
                                 "with Vulkan video encode)")
            sp.add_argument("--apps", metavar="ID[,ID…]",
                            help="share only these Steam AppIDs (default: whole library)")
            sp.add_argument("--fixed-resolution", action="store_true",
                            help="always render at the profile resolution instead "
                                 "of the first client's")
            sp.add_argument("--mount", action="append", metavar="PATH[:rw]",
                            help="mount an extra host dir into the session "
                                 "(non-Steam games/launchers; default read-only "
                                 "overlay, ':rw' for a writable bind); repeatable")
            sp.add_argument("--library-rw", action="store_true",
                            help="mount the shared Steam libraries read/write "
                                 "instead of as overlays (game updates persist "
                                 "to the host)")
        if action == "remove":
            sp.add_argument("--data", action="store_true",
                            help="also delete the sandbox HOME (Steam login, saves) and overlays")
            sp.add_argument("--yes", action="store_true",
                            help="skip the confirmation prompt (with --data)")
        sp.set_defaults(func=handler)

    sess = sub.add_parser("session", help="manage the running streaming session")
    sess_sub = sess.add_subparsers(dest="action", required=True)
    session_handlers = {
        "start": cmd_session_start,
        "stop": cmd_session_stop,
        "status": cmd_session_status,
        "pair": cmd_session_pair,
    }
    for action, handler in session_handlers.items():
        sp = sess_sub.add_parser(action)
        sp.add_argument("name")
        if action == "start":
            sp.add_argument("--resolution", metavar="WxH@R",
                            help="resolution (required for a 'pick at startup' profile)")
            sp.add_argument("--app", metavar="APPID",
                            help="Steam AppID — boot straight into the game")
            sp.add_argument("--attach", action="store_true",
                            help="stay attached in the foreground instead of detaching")
            sp.add_argument("--force", action="store_true",
                            help="start although a non-Steam game runs on the "
                                 "desktop or desktop Steam runs with the same "
                                 "account (a matching game runs without save "
                                 "sync, taken-over games are left out; still "
                                 "refused when close_desktop_steam is on and "
                                 "the close fails, and on sunshine when the "
                                 "installed udev seat rule is outdated)")
            sp.add_argument("--mode", default="pipeline",
                            choices=["pipeline", "desktop", "steam", "probe", "shell"],
                            help="container mode (default: pipeline)")
        if action == "pair":
            sp.add_argument("pin", help="4-digit PIN shown by Moonlight")
            sp.add_argument("--device",
                            help="client name recorded by sunshine (default: profile name)")
        sp.set_defaults(func=handler)
    gr = sess_sub.add_parser(
        "gamepad-reconnect",
        help="briefly disconnect and reconnect the streamed gamepads "
             "(sunshine only; needs the gamepad_reconnect experimental "
             "feature)")
    gr.add_argument("--hold-ms", type=int, default=3000,
                    help="how long the pads stay disconnected (default: 3000)")
    gr.set_defaults(func=cmd_session_gamepad_reconnect)

    cli_games.add_parser(sub)
    return p


def main(argv: list[str] | None = None) -> int:
    log.attach_stdout()
    args = build_parser().parse_args(argv)
    try:
        config.pin_sessions_home_root()
    except (OSError, RuntimeError) as exc:
        print(f"[podstage] sandbox location not pinned: {exc}", file=sys.stderr)
    try:
        return args.func(args)
    except config.ConfigInvalid as exc:
        print(f"{config.CONFIG_FILE}: {exc}; fix or move the file, podstage "
              "does not overwrite it", file=sys.stderr)
        return 1
    except locks.LockBusy as exc:
        # A config write or session step while another podstage process
        # (the desktop app, the web service) holds the lock.
        print(f"podstage: {exc}; try again in a moment", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
