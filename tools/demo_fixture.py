"""Demo data for the documentation screenshots (tools/screenshots.py).

The one source of every name, path and number the images show: host,
sandboxes, devices, games, doctor results, telemetry. Pictures (covers,
preview frame) are drawn here, no image file comes from outside.

:func:`build` writes the config, the sandbox homes, a host Steam with one
desktop shortcut and the save vault below the throwaway HOME;
:func:`install` replaces every host probe the pages make (podman, GPU,
processes, systemd, the network) with fixture answers. Both run after
tools/screenshots.py pointed HOME and the XDG variables at a temp tree,
never against a real one.
"""

import base64
import calendar
import json
import os
import random
import time
from pathlib import Path
from types import SimpleNamespace

HOST = "gaming-pc"
ADDRESS = "192.0.2.10"
GPU = "Example GPU"
RUNNING = "handheld"
SANDBOXES = (
    # name, backend, resolution, logged in
    ("living-room", "sunshine", "1080p60", True),
    ("handheld", "sunshine", "deck", True),
    ("guest", "moonshine", "1440p60", False),
)
# Signed in before the run; the web pages sign in as "laptop".
DEVICES = ("handheld", "phone")
TOKENS: dict[str, str] = {}
DESKTOP_APPID = 3000000001
# The clock of the whole run: the newest save snapshot's time, on a full
# minute, so a rerun draws the same dates and durations (TZ is UTC).
NOW = calendar.timegm((2026, 12, 14, 17, 10, 0))

# id, name, kind, start file below ~/Games, cover colours
GAMES = (
    ("example-game", "Example Game", "proton", "Example Game/ExampleGame.exe",
     ("#2b5876", "#4e4376")),
    ("demo-racer", "Demo Racer", "native", "Demo Racer/demo-racer.sh",
     ("#c0392b", "#f39c12")),
    ("sample-quest", "Sample Quest", "umu", "Sample Quest/SampleQuest.exe",
     ("#134e5e", "#71b280")),
)
MODLIST = ("examplelist", "ExampleList", ("#41295a", "#2f0743"))
SAVE_SANDBOX = "${PREFIX}/drive_c/users/steamuser/Saved Games/Sample Quest"


# -- pictures ------------------------------------------------------------------

def _gradient(w: int, h: int, top: str, bottom: str):
    from PyQt6.QtCore import QPointF
    from PyQt6.QtGui import QColor, QImage, QLinearGradient, QPainter

    img = QImage(w, h, QImage.Format.Format_RGB32)
    p = QPainter(img)
    grad = QLinearGradient(QPointF(0, 0), QPointF(w * 0.3, h))
    grad.setColorAt(0, QColor(top))
    grad.setColorAt(1, QColor(bottom))
    p.fillRect(0, 0, w, h, grad)
    return img, p


def _title(p, w: int, h: int, text: str, size: int, y: float) -> None:
    from PyQt6.QtCore import QRectF, Qt
    from PyQt6.QtGui import QColor, QFont

    font = QFont("Sans Serif")
    font.setPixelSize(size)
    font.setBold(True)
    p.setFont(font)
    p.setPen(QColor(0, 0, 0, 90))
    p.drawText(QRectF(3, y + 3, w, size * 2.6), Qt.AlignmentFlag.AlignHCenter
               | Qt.TextFlag.TextWordWrap, text)
    p.setPen(QColor("#ffffff"))
    p.drawText(QRectF(0, y, w, size * 2.6), Qt.AlignmentFlag.AlignHCenter
               | Qt.TextFlag.TextWordWrap, text)


def _hills(p, w: int, h: int, shade: str, base: float, amp: float) -> None:
    import math

    from PyQt6.QtCore import QPointF
    from PyQt6.QtGui import QColor, QPainterPath

    path = QPainterPath(QPointF(0, h))
    for x in range(0, w + 8, 8):
        y = h * base - amp * math.sin(x / w * 5.2) - amp * 0.4 * math.sin(x / w * 13)
        path.lineTo(QPointF(x, y))
    path.lineTo(QPointF(w, h))
    path.closeSubpath()
    p.fillPath(path, QColor(shade))


