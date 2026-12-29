"""Steam fixture texts shared by the Steam-side areas: config.vdf with a
CompatToolMapping block, loginusers.vdf, libraryfolders.vdf and app
manifests, in the layout Steam writes them (tabs, LF)."""

from __future__ import annotations

from fixtures import FIX

HOST_HOME = f"{FIX}/home/player1"
HOST_STEAM = f"{HOST_HOME}/.local/share/Steam"
SANDBOX = f"{FIX}/sessions/stream-a"
SB_STEAM = f"{SANDBOX}/.local/share/Steam"
ACCOUNT = 12345678
STEAM_ID = 76561197960265728 + ACCOUNT


def entry(app: str, tool: str, priority: str = "250", depth: int = 5) -> str:
    t = "\t" * depth
    return (f'{t}"{app}"\n{t}{{\n{t}\t"name"\t\t"{tool}"\n{t}\t"config"\t\t""\n'
            f'{t}\t"priority"\t\t"{priority}"\n{t}}}\n')


def block(entries: list[tuple[str, str, str]], depth: int = 4) -> str:
    t = "\t" * depth
    body = "".join(entry(a, tool, p, depth + 1) for a, tool, p in entries)
    return f'{t}"CompatToolMapping"\n{t}{{\n{body}{t}}}\n'


def config_vdf(compat: str = "", before: str = "", after: str = "") -> str:
    """A config.vdf; ``compat`` (a :func:`block`) sits inside ``Steam``
    between ``before`` and ``after`` (both at depth 4)."""
    return ('"InstallConfigStore"\n{\n\t"Software"\n\t{\n\t\t"Valve"\n\t\t{\n'
            '\t\t\t"Steam"\n\t\t\t{\n'
            '\t\t\t\t"AutoUpdateWindowEnabled"\t\t"0"\n'
            f"{before}{compat}{after}"
            '\t\t\t}\n\t\t}\n\t}\n'
            '\t"Music"\n\t{\n\t\t"CrawlSteamInstallFolders"\t\t"1"\n\t}\n}\n')


def loginusers(most_recent: bool = True) -> str:
    return ('"users"\n{\n'
            f'\t"{STEAM_ID}"\n\t{{\n\t\t"AccountName"\t\t"player1"\n'
            '\t\t"PersonaName"\t\t"player1"\n'
            f'\t\t"MostRecent"\t\t"{1 if most_recent else 0}"\n\t}}\n}}\n')


def libraryfolders(paths: list[str]) -> str:
    rows = "".join(f'\t"{i}"\n\t{{\n\t\t"path"\t\t"{p}"\n\t\t"label"\t\t""\n\t}}\n'
                   for i, p in enumerate(paths))
    return f'"libraryfolders"\n{{\n{rows}}}\n'


def manifest(app: int, name: str, installdir: str, buildid: int, flags: int = 4,
             depots: dict[str, str] | None = None) -> str:
    dep = ""
    if depots:
        dep = '\t"InstalledDepots"\n\t{\n' + "".join(
            f'\t\t"{d}"\n\t\t{{\n\t\t\t"manifest"\t\t"{m}"\n\t\t\t"size"\t\t"1024"\n\t\t}}\n'
            for d, m in depots.items()) + "\t}\n"
    return ('"AppState"\n{\n'
            f'\t"appid"\t\t"{app}"\n\t"Universe"\t\t"1"\n\t"name"\t\t"{name}"\n'
            f'\t"StateFlags"\t\t"{flags}"\n\t"installdir"\t\t"{installdir}"\n'
            f'\t"buildid"\t\t"{buildid}"\n{dep}}}\n')
