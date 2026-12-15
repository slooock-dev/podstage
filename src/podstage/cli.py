"""podstage command-line interface.

Everything the GUI does is reachable here too: ``doctor`` validates the
machine, ``setup``/``uninstall`` cover the one-time host steps, ``runtime``
builds and drives the container directly (by HOME dir), ``session`` manages
the client profiles (add/setup/start/stop/pair/remove), plus ``provision``,
``experimental``, ``config`` and ``desktop`` for the smaller knobs. Only the
first Steam login opens a window; the rest runs headless.
"""

import argparse
import os
import sys
from pathlib import Path

from . import __version__, cli_games, config
from .config import AppConfig, SessionConfig
from .core import backends, doctor, moonshine_api, provisioner, runtime, sunshine_api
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


def _render_checks(results: list[doctor.CheckResult], title: str) -> None:
    width = max(len(r.name) for r in results)
    print(_c(title, "1"))
    for r in results:
        glyph = _c(_STATUS_GLYPH[r.status], _STATUS_COLOR[r.status])
        label = _c(r.status.value.ljust(4), _STATUS_COLOR[r.status])
        print(f"  {glyph} {label} {r.name.ljust(width)}  {r.detail}")


def cmd_doctor(_args: argparse.Namespace) -> int:
    results = doctor.run_all()
    _render_checks(results, "podstage doctor")

    fails = [r for r in results if r.status is doctor.Status.FAIL]
    warns = [r for r in results if r.status is doctor.Status.WARN]
    print()
    if fails:
        print(_c(f"{len(fails)} blocking issue(s) — streaming will not work until fixed.", "31"))
        print("Guided fixes: podstage setup")
        return 1
    if warns:
        print(_c(f"Ready with {len(warns)} warning(s) to verify during bring-up.", "33"))
        print("Guided fixes: podstage setup")
        return 0
    print(_c("All checks passed.", "32"))
    return 0


