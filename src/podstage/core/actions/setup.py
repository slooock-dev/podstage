"""Setup and settings: the doctor and its fixes, app settings, runtime
images, the sandbox location, the update check, uninstall and the web
service's state.

A root step runs only with a ``root_runner`` injected (the desktop app
passes ``elevate.run_root``); without one the action returns the commands
for the user to run. The CLI and the web service never pass one. With a
runner, a sandbox deletion that needs root elevates through
``elevate.run_root`` itself (:func:`sandbox.delete`), not the runner.
"""

import contextlib
import dataclasses
import re
import secrets
import shlex
import subprocess
import unicodedata
from collections.abc import Callable
from pathlib import Path

from ... import config
from .. import backends, elevate, games, locks, runtime, teardown, udev, update
from .. import doctor as _doctor
from . import app_config, public
from . import games as game_actions
from .sandboxes import host_display, port_block, session_locked
from .types import ActionError, FieldErrors, NotFound

# Runs one shell line as root, returns (exit code, output).
RootRunner = Callable[[str], tuple[int, str]]

# The checks whose ufw fix podstage records: ufw keeps its rule file
# root-only, so the check cannot verify the fix afterwards.
UFW_CHECKS = ("mdns firewall", "stream firewall", "web firewall")
# "auto" plus English and every catalog in ui.translations.TABLES (a test
# holds them equal; core does not import the GUI package).
LANGUAGES = ("auto", "en", "de")
GUIDE_HOLD_MAX = 10000
WEB_BINDS = ("lan", "127.0.0.1")
WEB_PORT_MIN, WEB_PORT_MAX = 1024, 65535
FIX_TIMEOUT_S = 600
_BOOL_SETTINGS = ("close_desktop_steam", "close_desktop_steam_remote",
                  "preview_keep_last", "mouse_keyboard",
                  "perf_metrics")
# Doctor fixes that name a podstage command. They run in this process: the
# command is not on the PATH of every interpreter that runs podstage, and
# the shell runner's time limit is shorter than an image build.
_IMAGE_FIXES = {"podstage runtime build": backends.SUNSHINE.name,
                _doctor.MOONSHINE_BUILD_FIX: backends.MOONSHINE.name}


def _has_control(text: str) -> bool:
    return any(unicodedata.category(c).startswith("C") for c in text)


def _fix_needs_root(fix: str) -> bool:
    """Whether ``fix`` runs as root. The udev install is staged first and
    its fix text names ``podstage setup``; a mixed user/root pipeline is
    never run, only shown."""
    if fix == _doctor.UDEV_FIX:
        return True
    try:
        return elevate.fix_shell(fix)[1]
    except ValueError:
        return True


def _check_dict(r: _doctor.CheckResult) -> dict:
    return {"name": r.name, "status": r.status.value, "detail": r.detail, "fix": r.fix,
            "group": r.group, "root": bool(r.fix) and _fix_needs_root(r.fix),
            "fix_all": _fix_all_kind(r, remote=True) in ("user", "root")}


# -- doctor ----------------------------------------------------------------------

@public("setup.doctor")
def doctor() -> list[dict]:
    """Every check, grouped in :data:`doctor.GROUP_ORDER`:
    ``[{group, checks: [{name, status, detail, fix, group, root, fix_all}]}]``.
    ``status`` is ``OK``/``WARN``/``FAIL``/``INFO``; ``root``: the fix runs
    as root; ``fix_all``: :func:`fix_all` from the web service runs or lists
    it. Runs probes (podman, firewall, a container): seconds."""
    return [{"group": group, "checks": [_check_dict(r) for r in rows]}
            for group, rows in _doctor.by_group(_doctor.run_all())]


