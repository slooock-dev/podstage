"""The web service as a systemd user unit, and its mDNS announcement.

``enable`` writes ``~/.config/systemd/user/podstage-web.service`` pointing
at this install's launcher and starts it; nothing here runs as root. The
unit runs ``podstage serve`` without ``--bind``/``--port``: ``serve`` reads
``[web]`` at start, so the port the doctor checks, the invite URLs and the
listening socket come from the same config value. A changed ``[web]``
applies after a restart of the unit.

``web.enabled`` decides; the unit follows it. A new install is seeded with
True (``AppConfig.load_or_seed``), an existing config without ``[web]`` has
None and the user is asked once (desktop app) or told (``podstage setup``).
"""

import getpass
import json
import os
import shlex
import shutil
import socket
import subprocess
import sys
from pathlib import Path

from .. import API_LEVEL, __version__, config, resources
from ..core import locks, log, runtime

UNIT_NAME = "podstage-web.service"
# The user manager searches its own environment (PAM, normally without
# XDG_CONFIG_HOME), so a throwaway XDG_CONFIG_HOME does not isolate this file.
UNIT_FILE = Path.home() / ".config/systemd/user" / UNIT_NAME
MDNS_TYPE = "_podstage._tcp"
# A unit that cannot start (launcher gone) gives up after this many starts
# within the interval. RestartSec=10 alone never reaches systemd's default
# limit (5 in 10 s), so it would retry every 10 s for good.
START_LIMIT_BURST = 5
START_LIMIT_INTERVAL = 300
# The build the running unit serves (:func:`launcher_identity`), and the pid
# that recorded it: the unit's process at its start, or none when
# :func:`enable` recorded the start it requested.
SERVED_FILE = config.DATA_DIR / "runtime" / "web-served.json"

_log = log.get("web")


def _run(cmd: list[str], timeout: int = 15) -> tuple[int, str]:
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout,
                           check=False)
        return p.returncode, (p.stdout + p.stderr).strip()
    except (OSError, subprocess.SubprocessError) as e:
        return 127, str(e)


def _spawn(argv: list[str]) -> int:
    """Start a long-running helper detached from the terminal's signals."""
    return subprocess.Popen(argv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                            start_new_session=True).pid


def _systemctl(*args: str) -> None:
    rc, out = _run(["systemctl", "--user", *args])
    if rc != 0:
        raise RuntimeError(f"systemctl --user {' '.join(args)} failed: {out or rc}")


# -- the unit ------------------------------------------------------------------

def launcher_argv(command: str = "serve") -> list[str] | None:
    """The command that runs ``podstage <command>`` for this install, None
    when there is none. The AppImage runtime exports ``APPIMAGE`` (the image
    file, not its mount, which is gone once the GUI exits)."""
    image = os.environ.get("APPIMAGE")
    if image:
        return [image, command]
    if resources.IS_CHECKOUT:
        return [sys.executable, "-m", "podstage.cli", command]
    script = shutil.which("podstage")
    if script is None:
        sibling = Path(sys.executable).with_name("podstage")
        script = str(sibling) if sibling.exists() else None
    return [script, command] if script else None


def _stat_identity(path: Path) -> str | None:
    """Of the file ``path`` names: a link and its target are one build (the
    desktop reaches a pipx script through ~/.local/bin, the unit through the
    venv)."""
    try:
        path = path.resolve()
        st = path.stat()
    except (OSError, RuntimeError):
        return None
    return f"{path}:{st.st_ino}:{st.st_size}:{st.st_mtime_ns}"


def launcher_identity() -> str | None:
    """The build :func:`launcher_argv` runs, as one string; None when it
    cannot be read. The AppImage file's path, inode, size and mtime; in a
    checkout the count and newest mtime of the package sources, whichever
    Python runs them; the entry script of an installed package. A rebuild
    keeps the path and the version, so neither tells the builds apart."""
    image = os.environ.get("APPIMAGE")
    if image:
        return _stat_identity(Path(image))
    if resources.IS_CHECKOUT:
        try:
            stamps = [p.stat().st_mtime_ns
                      for p in (resources.ROOT / "src" / "podstage").rglob("*.py")]
        except OSError:
            return None
        return f"checkout:{len(stamps)}:{max(stamps, default=0)}"
    argv = launcher_argv()
    return _stat_identity(Path(argv[0])) if argv else None