def cmd_setup(args: argparse.Namespace) -> int:
    """Guided setup: run the checks, stage the host udev rules (the one
    root-gated piece of podstage), and print ready-made commands for
    everything sudo-gated. Nothing is executed with elevated rights —
    copy/paste and review."""
    from .core import udev

    results = doctor.run_all()
    _render_checks(results, "podstage setup — preflight")
    print()

    staged = udev.stage()
    print("Host udev rules (review them, then install):")
    print(f"  seat rule (static):     {staged['static']}")
    print(f"  owner rule (generated): {staged['owner']}")
    print(f"  modules-load (cuse):    {staged['modules']}")
    print()

    fixes: list[str] = []
    udev_needed = False
    for r in results:
        if r.status is doctor.Status.OK or not r.fix:
            continue
        if r.fix == doctor.UDEV_FIX:
            udev_needed = True  # replaced by the staged install commands below
            continue
        fixes.append(r.fix)
    if udev_needed:
        fixes = udev.install_commands(staged) + fixes

    # ufw keeps its rule list root-only, so these are the fixes podstage cannot
    # verify later. ``--applied`` is the user telling us they ran them.
    ufw_fixes = [r for r in results
                 if r.status is not doctor.Status.OK and r.fix
                 and r.fix.startswith("sudo ufw")]
    if getattr(args, "applied", False) and ufw_fixes:
        for r in ufw_fixes:
            doctor.record_ufw_fix(r.name)
        print(_c("Recorded as applied: "
                 + ", ".join(r.name for r in ufw_fixes) + ".", "32"))
        print()
        return 0

    if not fixes:
        print(_c("Everything is set up — nothing to do.", "32"))
        return 0
    print(_c("Run these commands to finish setup:", "1"))
    for f in fixes:
        print(f"  {f}")
    print()
    print("Then verify with: podstage doctor")
    if ufw_fixes:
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
    page dialog)."""
    cfg = _load_or_seed_config()
    try:
        config.validate_client_name(args.name)
        if args.resolution != "ask":
            config.parse_dimensions(args.resolution)  # raises on garbage
        backends.get(args.backend)  # raises on an unknown backend
    except ValueError as e:
        print(e, file=sys.stderr)
        return 1
    if cfg.get(args.name) is not None:
        print(f"sandbox '{args.name}' already exists", file=sys.stderr)
        return 1
    used = {s.sunshine_port_base for s in cfg.sessions}
    port = args.port
    if port is None:
        port = 47989
        while port in used:  # each instance needs its own port block
            port += 1000
    elif port in used:
        print(f"port {port} is already used by another profile", file=sys.stderr)
        return 1
    try:
        app_ids = [int(a) for a in args.apps.split(",") if a.strip()] if args.apps else []
    except ValueError:
        print(f"invalid --apps value {args.apps!r}; expected comma-separated "
              "Steam AppIDs", file=sys.stderr)
        return 1
    mounts = args.mount or []
    try:
        for m in mounts:
            config.parse_extra_mount(m)  # raises on relative paths/garbage
    except ValueError as e:
        print(e, file=sys.stderr)
        return 1
    cfg.upsert(SessionConfig(name=args.name, resolution=args.resolution,
                             dynamic_resolution=not args.fixed_resolution,
                             backend=args.backend,
                             sunshine_port_base=port, app_ids=app_ids,
                             extra_mounts=mounts,
                             library_rw=args.library_rw))
    cfg.save()
    if args.resolution == "ask":
        res_note = "chosen at start (dynamic resolution off)"
    elif args.fixed_resolution:
        res_note = args.resolution
    else:
        res_note = f"client-driven, fallback {args.resolution}"
    print(f"Sandbox '{args.name}' created (resolution={res_note}, port={port}, "
          f"backend={args.backend}).")
    spec = backends.get(args.backend)
    if spec.vulkan_video:
        print(f"  {spec.label} encodes with Vulkan Video (NVIDIA RTX, AMD "
              "RDNA2+ or Intel Arc); check with: podstage doctor")
        print(f"  Build its image once: podstage runtime build --backend {spec.name}")
    print(f"Next: podstage sandbox login {args.name}   (streamed first Steam login)")
    return 0


def cmd_sandbox_remove(args: argparse.Namespace) -> int:
    from .core import sandbox

    cfg = _load_or_seed_config()
    sc = cfg.get(args.name)
    if sc is None:
        print(f"No sandbox '{args.name}'.", file=sys.stderr)
        return 1
    st = runtime.status()
    # Also block on a running container without profile attribution (started
    # via run.sh / runtime start without --client): it may mount this HOME.
    if st.running and st.client in (None, "", args.name):
        print(f"a session is running (client: {st.client or 'unknown'}); "
              "stop it first", file=sys.stderr)
        return 1
    if args.data:
        if not args.yes:
            answer = input(f"Delete the sandbox HOME of '{args.name}' "
                           f"(Steam login, saves, overlays)? Type the name to confirm: ")
            if answer.strip() != args.name:
                print("aborted")
                return 1
        try:
            sandbox.delete(sc.home_dir())
        except (RuntimeError, ValueError) as e:
            print(f"data deletion failed: {e}", file=sys.stderr)
            return 1
    cfg.remove(args.name)
    cfg.save()
    print(f"Sandbox '{args.name}' removed" + (" (including data)." if args.data else
                                              " (sandbox HOME kept)."))
    return 0


def cmd_sandbox_clear_overlay(args: argparse.Namespace) -> int:
    from .core import sandbox

    cfg = _load_or_seed_config()
    sc = cfg.get(args.name)
    if sc is None:
        print(f"No sandbox '{args.name}'.", file=sys.stderr)
        return 1
    st = runtime.status()
    # Also block on a running container without profile attribution (started
    # via run.sh / runtime start without --client): it may mount this HOME.
    if st.running and st.client in (None, "", args.name):
        print(f"a session is running (client: {st.client or 'unknown'}); "
              "stop it first", file=sys.stderr)
        return 1
    try:
        sandbox.clear_overlays(sc.home_dir())
    except RuntimeError as e:
        print(e, file=sys.stderr)
        return 1
    print(f"Overlay writes of '{args.name}' cleared; Steam re-applies game "
          f"updates on the next session.")
    return 0


def cmd_sandbox_setup(args: argparse.Namespace) -> int:
    s = _resolve_session(args.name)
    return s.setup() if s else 1


def cmd_session_start(args: argparse.Namespace) -> int:
    s = _resolve_session(args.name)
    if s is None:
        return 1
    try:
        s.start(resolution=args.resolution, app=args.app or "",
                attach=args.attach, mode=args.mode, force=args.force)
    except (RuntimeError, ValueError) as e:
        print(f"start failed: {e}", file=sys.stderr)
        return 1
    if not args.attach:
        print(f"Session '{args.name}' started (container podstage-runtime).")
        for line in _pair_hints(s.cfg):
            print(line)
        print("  Logs: journalctl -f CONTAINER_NAME=podstage-runtime")
    return 0


def _pair_hints(sc: SessionConfig) -> list[str]:
    """How to pair with this profile's backend. Only sunshine has a web UI."""
    spec = backends.get_or_default(sc.backend)
    web = spec.web_port(sc.sunshine_port_base)
    # The name carries the backend, so a profile's two backends are two hosts
    # in the client with two pairings; say which one to pick.
    lines = [f"  moonlight lists it as: {spec.advertised_name(sc.name)}"]
    if web is not None:
        lines.append(f"  Pair once at https://localhost:{web}  (sunshine web UI)")
        lines.append(f"  or: podstage session pair {sc.name} <PIN>  (PIN shown by moonlight)")
    else:
        lines.append(f"  Pair once: podstage session pair {sc.name} <PIN>  "
                     "(PIN shown by moonlight)")
    return lines