@public("setup.setup_plan")
def setup_plan(ensure_web: bool = True) -> dict:
    """What ``podstage setup`` shows: ``checks`` (flat, :func:`doctor`'s
    entries), the staged udev rules (``staged``: name -> path), the
    commands that finish the setup (``commands``; the staged rule install
    in place of the udev fix), ``ufw_checks`` (the checks whose ufw fix
    :func:`mark_applied` records) and ``web``.

    ``ensure_web`` runs :func:`service.ensure_default` first: a new install
    gets its web unit, ``web`` is ``{"decision": ...}`` or ``{"error": ...}``.
    The web service passes False: rewriting its own unit restarts it."""
    web: dict | None = None
    if ensure_web:
        from ...web import service
        try:
            web = {"decision": service.ensure_default()}
        except config.ConfigInvalid:
            raise
        except (OSError, RuntimeError) as exc:
            web = {"error": str(exc)}
    results = _doctor.run_all()
    staged = udev.stage()
    fixes: list[str] = []
    udev_needed = False
    for r in results:
        if r.status is _doctor.Status.OK or not r.fix:
            continue
        if r.fix == _doctor.UDEV_FIX:
            udev_needed = True
            continue
        fixes.append(r.fix)
    if udev_needed:
        fixes = udev.install_commands(staged) + fixes
    ufw = [r.name for r in results
           if r.status is not _doctor.Status.OK and r.fix and r.fix.startswith("sudo ufw")]
    return {"web": web, "checks": [_check_dict(r) for r in results],
            "staged": {k: str(v) for k, v in staged.items()},
            "commands": fixes, "ufw_checks": ufw}


def _failing(check: str) -> _doctor.CheckResult:
    """The current result of ``check`` that has a fix. The fix text comes
    from the doctor here, never from a caller."""
    if not isinstance(check, str) or not check:
        raise FieldErrors({"check": "required"})
    found = next((r for r in _doctor.run_all() if r.name == check), None)
    if found is None:
        raise NotFound("no_check", f"no check '{check}'")
    if found.status is _doctor.Status.OK or not found.fix:
        raise ActionError("nothing_to_fix", f"check '{check}' has nothing to fix", 409)
    return found


def fix_plan(check: str) -> dict:
    """``{check, fix, root, commands, shell}`` for the current result of
    ``check``: ``commands`` are what a user runs by hand (``sudo`` lines
    for a root fix), ``shell`` the one line a runner gets (``""`` for a
    mixed user/root pipeline, which is only shown). Runs the doctor; the
    udev fix stages the rules. Raises like :func:`run_fix`."""
    r = _failing(check)
    root = _fix_needs_root(r.fix)
    if r.fix == _doctor.UDEV_FIX:
        staged = udev.stage()
        commands, shell = udev.install_commands(staged), udev.install_shell(staged)
    else:
        commands = [r.fix]
        try:
            shell = elevate.fix_shell(r.fix)[0]
        except ValueError:
            shell = ""
    return {"check": check, "fix": r.fix, "root": root, "commands": commands,
            "shell": shell}


def _shell(line: str) -> tuple[int, str]:
    try:
        p = subprocess.run(["/bin/sh", "-c", line], capture_output=True, text=True,
                           timeout=FIX_TIMEOUT_S, check=False)
    except (OSError, subprocess.SubprocessError) as e:
        return 1, str(e)
    return p.returncode, (p.stdout + p.stderr).strip()


@public("setup.run_fix")
def run_fix(check: str, root_runner: RootRunner | None = None) -> dict:
    """Run the fix of ``check`` as the doctor reports it now.

    A root fix runs only through ``root_runner`` (once, with the whole
    shell line); without one nothing runs and the answer is
    ``{"commands": [...], "needs_root": True}``. A mixed user/root pipeline
    is always answered with its commands. The image build, the stale image
    cleanup, the web service enable and the desktop entry refresh run in this process; any other fix
    through ``/bin/sh``. Returns ``{"done": True, "output": ...}``; a failed
    fix raises ``fix_failed`` (500). A ufw fix that ran is recorded
    (:func:`doctor.record_ufw_fix`)."""
    plan = fix_plan(check)
    fix = plan["fix"]
    if plan["root"]:
        if root_runner is None or not plan["shell"]:
            return {"commands": plan["commands"], "needs_root": True}
        rc, out = root_runner(plan["shell"])
    elif fix in _IMAGE_FIXES:
        return {"done": True, "output": build_image(_IMAGE_FIXES[fix])}
    elif fix == _doctor.STALE_IMAGE_FIX:
        prune_images()
        return {"done": True, "output": ""}
    elif fix == _doctor.WEB_ENABLE_FIX:
        from ...web import service
        try:
            service.enable()
        except (OSError, RuntimeError) as e:
            raise ActionError("fix_failed", str(e), 500) from None
        return {"done": True, "output": ""}
    elif fix == _doctor.DESKTOP_ENTRIES_FIX:
        from .. import desktop
        desktop.refresh_entries()
        return {"done": True, "output": ""}
    else:
        rc, out = _shell(fix)
    if rc != 0:
        raise ActionError("fix_failed", out or f"exit code {rc}", 500)
    if check in UFW_CHECKS and _doctor.ufw_enabled():
        _doctor.record_ufw_fix(check)
    return {"done": True, "output": out}