def _in_unit(pid: int) -> bool:
    """``pid`` runs in this unit's cgroup."""
    try:
        cgroups = Path(f"/proc/{pid}/cgroup").read_text()
    except OSError:
        return False
    return any(line.endswith("/" + UNIT_NAME) for line in cgroups.splitlines())


def _write_served(identity: str | None, pid: int | None) -> None:
    try:
        SERVED_FILE.parent.mkdir(parents=True, exist_ok=True)
        tmp = SERVED_FILE.with_name(SERVED_FILE.name + ".tmp")
        tmp.write_text(json.dumps({"identity": identity, "pid": pid}))
        os.replace(tmp, SERVED_FILE)
    except OSError as exc:
        # Without the record the next ensure restarts the unit once more.
        _log.warning("could not record the served build: %s", exc)


def record_served() -> None:
    """Called by ``serve`` at its start: record the build this process runs.
    Only the unit's own process writes; a foreground ``podstage serve``
    would otherwise describe a build the unit does not run."""
    if _in_unit(os.getpid()):
        _write_served(launcher_identity(), os.getpid())


def served_is_stale() -> bool:
    """The running unit serves another build than its launcher holds now:
    the recorded build differs, or nothing valid is recorded (a unit
    started by a build that records nothing, or a record whose process is
    gone). False while the unit does not run and when the launcher cannot
    be read. Same path and same version do not prove the same build: an
    in-place rebuild or self-update changes neither, and the unit then
    serves the old code until it restarts, silently."""
    want = launcher_identity()
    if want is None:
        return False
    try:
        data = json.loads(SERVED_FILE.read_text())
    except (OSError, ValueError):
        data = {}
    if not isinstance(data, dict):
        data = {}
    pid = data.get("pid")
    if pid is not None and not (isinstance(pid, int) and _in_unit(pid)):
        data = {}
    if data.get("identity") == want:
        return False
    return is_active()


def _pythonpath() -> str | None:
    """A checkout runs from its ``src/``; an installed package needs none."""
    if os.environ.get("APPIMAGE") or not resources.IS_CHECKOUT:
        return None
    return str(resources.ROOT / "src")


def _quote(arg: str, always: bool = False) -> str:
    """One unit-file word. systemd expands ``%`` specifiers and ``$``
    variables in ExecStart; doubled, they stay literal."""
    arg = arg.replace("%", "%%").replace("$", "$$")
    if always or any(c.isspace() or c in "\"'\\;" for c in arg) or not arg:
        return '"' + arg.replace("\\", "\\\\").replace('"', '\\"') + '"'
    return arg


def _exec_start(argv: list[str]) -> str:
    return " ".join([_quote(argv[0], always=True), *(_quote(a) for a in argv[1:])])


def unit_text() -> str:
    """The unit for this install. Raises RuntimeError without a launcher.
    ``PYTHONUNBUFFERED``: the journal gets each log line as it is written,
    not a block at exit. No network ordering: the user manager has no
    network-online.target, and a listener on 0.0.0.0 needs none."""
    argv = launcher_argv()
    if argv is None:
        raise RuntimeError("no podstage launcher found for the web service unit")
    env = ["PYTHONUNBUFFERED=1"]
    pythonpath = _pythonpath()
    if pythonpath:
        env.append(f"PYTHONPATH={pythonpath}")
    lines = [
        "[Unit]",
        "Description=podstage web service",
        f"StartLimitIntervalSec={START_LIMIT_INTERVAL}",
        f"StartLimitBurst={START_LIMIT_BURST}",
        "",
        "[Service]",
        f"ExecStart={_exec_start(argv)}",
        *(f"Environment={_quote(e)}" for e in env),
        "Restart=on-failure",
        "RestartSec=10",
        "",
        "[Install]",
        "WantedBy=default.target",
    ]
    return "\n".join(lines) + "\n"


def _unit_values(text: str, key: str) -> list[str]:
    prefix = key + "="
    return [line[len(prefix):] for line in text.splitlines() if line.startswith(prefix)]