def cmd_sandbox_login(args: argparse.Namespace) -> int:
    """Streamed Steam login: boot the sandbox into Big Picture's sign-in
    over the stream (QR code or on-screen keyboard), no window on the host.
    Works for a completely fresh sandbox (Steam bootstraps in-container)."""
    s = _resolve_session(args.name)
    if s is None:
        return 1
    try:
        s.login(resolution=args.resolution)
    except (RuntimeError, ValueError) as e:
        print(f"login start failed: {e}", file=sys.stderr)
        return 1
    print(f"Login session for '{args.name}' started (container podstage-runtime).")
    print("  Connect with moonlight; Big Picture shows the Steam sign-in")
    print("  (QR code via the Steam Mobile App, or the on-screen keyboard).")
    for line in _pair_hints(s.cfg):
        print(line)
    print(f"  Afterwards: podstage session stop {args.name}  (the next regular "
          "start provisions the library)")
    return 0


def cmd_session_pair(args: argparse.Namespace) -> int:
    """Complete a moonlight pairing, verified against the sandbox pairing
    state on both backends (see the pair_verified helpers). moonshine records
    no client names, so --device is sunshine-only there."""
    s = _resolve_session(args.name)
    if s is None:
        return 1
    device = args.device or args.name
    base = s.cfg.sunshine_port_base
    moonshine = s.cfg.backend == backends.MOONSHINE.name
    try:
        if moonshine:
            ok = moonshine_api.pair_verified(args.pin, s.home, port=base)
        else:
            ok = sunshine_api.pair_verified(args.pin, device, s.home,
                                            web_port=base + 1)
    except (sunshine_api.SunshineApiError, moonshine_api.MoonshineApiError) as e:
        print(f"pair failed: {e} (is the session running?)", file=sys.stderr)
        return 1
    if not ok:
        print("PIN submitted, but no new pairing appeared; wrong/expired PIN, "
              "or a stale pairing attempt swallowed it (the server answers the "
              "oldest one). Restart pairing in moonlight and retry; if it "
              "keeps failing, restart the session.", file=sys.stderr)
        return 1
    if moonshine:
        print(f"Paired with session '{args.name}'.")
    else:
        print(f"Paired '{device}' with session '{args.name}'.")
    return 0


def cmd_session_stop(args: argparse.Namespace) -> int:
    s = _resolve_session(args.name)
    if s is None:
        return 1
    try:
        print(f"Session '{args.name}' {'stopped' if s.stop() else 'was not running'}.")
    except RuntimeError as e:
        print(f"stop failed: {e}", file=sys.stderr)
        return 1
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
        if not args.feature or args.feature not in config.EXPERIMENTAL_FEATURES:
            print(f"unknown feature {args.feature!r}, known: "
                  f"{', '.join(config.EXPERIMENTAL_FEATURES)}", file=sys.stderr)
            return 1
        cfg.experimental[args.feature] = args.action == "enable"
        cfg.save()
        print(f"{args.feature} {args.action}d (applies at the next session start)")
        return 0
    for key, env_var in config.EXPERIMENTAL_FEATURES.items():
        state = "enabled " if cfg.experimental.get(key) else "disabled"
        print(f"  {key:20} {state}  ({env_var})")
    return 0