def _run_user_fix(fix: str, shell: Callable[[str], tuple[int, str]]) -> str | None:
    """Run one user-level fix; ``None`` on success, else the failure text.
    The web enable and the desktop entry refresh run in this process: their
    fix text names a command that is not on every interpreter's PATH."""
    try:
        if fix == _doctor.WEB_ENABLE_FIX:
            from ...web import service
            service.enable()
        elif fix == _doctor.DESKTOP_ENTRIES_FIX:
            from .. import desktop
            desktop.refresh_entries()
        else:
            rc, out = shell(fix)
            if rc != 0:
                return out or f"exit code {rc}"
    except (OSError, RuntimeError, ActionError) as e:
        return str(e)
    return None


def _root_outcomes(rc: int, out: str, count: int, nonce: str) -> dict[int, str | None]:
    """Per root item ``None`` (ran, exit 0) or its output, from the runner's
    answer. Without a marker the item did not run: the runner's own output
    (pkexec dismissed or not authorised) stands for it."""
    marker = re.compile(rf"^@@podstage-fix-{nonce} (\d+) (\d+)$", re.MULTILINE)
    marks = list(marker.finditer(out))
    res: dict[int, str | None] = {}
    start = 0
    for m in marks:
        i, code = int(m.group(1)), int(m.group(2))
        text = out[start:m.start()].strip()
        start = m.end()
        if i < count:
            res[i] = None if code == 0 else (text or f"exit code {code}")
    for i in range(count):
        res.setdefault(i, out or f"exit code {rc}")
    return res


@public("setup.fix_all")
def fix_all(root_runner: RootRunner | None,
            shell: Callable[[str], tuple[int, str]] | None = None, *,
            remote: bool = False) -> dict:
    """Run every fix of the WARN/FAIL checks, the root ones in one runner
    call (one password). Image builds, the stale image cleanup and mixed
    user/root pipelines are skipped; with ``remote`` (the web service)
    also the web enable and the desktop entry refresh, which rewrite the
    service's own unit or need the host's desktop. User fixes run first,
    in doctor order; the root fixes follow as one script of subshells,
    each followed by ``@@podstage-fix <n> <exit>`` on a line of its own,
    so the outcome is attributed per item.
    The udev install is one item for every check whose fix is the rule
    install. A runner answer without markers (126 dismissed, 127 not
    authorised) fails every root item. A ufw fix is recorded only when its
    item exited 0.

    Returns ``{done, failed, skipped}`` (check names; ``failed``: name ->
    output; ``skipped``: name -> reason). Without a runner nothing root
    runs and the answer also has ``root_names``, ``root_shells`` (one
    runner line per item) and ``root``: ``[{checks, commands}]`` per item,
    the commands a user runs by hand (``sudo`` lines, as
    :func:`fix_plan`)."""
    shell = shell or _shell
    user, root, skipped = fix_all_rows(_doctor.run_all(), remote=remote)
    done: list[str] = []
    failed: dict[str, str] = {}
    for r in user:
        err = _run_user_fix(r.fix, shell)
        if err is None:
            done.append(r.name)
        else:
            failed[r.name] = err
    # (check names, runner line, commands by hand)
    items: list[tuple[list[str], str, list[str]]] = []
    staged = udev.stage() if any(r.fix == _doctor.UDEV_FIX for r in root) else {}
    udev_names = [r.name for r in root if r.fix == _doctor.UDEV_FIX]
    if udev_names:
        items.append((udev_names, udev.install_shell(staged),
                      udev.install_commands(staged)))
    items += [([r.name], elevate.fix_shell(r.fix)[0], [r.fix]) for r in root
              if r.fix != _doctor.UDEV_FIX]
    if root_runner is None:
        return {"done": done, "failed": failed, "skipped": skipped,
                "root_names": [n for names, _, _ in items for n in names],
                "root_shells": [line for _, line, _ in items],
                "root": [{"checks": names, "commands": commands}
                         for names, _, commands in items]}
    if items:
        # 2>&1 inside the subshell: the runner's stderr would otherwise
        # land after the last marker and lose its item. The marker starts
        # on a fresh line: output without a trailing newline would glue to
        # it, the marker would not match and the item would read as failed.
        nonce = secrets.token_hex(4)
        script = "\n".join(
            f"( {line} ) 2>&1; printf '\\n@@podstage-fix-{nonce} {i} %d\\n' \"$?\""
            for i, (_, line, _) in enumerate(items))
        rc, out = root_runner(script)
        for i, err in _root_outcomes(rc, out, len(items), nonce).items():
            for name in items[i][0]:
                if err is not None:
                    failed[name] = err
                    continue
                done.append(name)
                if name in UFW_CHECKS and _doctor.ufw_enabled():
                    _doctor.record_ufw_fix(name)
    return {"done": done, "failed": failed, "skipped": skipped}