def unit_is_current() -> bool:
    """The unit file runs this install: same ExecStart and Environment as
    :func:`unit_text` writes. In a checkout the interpreter may differ (the
    GUI and the CLI run different Pythons); it only has to exist. False
    without a unit or a launcher."""
    try:
        have = UNIT_FILE.read_text()
        want = unit_text()
    except (OSError, RuntimeError):
        return False
    if _unit_values(have, "Environment") != _unit_values(want, "Environment"):
        return False
    have_exec, want_exec = _unit_values(have, "ExecStart"), _unit_values(want, "ExecStart")
    if have_exec == want_exec:
        return True
    if not (resources.IS_CHECKOUT and not os.environ.get("APPIMAGE")) or len(have_exec) != 1:
        return False
    try:
        have_argv, want_argv = shlex.split(have_exec[0]), shlex.split(want_exec[0])
    except ValueError:
        return False
    return (len(have_argv) > 1 and have_argv[1:] == want_argv[1:]
            and os.access(have_argv[0].replace("%%", "%").replace("$$", "$"), os.X_OK))


def _write_unit(text: str) -> None:
    UNIT_FILE.parent.mkdir(parents=True, exist_ok=True)
    tmp = UNIT_FILE.with_name(UNIT_FILE.name + ".tmp")
    tmp.write_text(text)
    os.replace(tmp, UNIT_FILE)


def restart_deferred() -> bool:
    """A stale unit's restart waits: a session start, stop or login holds
    the session lock, or a web job runs. The restart kills the web process
    and with it a Deck or web action in flight, silently for the device."""
    return locks.session_busy() or locks.jobs_busy()


def enable() -> None:
    """Write the unit, enable and start it, then record ``web.enabled =
    True``. A running unit whose file changed, or that serves another build
    than its launcher holds now (:func:`served_is_stale`), is restarted:
    ``enable --now`` leaves a running service on its old code. While
    :func:`restart_deferred` the restart is left to the next call. An existing unit's
    failed state is reset first: once the start limit was hit, systemd
    refuses every start until then.

    When systemctl fails the previous file is put back: a unit file left
    behind reads as "set up" to :func:`ensure_default`, which then never
    retries. A new unit is also disabled again, since ``enable --now`` that
    fails at the start has already created the wants link."""
    text = unit_text()
    try:
        old = UNIT_FILE.read_text()
    except OSError:
        old = None
    restart = old is not None and (old != text or served_is_stale())
    deferred = restart and restart_deferred()
    _write_unit(text)
    try:
        _systemctl("daemon-reload")
        if old is not None:
            _run(["systemctl", "--user", "reset-failed", UNIT_NAME])
        _systemctl("enable", "--now", UNIT_NAME)
        if restart and not deferred:
            _systemctl("restart", UNIT_NAME)
    except RuntimeError:
        if old is None:
            _run(["systemctl", "--user", "disable", UNIT_NAME])
            UNIT_FILE.unlink(missing_ok=True)
        else:
            _write_unit(old)
        _run(["systemctl", "--user", "daemon-reload"])
        raise
    if deferred:
        # No record: the next ensure_default or enable sees the running
        # unit as stale and restarts it then.
        SERVED_FILE.unlink(missing_ok=True)
    else:
        _write_served(launcher_identity(), None)
    config.update(lambda c: setattr(c.web, "enabled", True), config.CONFIG_FILE)


def remove_unit() -> None:
    """Stop, disable and delete the unit; nothing when there is none. The
    config is not touched (uninstall deletes it)."""
    if not UNIT_FILE.exists():
        return
    _systemctl("disable", "--now", UNIT_NAME)
    UNIT_FILE.unlink(missing_ok=True)
    _systemctl("daemon-reload")


def disable() -> None:
    """Remove the unit and record ``web.enabled = False``."""
    remove_unit()
    config.update(lambda c: setattr(c.web, "enabled", False), config.CONFIG_FILE)


def run_detached(command: str, args: list[str], unit: str, delay_s: int) -> None:
    """Run ``podstage <command> <args>`` as the transient user unit ``unit``,
    ``delay_s`` seconds from now. A transient unit has its own cgroup, so it
    outlives a stop of this unit, which kills every process started from
    here. Its output goes to ``journalctl --user -u <unit>``. Raises
    RuntimeError when systemd-run fails or there is no launcher."""
    argv = launcher_argv(command)
    if argv is None:
        raise RuntimeError("no podstage launcher found")
    cmd = ["systemd-run", "--user", "--collect", "--quiet", f"--unit={unit}",
           f"--on-active={delay_s}", "--setenv=PYTHONUNBUFFERED=1"]
    pythonpath = _pythonpath()
    if pythonpath:
        cmd.append(f"--setenv=PYTHONPATH={pythonpath}")
    rc, out = _run([*cmd, "--", *argv, *args])
    if rc != 0:
        raise RuntimeError(f"systemd-run failed: {out or rc}")