def cover(path: Path, name: str, colours: tuple[str, str], w: int = 600, h: int = 900) -> Path:
    """A portrait cover: gradient, two hill silhouettes, the title."""
    from PyQt6.QtGui import QColor

    img, p = _gradient(w, h, *colours)
    p.setRenderHint(p.RenderHint.Antialiasing)
    p.setBrush(QColor(255, 255, 255, 60))
    p.setPen(QColor(0, 0, 0, 0))
    p.drawEllipse(int(w * 0.62), int(h * 0.12), int(w * 0.22), int(w * 0.22))
    _hills(p, w, h, "#00000055", 0.74, h * 0.05)
    _hills(p, w, h, "#00000088", 0.86, h * 0.03)
    _title(p, w, h, name, w // 9, h * 0.38)
    p.end()
    path.parent.mkdir(parents=True, exist_ok=True)
    img.save(str(path))
    return path


def frame(path: Path, w: int = 1280, h: int = 800) -> Path:
    """The preview frame of the running session: a game scene with a HUD."""
    from PyQt6.QtCore import QRectF
    from PyQt6.QtGui import QColor, QFont

    img, p = _gradient(w, h, "#3a6186", "#f0a868")
    p.setRenderHint(p.RenderHint.Antialiasing)
    p.setPen(QColor(0, 0, 0, 0))
    p.setBrush(QColor(255, 236, 190, 200))
    p.drawEllipse(int(w * 0.66), int(h * 0.2), 120, 120)
    _hills(p, w, h, "#4b3a5a", 0.62, h * 0.06)
    _hills(p, w, h, "#2c2440", 0.74, h * 0.05)
    _hills(p, w, h, "#16121f", 0.88, h * 0.03)
    p.setBrush(QColor(0, 0, 0, 110))
    p.drawRoundedRect(QRectF(32, 28, 300, 64), 10, 10)
    font = QFont("Sans Serif")
    font.setPixelSize(26)
    font.setBold(True)
    p.setFont(font)
    p.setPen(QColor("#ffffff"))
    p.drawText(QRectF(52, 28, 280, 64), 0x0081, "Example Game")
    p.end()
    path.parent.mkdir(parents=True, exist_ok=True)
    img.save(str(path))
    return path


# -- files ---------------------------------------------------------------------

def _touch(path: Path, data: bytes = b"MZ") -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    return path


def _host_steam(home: Path) -> Path:
    """A host Steam at the default location with one account, a compat tool
    and the ExampleList desktop shortcut (the takeover's source)."""
    from podstage.core import binvdf

    steam = home / ".local/share/Steam"
    (steam / "config").mkdir(parents=True)
    (steam / "config/loginusers.vdf").write_text(
        '"users"\n{\n\t"76561197960265729"\n\t{\n\t\t"AccountName"\t\t"player"\n'
        '\t\t"MostRecent"\t\t"1"\n\t}\n}\n')
    t = "\t" * 5
    (steam / "config/config.vdf").write_text(
        '"InstallConfigStore"\n{\n\t"Software"\n\t{\n\t\t"Valve"\n\t\t{\n'
        '\t\t\t"Steam"\n\t\t\t{\n\t\t\t\t"CompatToolMapping"\n\t\t\t\t{\n'
        f'{t}"{DESKTOP_APPID}"\n{t}{{\n{t}\t"name"\t\t"GE-Proton-Example"\n'
        f'{t}\t"config"\t\t""\n{t}\t"priority"\t\t"250"\n{t}}}\n'
        '\t\t\t\t}\n\t\t\t}\n\t\t}\n\t}\n}\n')
    (steam / "steamapps").mkdir(parents=True)
    (steam / "steamapps/libraryfolders.vdf").write_text(
        f'"libraryfolders"\n{{\n\t"0"\n\t{{\n\t\t"path"\t\t"{steam}"\n\t}}\n}}\n')
    (steam / "compatibilitytools.d/GE-Proton-Example").mkdir(parents=True)
    (steam / f"steamapps/compatdata/{DESKTOP_APPID}/pfx").mkdir(parents=True)
    grid = steam / "userdata/1/config/grid"
    grid.mkdir(parents=True)
    install = home / "Games/ExampleList"
    install.mkdir(parents=True)
    _touch(install / "ExampleList.exe")
    (install / "gameprefs.ini").write_text("[Display]\niSize W=1280\n")
    cover(grid / f"{DESKTOP_APPID}p.png", MODLIST[1], MODLIST[2])
    record = {"appid": DESKTOP_APPID, "AppName": MODLIST[1],
              "Exe": f'"{install}/ExampleList.exe"', "StartDir": f'"{install}/"',
              "icon": "", "LaunchOptions": "",
              "FlatpakAppID": ""}
    (steam / "userdata/1/config/shortcuts.vdf").write_bytes(
        binvdf.dumps({"shortcuts": {"0": record}}))
    return steam


def _save_conflict(sandbox: str, game_id: str, host: Path) -> None:
    """An open save conflict of ``game_id`` with three snapshots."""
    from podstage import config

    vault = config.saves_vault(sandbox, game_id)
    now = NOW
    names = ("20261213T214100Z-host-sync", "20261214T170200Z-host-conflict",
             "20261214T171000Z-sandbox-conflict")
    for name in names:
        _touch(vault / "snapshots" / name / "0/slot1.sav", b"save")
    session_side = "/home/player/Games/prefixes/sample-quest" + SAVE_SANDBOX[9:]
    (vault / "pairs.json").write_text(json.dumps([{
        "host": f"/run/podstage-saves/{game_id}/0", "sandbox": session_side,
        "host_real": str(host)}]))
    (vault / "state.json").write_text(json.dumps({"last_sync": now, "pairs": {"0": {
        "status": "conflict", "identity": [str(host), session_side],
        "conflict": {"host_snapshot": names[1], "sandbox_snapshot": names[2],
                     "host_mtime": now - 480, "sandbox_mtime": now}}}}))


def _sandbox_login(home_dir: Path, paired: list[str]) -> None:
    """A bootstrapped sandbox Steam with one login and sunshine pairings."""
    from podstage.core import provisioner, sandbox

    provisioner.stream_steamapps(home_dir).mkdir(parents=True, exist_ok=True)
    (home_dir / sandbox.LOGINUSERS).parent.mkdir(parents=True, exist_ok=True)
    (home_dir / sandbox.LOGINUSERS).write_text(
        '"users"\n{\n\t"76561197960265729"\n\t{\n\t\t"AccountName"\t\t"player"\n'
        '\t}\n}\n')
    state = home_dir / sandbox.SUNSHINE_STATE
    state.parent.mkdir(parents=True, exist_ok=True)
    state.write_text(json.dumps({"root": {"named_devices": [
        {"name": name, "uuid": f"demo-{name}"} for name in paired]}}))


def build(home: Path) -> None:
    """Config, sandbox homes, games, art, host Steam, save vault, web
    devices and the running session's state file, all below ``home``."""
    from podstage import __version__, config
    from podstage.core import runtime
    from podstage.web import auth, clientpkg

    clientpkg.DIST_DIR = home / "dist"
    art = home / ".local/share/podstage-demo-art"
    games = []
    for gid, name, kind, rel, colours in GAMES:
        target = home / "Games" / rel
        _touch(target, b"#!/bin/sh\n" if kind == "native" else b"MZ")
        g = config.GameEntry(id=gid, name=name, kind=kind, target=f"~/Games/{rel}",
                             art={"grid": str(cover(art / f"{gid}.png", name, colours))})
        if kind == "umu":
            g.prefix = f"~/Games/prefixes/{gid}"
            (home / "Games/prefixes" / gid / "drive_c").mkdir(parents=True)
            host_saves = home / "Saves/Sample Quest"
            _touch(host_saves / "slot1.sav", b"save")
            g.saves = [config.SavePair(host="~/Saves/Sample Quest", sandbox=SAVE_SANDBOX)]
            g.host_lock = "SampleQuest[.]exe"
        if gid == "example-game":
            g.autostart = True
        games.append(g)
    _host_steam(home)
    gid, name, colours = MODLIST
    games.append(config.GameEntry(
        id=gid, name=name, kind="proton",
        target="~/Games/ExampleList/ExampleList.exe", compat_tool="GE-Proton-Example",
        shared_prefix=f"~/.local/share/Steam/steamapps/compatdata/{DESKTOP_APPID}",
        mounts=["~/Games/ExampleList:rw"],
        own_files=["~/Games/ExampleList/gameprefs.ini"],
        desktop_appid=DESKTOP_APPID,
        art={"grid": str(cover(art / f"{gid}.png", name, colours))}))

    sessions = []
    for i, (name, backend, res, _) in enumerate(SANDBOXES):
        sc = config.SessionConfig(name=name, backend=backend, resolution=res,
                                  sunshine_port_base=47989 + 100 * i,
                                  games=games if name == RUNNING else games[:1])
        sessions.append(sc)
    cfg = config.AppConfig(sessions=sessions, game_dirs=["~/Games"], language="en",
                           sessions_home_root="~/.local/share/podstage/homes",
                           web=config.WebConfig(enabled=True))
    cfg.save(config.CONFIG_FILE)
    config.follow_home_root(cfg)
    pairings = {"living-room": ["laptop"], "handheld": ["handheld", "phone"]}
    for sc, (_, _, _, logged_in) in zip(sessions, SANDBOXES, strict=True):
        home_dir = sc.home_dir()
        home_dir.mkdir(parents=True, exist_ok=True)
        if logged_in:
            _sandbox_login(home_dir, pairings.get(sc.name, []))
    _save_conflict(RUNNING, "sample-quest", home / "Saves/Sample Quest")

    running = config.AppConfig.load(config.CONFIG_FILE).get(RUNNING)
    assert running is not None
    thumb = running.home_dir() / ".cache/podstage/thumb.png"
    frame(thumb)
    os.utime(thumb, (NOW, NOW))
    runtime.STATE_FILE.parent.mkdir(parents=True, exist_ok=True)
    runtime.STATE_FILE.write_text(json.dumps({
        "owner": "demo", "client": RUNNING, "backend": "sunshine",
        "started": NOW - 2520}))
    for device in DEVICES:
        TOKENS[device] = auth.redeem(auth.create_invite()["code"], device)
    package = clientpkg.FETCH_DIR / clientpkg.asset_name(__version__)
    package.parent.mkdir(parents=True, exist_ok=True)
    package.write_bytes(b"\x7fELF demo client package")
    # Sparse, so Manage -> Devices shows a release's size without the disk use.
    os.truncate(package, 101 * 2**20)


# -- clock and randomness ------------------------------------------------------

def freeze() -> None:
    """A fixed clock and seeded secrets for the rest of the process, before
    :func:`build`: invite codes, device dates and run times come out the
    same on every run. Only for this throwaway process."""
    from podstage.web import auth

    time.time = lambda: float(NOW)
    rng = random.Random(0)
    auth.secrets = SimpleNamespace(
        choice=rng.choice,
        randbelow=rng.randrange,
        token_hex=lambda n=32: rng.randbytes(n).hex(),
        token_urlsafe=lambda n=32: base64.urlsafe_b64encode(rng.randbytes(n))
        .rstrip(b"=").decode())


# -- host probes ---------------------------------------------------------------

def snapshot():
    from podstage.core import monitor

    return monitor.Snapshot(
        running=True, client_profile=RUNNING, detail="container running",
        backend="sunshine", game=monitor.ActiveGame(0, "Example Game"),
        gpu=monitor.GpuStats(name=GPU, util_pct=46, mem_used_mb=5321,
                             mem_total_mb=16376, encoder_sessions=1),
        host=monitor.HostStats(cpu_pct=17.0, mem_used_mb=11240, mem_total_mb=31980),
        perf=monitor.GamePerf(samples=120, fps=60.0))


def doctor_results(failing: str = ""):
    """Every check green (INFO where the real one is informational);
    ``failing`` names one that fails with its fix."""
    from podstage import __version__
    from podstage.core import backends
    from podstage.core.doctor import (
        GROUP_HOST,
        GROUP_STREAMING,
        GROUP_WEB,
        CheckResult,
        Status,
    )

    sun, moon = backends.SUNSHINE.name, backends.MOONSHINE.name
    rows = [
        ("podman", "podman version 5.7.0", GROUP_HOST),
        ("nvidia cdi", "/etc/cdi/nvidia.yaml", GROUP_HOST),
        ("gpu/encoder", f"{GPU}, NVENC", GROUP_HOST),
        ("udev rules", ("70-podstage-seat.rules + 71-podstage-owner.rules "
                        "(seat9 + owner DAC)"), GROUP_HOST),
        ("uinput", "/dev/uinput writable", GROUP_HOST),
        ("uhid (PS4/PS5)", "/dev/uhid accessible", GROUP_HOST),
        ("ntsync", "/dev/ntsync usable, Proton uses ntsync", GROUP_HOST),
        ("steam", "~/.local/share/Steam, 1 library", GROUP_HOST),
        ("stale images", "none", GROUP_HOST),
        ("non-Steam games", "6 ready", GROUP_HOST),
        ("mdns firewall", "mDNS allowed (auto-discovery works)", GROUP_STREAMING),
        ("stream firewall", "47989-48210 open for 3 sandboxes", GROUP_STREAMING),
        ("avahi", "avahi-publish-service present", GROUP_STREAMING),
        ("sunshine-conflict", "no always-on sunshine service", GROUP_STREAMING),
        ("image", "present: 4f2a9c81d3e0", sun),
        ("moonshine gpu", "Vulkan video encode queue present", moon),
        ("moonshine kcmp", "kcmp available", moon),
        ("moonshine sandbox", "unprivileged user namespaces allowed", moon),
        ("moonshine cuse", "/dev/cuse accessible", moon),
        ("moonshine image", "present: 9b17e0c42a55", moon),
        ("web port", "47800/tcp held by podstage-web.service", GROUP_WEB),
        ("web firewall", "47800/tcp open", GROUP_WEB),
        ("web unit", "podstage-web.service running", GROUP_WEB),
        ("web linger", "linger on: the web service starts at boot", GROUP_WEB),
        ("client package", f"{__version__} (fetched release)", GROUP_WEB),
    ]
    out = []
    for name, detail, group in rows:
        if name == failing == "mdns firewall":
            out.append(CheckResult(name, Status.WARN, "mDNS blocked, Moonlight won't "
                                   "auto-discover (add-by-IP still works)",
                                   fix="sudo firewall-cmd --permanent --add-service=mdns "
                                       "&& sudo firewall-cmd --reload", group=group))
        else:
            out.append(CheckResult(name, Status.OK, detail, group=group))
    return out


JOURNAL = (
    "podstage-runtime: compositor up (labwc, headless 1280x800@60)",
    "podstage-runtime: gamescope ready on :2",
    "podstage-runtime: sunshine listening on 47989",
    "podstage-runtime: Steam Big Picture started",
)


def install(failing: list[str]) -> None:
    """Replace the host probes; ``failing[0]``, when set, is the doctor
    check that fails. Anything not replaced here that reaches the host is
    caught by the guard in tools/screenshots.py."""
    import socket

    from podstage.core import (
        doctor,
        games,
        monitor,
        runtime,
        sandbox,
        steam,
        sunshine_api,
    )
    from podstage.core.actions import play
    from podstage.core.session import Session
    from podstage.web import routes_core, routes_play, service

    # The address a device on the LAN uses, not the loopback the pages are
    # rendered through.
    routes_core.host_port = routes_play.host_port = lambda req: f"{ADDRESS}:47800"
    socket.gethostname = lambda: HOST
    # The Deck's os-release, not the generating machine's (the assistant's
    # default device name comes from it).
    from podstage.client import setup as client_setup
    os_release = Path(os.environ["HOME"]) / ".fixture-os-release"
    os_release.write_text('ID=steamos\nNAME="SteamOS"\n')
    client_setup.OS_RELEASE = os_release
    steam.pgrep_steam = lambda: ""
    runtime._container_running = lambda *a, **k: True
    runtime.image_exists = lambda image: True
    runtime.image_is_stale = lambda *a, **k: False
    runtime.gpu_vendor = lambda: "nvidia"
    runtime.lan_ips = lambda: [ADDRESS]
    monitor.snapshot = snapshot
    doctor.run_all = lambda: doctor_results(failing[0] if failing else "")
    games.host_lock_hits = lambda *a, **k: []
    sizes = {"living-room": 9.6, "handheld": 14.2, "guest": 1.1}
    sandbox.size_bytes = lambda path: int(sizes.get(Path(path).name, 1) * (1 << 30))
    sandbox.overlay_size_bytes = lambda path: int(0.4 * (1 << 30))
    Session.seat_rule_refusal = lambda self: None
    sunshine_api.pending_pairings = lambda *a, **k: []
    sunshine_api.get_config = lambda *a, **k: {}
    service.is_active = lambda: True
    service.linger = lambda: True
    play._run_journal = lambda args: "\n".join(
        json.dumps({"__REALTIME_TIMESTAMP": str(int((NOW - 60 + i) * 1e6)),
                    "MESSAGE": line, "__CURSOR": f"c{i}"})
        for i, line in enumerate(JOURNAL))