def _fix_all_kind(r: _doctor.CheckResult, remote: bool) -> str:
    """``"user"``, ``"root"``, ``""`` (not counted: no WARN/FAIL with a
    fix) or the reason :func:`fix_all` skips ``r``."""
    if r.status not in (_doctor.Status.WARN, _doctor.Status.FAIL) or not r.fix:
        return ""
    if r.fix in _IMAGE_FIXES or r.fix == _doctor.STALE_IMAGE_FIX:
        return "run it on its own"
    if remote and r.fix in (_doctor.WEB_ENABLE_FIX, _doctor.DESKTOP_ENTRIES_FIX):
        return "run it on the host"
    if r.fix != _doctor.UDEV_FIX and _mixed(r.fix):
        return "mixed user/root commands"
    return "root" if _fix_needs_root(r.fix) else "user"


def fix_all_rows(results: list[_doctor.CheckResult], remote: bool = False) -> tuple[
        list[_doctor.CheckResult], list[_doctor.CheckResult], dict[str, str]]:
    """Split doctor ``results`` for :func:`fix_all`: ``(user, root,
    skipped)``. Only WARN/FAIL rows with a fix count; image builds, the
    stale image cleanup and mixed user/root pipelines are ``skipped``
    (name -> reason), with ``remote`` also the web enable and the desktop
    entry refresh. The Setup page shows its button from this split."""
    user: list[_doctor.CheckResult] = []
    root: list[_doctor.CheckResult] = []
    skipped: dict[str, str] = {}
    for r in results:
        kind = _fix_all_kind(r, remote)
        if kind == "user":
            user.append(r)
        elif kind == "root":
            root.append(r)
        elif kind:
            skipped[r.name] = kind
    return user, root, skipped


def _mixed(fix: str) -> bool:
    try:
        elevate.fix_shell(fix)
    except ValueError:
        return True
    return False


def root_line(shells: list[str]) -> str:
    """The CLI's single ``sudo`` line for :func:`fix_all`'s ``root_shells``."""
    return "sudo sh -c " + shlex.quote("; ".join(f"( {s} )" for s in shells))


@public("setup.mark_applied")
def mark_applied(check: str) -> None:
    """The user ran the ufw commands of ``check`` by hand: record them, so
    the doctor stops asking for root (:func:`doctor.record_ufw_fix`)."""
    if check not in UFW_CHECKS:
        raise FieldErrors({"check": "one of " + ", ".join(UFW_CHECKS)})
    _doctor.record_ufw_fix(check)


# -- settings --------------------------------------------------------------------