def is_active() -> bool:
    rc, _ = _run(["systemctl", "--user", "is-active", "--quiet", UNIT_NAME])
    return rc == 0


def linger() -> bool | None:
    """``loginctl`` Linger of this user; None when it cannot be read."""
    rc, out = _run(["loginctl", "show-user", getpass.getuser(), "-p", "Linger"])
    if rc != 0:
        return None
    value = out.strip().partition("=")[2]
    return {"yes": True, "no": False}.get(value)


def base_urls(web: config.WebConfig) -> list[str]:
    """Where devices reach a service with these settings: loopback, or one
    URL per LAN address (``lan_ips`` also lists container bridges; which one
    a device reaches only the device knows). The host's ``.local`` name
    when no address is known."""
    if web.bind == "127.0.0.1":
        hosts = ["127.0.0.1"]
    else:
        hosts = runtime.lan_ips() or [f"{socket.gethostname()}.local"]
    return [f"http://{h}:{web.port}" for h in hosts]


def status() -> dict:
    """``enabled`` (config, None undecided), ``unit`` (file present),
    ``active``, ``bind``, ``port`` from ``[web]``, ``url`` (first of
    :func:`base_urls`, None while the unit is not running)."""
    web = config.AppConfig.load(config.CONFIG_FILE).web
    unit = UNIT_FILE.exists()
    active = unit and is_active()
    return {"enabled": web.enabled, "unit": unit, "active": active,
            "bind": web.bind, "port": web.port,
            "url": base_urls(web)[0] if active else None}


def ensure_default() -> str:
    """For the desktop app and ``podstage setup`` at startup. Seeds a new
    install first (``web.enabled = True``), then: enabled without a unit
    creates it (``"enabled"``), enabled with a unit that starts another
    install rewrites and restarts it, and one that serves an older build of
    this install's launcher restarts (both ``"updated"``), undecided returns
    ``"ask"``, disabled ``"off"``, else ``"ok"``. A restart leaves a running
    session alone: the container runs in its own scope
    (``runtime._own_scope``). While :func:`restart_deferred` a stale unit
    keeps running (``"ok"``) until the next call.

    The AppImage file name carries the version, so every update moves the
    launcher: without the rewrite the unit keeps serving the old version,
    or fails to start once that file is gone. Never called from widget
    construction: the offscreen smoke builds the window directly and must
    not create a unit."""
    cfg = config.AppConfig.load_or_seed(config.CONFIG_FILE)
    if cfg.web.enabled is None:
        return "ask"
    if cfg.web.enabled is False:
        return "off"
    if not UNIT_FILE.exists():
        enable()
        return "enabled"
    if unit_is_current():
        if not served_is_stale() or restart_deferred():
            return "ok"
        _systemctl("restart", UNIT_NAME)
        _write_served(launcher_identity(), None)
        return "updated"
    enable()
    return "updated"


# -- mDNS ----------------------------------------------------------------------

def start_mdns(port: int, bind: str) -> int | None:
    """Announce the service as ``_podstage._tcp`` through the host's avahi;
    the publisher's pid, None for a loopback bind or without
    ``avahi-publish-service``. TXT ``version`` and ``api`` let a client
    tell whether it speaks this host's API before signing in."""
    if bind != "lan" or shutil.which("avahi-publish-service") is None:
        return None
    name = socket.gethostname().partition(".")[0] or "podstage"
    try:
        return _spawn(["avahi-publish-service", name, MDNS_TYPE, str(port),
                       f"version={__version__}", f"api={API_LEVEL}"])
    except OSError as exc:
        # The announcement is optional; raised into serve() it would stop
        # the service, and the unit would restart into the same failure.
        _log.warning("mDNS announcement failed, serving without it: %s", exc)
        return None


def stop_mdns(pid: int | None) -> None:
    """Stop the publisher ``start_mdns`` returned; only when the pid still
    names one."""
    runtime._kill_pid(pid)