def cmd_config(args: argparse.Namespace) -> int:
    """Get or set app settings headlessly. Same store as the GUI's Setup
    page; applies at the next session start."""
    attr = args.key.replace("-", "_")  # mouse-keyboard | perf-metrics
    cfg = _load_or_seed_config()
    if args.value is None:
        print("on" if getattr(cfg, attr) else "off")
        return 0
    setattr(cfg, attr, args.value == "on")
    cfg.save()
    print(f"{args.key} {args.value} (applies at the next session start)")
    return 0


def cmd_desktop(args: argparse.Namespace) -> int:
    """Install or remove the two user-level .desktop integrations headlessly
    (same files as the GUI's Desktop integration card): the application-menu
    entry and the login autostart. Bare ``desktop`` prints both states."""
    from .core import desktop

    ops = {
        "menu": (desktop.menu_is_installed, desktop.menu_install,
                 desktop.menu_remove, desktop.MENU_FILE),
        "autostart": (desktop.autostart_is_enabled, desktop.autostart_enable,
                      desktop.autostart_disable, desktop.AUTOSTART_FILE),
    }
    if args.target == "status":
        for name, (is_on, _e, _d, path) in ops.items():
            print(f"  {name:10} {'on ' if is_on() else 'off'}  ({path})")
        return 0
    is_on, enable, disable, path = ops[args.target]
    if args.value is None:
        print("on" if is_on() else "off")
        return 0
    try:
        enable() if args.value == "on" else disable()
    except (OSError, RuntimeError) as e:
        print(f"{args.target} {args.value} failed: {e}", file=sys.stderr)
        return 1
    print(f"{args.target} {args.value} ({path})")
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
        backends.get(args.backend)  # raises on an unknown backend
        print(runtime.build_image(backend=args.backend, quiet=False))
    except (RuntimeError, ValueError) as e:
        print(f"build failed: {e}", file=sys.stderr)
        return 1
    return 0


def cmd_runtime_prune_images(_args: argparse.Namespace) -> int:
    """Remove images left over from earlier builds of the runtime images."""
    st = runtime.status()
    if st.running:
        print(f"a session is running (client: {st.client or 'unknown'}); "
              "stop it first", file=sys.stderr)
        return 1
    count, freed = runtime.prune_stale_images()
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
    from .core import teardown

    arts = teardown.inventory()
    print("podstage uninstall — detected artifacts:")
    for a in arts:
        mark = _c("•", "33") if a.present else "–"
        note = ""
        if a.shared and a.present:
            note = "  [shared — kept]" if not args.all else "  [shared — removing (--all)]"
        detail = f"  {a.detail}" if a.present and a.detail else ""
        print(f"  {mark} {a.label:22}{detail}{note}")
    steps = teardown.root_steps(arts, include_shared=args.all)

    if args.dry_run:
        if steps:
            print("\nRoot steps that would run:")
            for s in steps:
                print(f"  sudo {s}")
        print("\nDry run — nothing removed.")
        return 0

    if not args.yes:
        prompt = "Remove the artifacts above"
        if not args.keep_sandboxes and any(a.key == "sandboxes" and a.present for a in arts):
            prompt += " INCLUDING all sandboxes (Steam logins, saves)"
        if input(f"{prompt}? Type 'yes': ").strip().lower() != "yes":
            print("Aborted.")
            return 1

    for label, outcome in teardown.remove_user_artifacts(keep_sandboxes=args.keep_sandboxes):
        print(f"  {label}: {outcome}")
    if steps:
        print("\nRoot steps (run these to finish):")
        for s in steps:
            print(f"  sudo {s}")

    left = [a for a in teardown.leftovers(include_shared=args.all)
            if not a.root]  # root-side pieces are pending the sudo lines above
    if left:
        print("\nStill present: " + ", ".join(a.label for a in left))
        return 1
    print(_c("\nUser-level removal complete." if steps else "\npodstage removed — no residues found.", "32"))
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
                    choices=["status", "menu", "autostart"])
    dt.add_argument("value", nargs="?", choices=["on", "off"],
                    help="omit to print the current state")
    dt.set_defaults(func=cmd_desktop)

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
                            help="moonlight base port (default: first free block)")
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
            sp.add_argument("pin", help="4-digit PIN shown by moonlight")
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
    args = build_parser().parse_args(argv)
    try:
        config.pin_sessions_home_root()
    except (OSError, RuntimeError) as exc:
        print(f"[podstage] sandbox location not pinned: {exc}", file=sys.stderr)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