@public("setup.settings")
def settings(cfg: config.AppConfig | None = None) -> dict:
    """The app settings the Setup page edits, plus ``home_root`` (the
    sandbox location, changed through :func:`move_home_root`) and
    ``retired_port_bases`` (read only: the profile editor warns before it
    saves one, see ``sandboxes.port_base_retired``). ``experimental`` names
    every feature of ``EXPERIMENTAL_FEATURES``."""
    c = app_config(cfg)
    return {
        "language": c.language,
        **{k: getattr(c, k) for k in _BOOL_SETTINGS},
        "guide_hold_ms": c.guide_hold_ms,
        "experimental": {k: bool(c.experimental.get(k, False))
                         for k in config.EXPERIMENTAL_FEATURES},
        "game_dirs": list(c.game_dirs),
        "web": {"enabled": c.web.enabled, "bind": c.web.bind, "port": c.web.port,
                "access_requests": c.web.access_requests},
        "home_root": str(config.SESSIONS_HOME_ROOT),
        "retired_port_bases": list(c.retired_port_bases),
    }


def _int_error(value: object, lo: int, hi: int) -> str:
    if not isinstance(value, int) or isinstance(value, bool):
        return "must be an integer"
    return "" if lo <= value <= hi else f"must be {lo} to {hi}"


def _bool_error(value: object) -> str:
    return "" if isinstance(value, bool) else "must be true or false"


def _game_dirs_error(value: object) -> str:
    if not isinstance(value, list):
        return "must be a list of paths"
    for entry in value:
        if not isinstance(entry, str) or not entry or _has_control(entry):
            return f"invalid entry {entry!r}"
        # "~/..." is how the desktop scan dialog stores a folder in the home.
        if not Path(games.expand(entry)).is_absolute():
            return f"{entry} is not an absolute path"
    return ""


def _settings_errors(patch: dict) -> dict[str, str]:
    errors: dict[str, str] = {}
    for key, value in patch.items():
        if key == "language":
            if value not in LANGUAGES:
                errors[key] = "one of " + ", ".join(LANGUAGES)
        elif key in _BOOL_SETTINGS:
            if err := _bool_error(value):
                errors[key] = err
        elif key == "guide_hold_ms":
            if err := _int_error(value, 0, GUIDE_HOLD_MAX):
                errors[key] = err
        elif key == "experimental":
            if not isinstance(value, dict):
                errors[key] = "must be an object"
                continue
            for name, on in value.items():
                if name not in config.EXPERIMENTAL_FEATURES:
                    errors[f"experimental.{name}"] = "unknown feature"
                elif err := _bool_error(on):
                    errors[f"experimental.{name}"] = err
        elif key == "game_dirs":
            if err := _game_dirs_error(value):
                errors[key] = err
        elif key == "web":
            if not isinstance(value, dict):
                errors[key] = "must be an object"
                continue
            for name, v in value.items():
                if name in ("enabled", "access_requests"):
                    err = _bool_error(v)
                elif name == "bind":
                    err = "" if v in WEB_BINDS else "one of " + ", ".join(WEB_BINDS)
                elif name == "port":
                    err = _int_error(v, WEB_PORT_MIN, WEB_PORT_MAX)
                else:
                    err = "not a setting"
                if err:
                    errors[f"web.{name}"] = err
        else:
            errors[key] = "not a setting"
    return errors


def _apply_settings(c: config.AppConfig, patch: dict) -> list[str]:
    """:func:`update_settings`'s write, under the config lock. Returns the
    changed keys that apply after a restart of the web service."""
    web = patch.get("web", {})
    port = web.get("port", c.web.port)
    clash = next((s for s in c.sessions
                  if port in port_block(s.sunshine_port_base, s.backend)), None)
    if "port" in web and clash is not None:
        raise FieldErrors({"web.port": f"{port}/tcp is in the port block of sandbox "
                                       f"'{clash.name}' (base {clash.sunshine_port_base})"})
    for key in ("language", *_BOOL_SETTINGS, "guide_hold_ms"):
        if key in patch:
            setattr(c, key, patch[key])
    if "game_dirs" in patch:
        # A dot folder is no listable root (games.fs_roots); one already in
        # the config (the desktop may set it) stays.
        hidden = [d for d in patch["game_dirs"]
                  if d not in c.game_dirs and game_actions.in_hidden_folder(d)]
        if hidden:
            raise FieldErrors({"game_dirs": f"{hidden[0]} is or lies in a hidden folder"})
        c.game_dirs = list(dict.fromkeys(patch["game_dirs"]))
    c.experimental.update(patch.get("experimental", {}))
    restart = [f"web.{k}" for k in ("bind", "port") if k in web and web[k] != getattr(c.web, k)]
    c.web.bind = web.get("bind", c.web.bind)
    c.web.port = port
    c.web.access_requests = web.get("access_requests", c.web.access_requests)
    return restart


def deny_pending_requests() -> None:
    """Switching access requests off is final: every pending request is
    denied, so a waiting device ends at its next poll. A busy or unwritable
    store leaves them to expire; the allow route and the desktop refuse
    them anyway while the switch is off."""
    from ...web import auth
    with contextlib.suppress(locks.LockBusy, OSError):
        auth.deny_all_requests()


@public("setup.update_settings")
def update_settings(patch: dict) -> dict:
    """Change the settings ``patch`` names; :class:`FieldErrors` (nothing
    written) for an unknown key or a bad value. ``experimental`` merges per
    feature; ``game_dirs`` replaces the list. ``web.port`` may not lie in a
    sandbox's port block. ``web.enabled`` switches the unit
    (:func:`service.enable`/``disable``) after the other keys are written;
    ``web.access_requests`` applies to the next request without a restart;
    switched off, the pending ones are denied (:func:`deny_pending_requests`).
    Returns :func:`settings` plus ``restart``: the changed ``web.bind`` and
    ``web.port``, which apply after a restart of the web service."""
    if not isinstance(patch, dict):
        raise FieldErrors({"patch": "must be an object"})
    if errors := _settings_errors(patch):
        raise FieldErrors(errors)
    restart = config.update(lambda c: _apply_settings(c, patch), config.CONFIG_FILE)
    if patch.get("web", {}).get("access_requests") is False:
        deny_pending_requests()
    enabled = patch.get("web", {}).get("enabled")
    if enabled is not None and enabled != app_config().web.enabled:
        from ...web import service
        try:
            service.enable() if enabled else service.disable()
        except (OSError, RuntimeError) as e:
            raise ActionError("web_service_failed", str(e), 500) from None
    return {**settings(), "restart": restart}


# -- images ------------------------------------------------------------------------

@public("setup.build_image")
def build_image(backend: str = backends.DEFAULT,
                progress: Callable[[dict], None] | None = None, *,
                quiet: bool = True) -> str:
    """Build ``backend``'s image (:func:`runtime.build_image`, with the
    source-hash label the doctor checks). ``progress`` gets each
    :class:`runtime.BuildStep` as a dict (``image``, ``index``, ``total``,
    ``text``, ``cached``, ``fraction``). ``quiet`` False without
    ``progress`` streams podman's output (the CLI). Returns the runtime's
    message; ``build_failed`` (500) on failure."""
    if backend not in backends.BACKENDS:
        raise FieldErrors({"backend": "one of " + ", ".join(backends.names())})

    def step(s: runtime.BuildStep) -> None:
        if progress is not None:
            progress(dataclasses.asdict(s))

    try:
        return runtime.build_image(backend=backend, quiet=quiet,
                                   on_progress=step if progress is not None else None)
    except RuntimeError as e:
        raise ActionError("build_failed", str(e), 500) from None


def ensure_no_session() -> None:
    """``session_running`` (409) while any session runs: its sandbox root
    and image are in use."""
    st = runtime.status()
    if st.running:
        raise ActionError("session_running",
                          f"a session is running (client: {st.client or 'unknown'}); "
                          "stop it first", 409, {"owner": st.client or ""})


@public("setup.prune_images")
def prune_images() -> dict:
    """Remove superseded runtime images: ``{count, freed}`` (bytes).
    Refused while a session runs: ``podman image rm -f`` stops a container
    whose image a rebuild during the session has superseded."""
    ensure_no_session()
    count, freed = runtime.prune_stale_images()
    return {"count": count, "freed": freed}


# -- sandbox location ----------------------------------------------------------------

@public("setup.move_home_root")
def move_home_root(path: str) -> str:
    """Move every sandbox to the directory ``path`` (absolute) and record it
    (:func:`config.set_sessions_home_root`). Returns the new root. Under the
    session lock (``busy`` while a start or stop holds it) and refused with
    ``session_running`` while a session runs: its HOME would move under
    the container."""
    if not isinstance(path, str) or not path.strip() or _has_control(path):
        raise FieldErrors({"path": "required, without control characters"})
    target = Path(path).expanduser()
    if not target.is_absolute():
        raise FieldErrors({"path": "must be an absolute path"})
    app_config()  # follows a root another process has moved
    with session_locked():
        ensure_no_session()
        try:
            return str(config.set_sessions_home_root(target))
        except (RuntimeError, OSError) as e:
            raise ActionError("move_failed", str(e), 500) from None


# -- update check --------------------------------------------------------------------

@public("setup.check_update")
def check_update() -> dict:
    """The latest release against this version (:func:`update.check_latest`,
    one request to GitHub; nothing else here makes one). ``update_failed``
    (502) when offline."""
    try:
        return dataclasses.asdict(update.check_latest())
    except RuntimeError as e:
        raise ActionError("update_failed", str(e), 502) from None


# -- uninstall --------------------------------------------------------------------------

@public("setup.uninstall_inventory")
def uninstall_inventory() -> list[dict]:
    """What an uninstall finds: ``[{key, label, present, detail, root,
    shared}]`` (:func:`teardown.inventory`)."""
    return [dataclasses.asdict(a) for a in teardown.inventory()]


def uninstall_steps(shared: bool, inventory: list[dict] | None = None) -> list[str]:
    """The root steps of an uninstall, without ``sudo``, from ``inventory``
    (default: :func:`uninstall_inventory` now)."""
    arts = [teardown.Artifact(**a) for a in (inventory or uninstall_inventory())]
    return teardown.root_steps(arts, include_shared=shared)


@public("setup.uninstall")
def uninstall(sandboxes: bool, shared: bool, root_runner: RootRunner | None = None) -> dict:
    """Remove podstage: the sandboxes too with ``sandboxes``, the shared
    firewall mDNS service and CDI spec with ``shared``.

    The root steps are planned while the data and config they are built
    from still exist (:func:`teardown.uninstall`). With ``root_runner`` they
    run first, as one shell line: a failure raises ``root_failed`` before
    anything is deleted. Without one they come back as ``commands`` and no
    step runs as root, a sandbox deletion included. Returns ``{results:
    [{label, outcome}], commands, needs_root, leftovers}``; ``leftovers``
    leaves out the root-side pieces the commands remove."""
    errors = {k: "must be true or false" for k, v in
              (("sandboxes", sandboxes), ("shared", shared)) if not isinstance(v, bool)}
    if errors:
        raise FieldErrors(errors)

    def run_root(steps: list[str]) -> None:
        if steps and root_runner is not None:
            rc, out = root_runner(" && ".join(steps))
            if rc != 0:
                raise ActionError("root_failed", out or f"exit code {rc}", 500)

    steps, results = teardown.uninstall(include_shared=shared, keep_sandboxes=not sandboxes,
                                        guard=run_root, root_ok=root_runner is not None)
    pending = steps if root_runner is None else []
    left = [a.label for a in teardown.leftovers(include_shared=shared)
            if not (pending and a.root)]
    return {"results": [{"label": label, "outcome": outcome} for label, outcome in results],
            "commands": pending, "needs_root": bool(pending), "leftovers": left}


# -- web service -------------------------------------------------------------------------

@public("setup.web_status")
def web_status() -> dict:
    """The web unit's state (:func:`service.status`) and ``display``: this
    process can open the visible host login (:func:`sandboxes.host_display`)."""
    from ...web import service
    return {**service.status(), "display": host_display()}
