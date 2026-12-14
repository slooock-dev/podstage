from pathlib import Path

import pytest

from podstage import config
from podstage.core import provisioner


@pytest.fixture(autouse=True)
def _tmp_overlay_root(tmp_path, monkeypatch):
    """Upper purges resolve against DATA_DIR; keep them off the real one."""
    monkeypatch.setattr(config, "DATA_DIR", tmp_path / "data")


def _make_manifest(steamapps: Path, app_id: int, installdir: str, name: str,
                   buildid: int = 10) -> None:
    (steamapps / "common" / installdir).mkdir(parents=True, exist_ok=True)
    (steamapps / f"appmanifest_{app_id}.acf").write_text(
        '"AppState"\n{\n'
        f'\t"appid"\t\t"{app_id}"\n'
        f'\t"name"\t\t"{name}"\n'
        f'\t"installdir"\t\t"{installdir}"\n'
        f'\t"buildid"\t\t"{buildid}"\n'
        '\t"StateFlags"\t\t"4"\n}\n'
    )


@pytest.fixture
def main_steam(tmp_path: Path) -> Path:
    root = tmp_path / "Steam"
    steamapps = root / "steamapps"
    steamapps.mkdir(parents=True)
    (steamapps / "libraryfolders.vdf").write_text(
        f'"libraryfolders"\n{{\n\t"0"\n\t{{\n\t\t"path"\t\t"{root}"\n\t}}\n}}\n'
    )
    _make_manifest(steamapps, 1623730, "Palworld", "Palworld")
    _make_manifest(steamapps, 2805730, "Proton 9.0 (Beta)", "Proton 9.0")
    return root


def test_find_app(main_steam: Path):
    app = provisioner.find_app(1623730, main_steam)
    assert app is not None
    assert app.installdir == "Palworld"
    assert app.common_path.exists()


def test_find_app_missing(main_steam: Path):
    assert provisioner.find_app(999999, main_steam) is None


def test_ensure_app_requires_bootstrap(main_steam: Path, tmp_path: Path):
    stream_home = tmp_path / "home"
    with pytest.raises(RuntimeError, match="not bootstrapped"):
        provisioner.ensure_app(1623730, stream_home, steam_root=main_steam)


def test_ensure_app_shares_files_and_separates_prefix(main_steam: Path, tmp_path: Path):
    stream_home = tmp_path / "home"
    target = provisioner.stream_steamapps(stream_home)
    target.mkdir(parents=True)  # simulate bootstrapped Steam

    res = provisioner.ensure_app(1623730, stream_home, steam_root=main_steam)

    link = target / "common" / "Palworld"
    assert link.is_symlink()
    assert link.resolve() == (main_steam / "steamapps/common/Palworld").resolve()
    assert (target / "appmanifest_1623730.acf").exists()
    assert res.compatdata == target / "compatdata" / "1623730"
    assert res.compatdata.is_dir()
    # Proton compat tool was shared too.
    assert "Proton 9.0 (Beta)" in res.shared_tools
    assert (target / "common" / "Proton 9.0 (Beta)").is_symlink()


def test_share_keeps_newer_sandbox_manifest(main_steam: Path, tmp_path: Path):
    """The sandbox Steam updates shared games itself and bumps ITS manifest;
    re-provisioning must not revert that (it would re-trigger the same update
    on every container start)."""
    stream_home = tmp_path / "home"
    target = provisioner.stream_steamapps(stream_home)
    target.mkdir(parents=True)
    provisioner.ensure_app(1623730, stream_home, steam_root=main_steam)
    dst = target / "appmanifest_1623730.acf"

    # Sandbox Steam applied an update: its buildid is now ahead of the host's.
    dst.write_text(dst.read_text().replace('"buildid"\t\t"10"', '"buildid"\t\t"11"'))
    provisioner.ensure_app(1623730, stream_home, steam_root=main_steam)
    assert '"buildid"\t\t"11"' in dst.read_text()  # kept, not reverted

    # Host updated past the sandbox: the newer host manifest is copied in.
    _make_manifest(main_steam / "steamapps", 1623730, "Palworld", "Palworld",
                   buildid=12)
    provisioner.ensure_app(1623730, stream_home, steam_root=main_steam)
    assert '"buildid"\t\t"12"' in dst.read_text()


def test_host_update_purges_stale_overlay_upper(main_steam: Path, tmp_path: Path,
                                                monkeypatch):
    """Once the host updates an app past the sandbox's state, the sandbox's
    overlay upper for that app is stale — and would SHADOW the newer host
    files forever. Provisioning must purge it."""
    from podstage import config
    monkeypatch.setattr(config, "DATA_DIR", tmp_path / "data")
    stream_home = tmp_path / "home"
    target = provisioner.stream_steamapps(stream_home)
    target.mkdir(parents=True)
    provisioner.ensure_app(1623730, stream_home, steam_root=main_steam)

    # Sandbox Steam applied an update: files in its overlay upper, buildid bumped.
    upper, _ = config.overlay_dirs(stream_home, main_steam / "steamapps")
    staged = upper / "common" / "Palworld" / "patched.pak"
    staged.parent.mkdir(parents=True)
    staged.write_text("sandbox update")
    dst = target / "appmanifest_1623730.acf"
    dst.write_text(dst.read_text().replace('"buildid"\t\t"10"', '"buildid"\t\t"11"'))

    # Host still behind → the sandbox's upper is current and must stay.
    provisioner.ensure_app(1623730, stream_home, steam_root=main_steam)
    assert staged.exists()

    # Host overtakes → upper purged, newer host manifest copied in.
    _make_manifest(main_steam / "steamapps", 1623730, "Palworld", "Palworld",
                   buildid=12)
    provisioner.ensure_app(1623730, stream_home, steam_root=main_steam)
    assert not staged.exists()
    assert '"buildid"\t\t"12"' in dst.read_text()


def test_ensure_compat_default_inserts_global_mapping(tmp_path: Path):
    cfg = tmp_path / "home/.local/share/Steam/config/config.vdf"
    cfg.parent.mkdir(parents=True)
    cfg.write_text(
        '"InstallConfigStore"\n{\n\t"Software"\n\t{\n\t\t"Valve"\n\t\t{\n'
        '\t\t\t"Steam"\n\t\t\t{\n'
        '\t\t\t\t"AutoUpdateWindowEnabled"\t\t"0"\n'
        "\t\t\t}\n\t\t}\n\t}\n}\n"
    )

    assert provisioner.ensure_compat_default(tmp_path / "home") is True
    text = cfg.read_text()
    assert '"CompatToolMapping"' in text
    assert '"proton_experimental"' in text
    assert text.index("CompatToolMapping") < text.index("AutoUpdateWindowEnabled")
    # Idempotent: a second call must not duplicate the section.
    assert provisioner.ensure_compat_default(tmp_path / "home") is False
    assert text == cfg.read_text()


def test_ensure_compat_default_missing_config(tmp_path: Path):
    assert provisioner.ensure_compat_default(tmp_path / "home") is False


def test_mirror_compat_mappings_copies_host_block(main_steam: Path, tmp_path: Path):
    host_cfg = main_steam / "config/config.vdf"
    host_cfg.parent.mkdir(parents=True)
    host_cfg.write_text(
        '"InstallConfigStore"\n{\n\t"Software"\n\t{\n\t\t"Valve"\n\t\t{\n'
        '\t\t\t"Steam"\n\t\t\t{\n'
        '\t\t\t\t"CompatToolMapping"\n\t\t\t\t{\n'
        '\t\t\t\t\t"0"\n\t\t\t\t\t{\n\t\t\t\t\t\t"name"\t\t"proton_experimental"\n\t\t\t\t\t}\n'
        '\t\t\t\t\t"1623730"\n\t\t\t\t\t{\n\t\t\t\t\t\t"name"\t\t"Proton-GE Latest"\n\t\t\t\t\t}\n'
        "\t\t\t\t}\n"
        "\t\t\t}\n\t\t}\n\t}\n}\n"
    )
    sandbox_cfg = tmp_path / "home/.local/share/Steam/config/config.vdf"
    sandbox_cfg.parent.mkdir(parents=True)
    sandbox_cfg.write_text(
        '"InstallConfigStore"\n{\n\t"Software"\n\t{\n\t\t"Valve"\n\t\t{\n'
        '\t\t\t"Steam"\n\t\t\t{\n'
        '\t\t\t\t"AutoUpdateWindowEnabled"\t\t"0"\n'
        "\t\t\t}\n\t\t}\n\t}\n}\n"
    )

    # The custom tool has to exist in the sandbox to be mirrored at all.
    tools = tmp_path / "home/.local/share/Steam/compatibilitytools.d"
    tools.mkdir(parents=True)
    (tools / "Proton-GE Latest").mkdir()

    first = provisioner.mirror_compat_mappings(tmp_path / "home", main_steam)
    assert (first.changed, first.dropped) == (True, [])
    text = sandbox_cfg.read_text()
    assert '"Proton-GE Latest"' in text
    assert text.index("CompatToolMapping") < text.index("AutoUpdateWindowEnabled")
    # Second run: nothing to change.
    assert provisioner.mirror_compat_mappings(tmp_path / "home", main_steam).changed is False
    # Host mapping changes propagate while the session left the entry alone.
    host_cfg.write_text(host_cfg.read_text().replace("Proton-GE Latest", "GE-Proton99"))
    second = provisioner.mirror_compat_mappings(tmp_path / "home", main_steam)
    assert (second.changed, second.dropped) == (True, ["GE-Proton99"])
    sandbox = sandbox_cfg.read_text()
    # Installed nowhere, so dropped instead of mirrored: Steam would otherwise
    # exec the game's Windows binary directly.
    assert "GE-Proton99" not in sandbox
    assert '"1623730"' not in sandbox
    assert '"proton_experimental"' in sandbox   # Steam's own name stays


def _block(*entries: tuple[str, str]) -> str:
    body = "".join(f'\n\t\t\t\t\t"{app}"\n\t\t\t\t\t{{\n\t\t\t\t\t\t"name"\t\t"{tool}"'
                   f"\n\t\t\t\t\t}}" for app, tool in entries)
    return '"CompatToolMapping"\n\t\t\t\t{' + body + "\n\t\t\t\t}"


def test_merge_compat_mappings_lets_the_session_win():
    """A sandbox entry differing from the baseline was set in the streamed
    session and stays, including against a host that changed the same entry.
    An untouched entry follows the host, which is how a desktop change still
    arrives."""
    base = _block(("11", "GE-Proton10-34"), ("22", "proton_experimental"))
    host = _block(("11", "GE-Proton11-3"), ("22", "proton_experimental"))
    # 11 set in the session, 22 untouched, 33 added there.
    sandbox = _block(("11", "GE-Proton10-14"), ("22", "proton_experimental"),
                     ("33", "GE-Proton11-1"))

    merged, kept = provisioner.merge_compat_mappings(host, sandbox, base)
    assert kept == 2                          # the changed one and the added one
    assert '"GE-Proton10-14"' in merged       # session choice beats the host
    assert '"GE-Proton11-3"' not in merged
    assert '"33"' in merged and '"GE-Proton11-1"' in merged
    assert merged.count('"22"') == 1

    # Host-only change with the session untouched: the host value arrives.
    merged, kept = provisioner.merge_compat_mappings(host, base, base)
    assert (kept, '"GE-Proton11-3"' in merged) == (0, True)


def test_merge_compat_mappings_keeps_a_session_deletion():
    """Removing the mapping in the session is a choice like any other."""
    base = _block(("11", "GE-Proton10-34"))
    merged, kept = provisioner.merge_compat_mappings(base, _block(), base)
    assert kept == 1
    assert '"11"' not in merged and merged.strip().endswith("}")


def test_merge_compat_mappings_without_baseline_keeps_the_sandbox():
    """A sandbox from before the baseline existed: nothing says whether its
    entries are session choices or an old mirror, so they are treated as
    choices rather than silently overwritten."""
    host = _block(("11", "GE-Proton11-3"))
    sandbox = _block(("11", "GE-Proton10-14"))
    merged, kept = provisioner.merge_compat_mappings(host, sandbox, "")
    assert (kept, '"GE-Proton10-14"' in merged) == (1, True)


def test_drop_unusable_mappings_keeps_steam_own_tools():
    """Steam resolves its own snake_case names itself, so they never drop; a
    custom tool is usable only when the sandbox has the directory."""
    block = (
        '"CompatToolMapping"\n{\n'
        '\t"0"\n\t{\n\t\t"name"\t\t"proton_experimental"\n\t}\n'
        '\t"7"\n\t{\n\t\t"name"\t\t"steamlinuxruntime_sniper"\n\t}\n'
        '\t"11"\n\t{\n\t\t"name"\t\t"GE-Proton10-34"\n\t}\n'
        '\t"13"\n\t{\n\t\t"name"\t\t"GE-Proton10-17"\n\t}\n'
        '\t"17"\n\t{\n\t\t"name"\t\t"proton-cachyos-10.0-x86_64_v4"\n\t}\n'
        "}\n"
    )
    kept, dropped = provisioner.drop_unusable_mappings(block, {"GE-Proton10-34"})
    assert dropped == ["GE-Proton10-17", "proton-cachyos-10.0-x86_64_v4"]
    assert '"proton_experimental"' in kept and '"steamlinuxruntime_sniper"' in kept
    assert '"GE-Proton10-34"' in kept
    assert '"13"' not in kept and '"17"' not in kept


def test_share_custom_compat_tools_links_resolved_root(main_steam: Path, tmp_path: Path):
    tools = main_steam / "compatibilitytools.d"
    (tools / "GE-Proton10-29").mkdir(parents=True)
    stream_home = tmp_path / "home"

    shared = provisioner.share_custom_compat_tools(stream_home, main_steam)

    assert shared == ["GE-Proton10-29"]
    link = stream_home / ".local/share/Steam/compatibilitytools.d/GE-Proton10-29"
    import os
    assert os.readlink(link) == str(tools / "GE-Proton10-29")
    # Idempotent.
    assert provisioner.share_custom_compat_tools(stream_home, main_steam) == ["GE-Proton10-29"]


def test_share_custom_compat_tools_repairs_alias_links(main_steam: Path, tmp_path: Path):
    """A link spelled via an alias of the steam root (e.g. /home vs /var/home)
    resolves on the host but dangles in the container — it must be rewritten
    to the resolved spelling."""
    import os

    tools = main_steam / "compatibilitytools.d"
    (tools / "GE-Proton10-29").mkdir(parents=True)
    alias = tmp_path / "alias-root"
    alias.symlink_to(main_steam)

    stream_home = tmp_path / "home"
    dst = stream_home / ".local/share/Steam/compatibilitytools.d"
    dst.mkdir(parents=True)
    stale = dst / "GE-Proton10-29"
    stale.symlink_to(alias / "compatibilitytools.d/GE-Proton10-29")
    assert stale.resolve() == (tools / "GE-Proton10-29").resolve()  # host view: fine

    shared = provisioner.share_custom_compat_tools(stream_home, main_steam)

    assert shared == ["GE-Proton10-29"]
    assert os.readlink(stale) == str(tools / "GE-Proton10-29")


# -- orphaned download staging ---------------------------------------------


def _sandbox_manifest(target: Path, app_id: int, state_flags: int) -> None:
    (target / f"appmanifest_{app_id}.acf").write_text(
        '"AppState"\n{\n'
        f'\t"appid"\t\t"{app_id}"\n'
        f'\t"StateFlags"\t\t"{state_flags}"\n}}\n'
    )


def _staging(target: Path, app_id: int, size: int = 2048) -> Path:
    d = target / "downloading" / str(app_id)
    d.mkdir(parents=True)
    (d / "chunk.bin").write_bytes(b"x" * size)
    return d


def test_purge_orphan_downloads_drops_staging_without_manifest(tmp_path: Path):
    target = provisioner.stream_steamapps(tmp_path / "home")
    target.mkdir(parents=True)
    stale = _staging(target, 1643320)

    assert provisioner.purge_orphan_downloads(tmp_path / "home") == 1
    assert not stale.exists()


def test_purge_orphan_downloads_drops_staging_of_installed_app(tmp_path: Path):
    target = provisioner.stream_steamapps(tmp_path / "home")
    target.mkdir(parents=True)
    _sandbox_manifest(target, 1643320, 4)  # FullyInstalled, nothing pending
    stale = _staging(target, 1643320)

    assert provisioner.purge_orphan_downloads(tmp_path / "home") == 1
    assert not stale.exists()


@pytest.mark.parametrize("flags", [
    4 | 2,     # UpdateRequired
    4 | 256,   # UpdateRunning
    4 | 512,   # UpdatePaused
    4 | 1024,  # UpdateStarted
])
def test_purge_orphan_downloads_keeps_staging_of_pending_update(tmp_path: Path,
                                                                flags: int):
    target = provisioner.stream_steamapps(tmp_path / "home")
    target.mkdir(parents=True)
    _sandbox_manifest(target, 1643320, flags)
    live = _staging(target, 1643320)

    assert provisioner.purge_orphan_downloads(tmp_path / "home") == 0
    assert live.exists()


def test_purge_orphan_downloads_keeps_staging_of_uninstalled_app(tmp_path: Path):
    """StateFlags without FullyInstalled: a first install is still in flight."""
    target = provisioner.stream_steamapps(tmp_path / "home")
    target.mkdir(parents=True)
    _sandbox_manifest(target, 1643320, 1026)  # Uninstalled|UpdateRequired|Started
    live = _staging(target, 1643320)

    assert provisioner.purge_orphan_downloads(tmp_path / "home") == 0
    assert live.exists()


def test_purge_orphan_downloads_ignores_loose_files(tmp_path: Path):
    """Only staging DIRECTORIES are swept; the loose delta/patch files carry
    no appid that can be mapped back to a manifest."""
    target = provisioner.stream_steamapps(tmp_path / "home")
    target.mkdir(parents=True)
    (target / "downloading").mkdir()
    loose = target / "downloading" / "depot_1466062_240.delta"
    loose.write_bytes(b"x" * 16)

    assert provisioner.purge_orphan_downloads(tmp_path / "home") == 0
    assert loose.exists()


def test_purge_orphan_downloads_without_downloading_dir(tmp_path: Path):
    target = provisioner.stream_steamapps(tmp_path / "home")
    target.mkdir(parents=True)

    assert provisioner.purge_orphan_downloads(tmp_path / "home") == 0


def test_purge_orphan_downloads_leaves_the_rest_of_the_library(tmp_path: Path):
    target = provisioner.stream_steamapps(tmp_path / "home")
    (target / "compatdata" / "1643320").mkdir(parents=True)
    (target / "common").mkdir()
    _staging(target, 1643320)

    provisioner.purge_orphan_downloads(tmp_path / "home")

    assert (target / "compatdata" / "1643320").exists()
    assert (target / "common").exists()


def test_ensure_all_reports_purged_orphan_downloads(main_steam: Path, tmp_path: Path):
    stream_home = tmp_path / "home"
    target = provisioner.stream_steamapps(stream_home)
    target.mkdir(parents=True)
    _staging(target, 999999)

    res = provisioner.ensure_all(stream_home, steam_root=main_steam)

    assert res.orphan_downloads_purged == 1


def _bootstrapped(main_steam: Path, tmp_path: Path) -> tuple[Path, Path]:
    stream_home = tmp_path / "home"
    target = provisioner.stream_steamapps(stream_home)
    target.mkdir(parents=True)
    provisioner.ensure_all(stream_home, steam_root=main_steam)
    return stream_home, target


def _uninstall_on_host(main_steam: Path, app_id: int, installdir: str,
                       leftover: bool = False) -> None:
    steamapps = main_steam / "steamapps"
    (steamapps / f"appmanifest_{app_id}.acf").unlink()
    common = steamapps / "common" / installdir
    for f in common.iterdir():
        f.unlink()
    if not leftover:
        common.rmdir()


@pytest.mark.parametrize("leftover", [False, True])
def test_ensure_all_retracts_games_the_host_uninstalled(main_steam: Path,
                                                        tmp_path: Path,
                                                        leftover: bool):
    """A shared game the host no longer has keeps its copied manifest in the
    sandbox, so the sandbox Steam re-downloads it into the host library. Host
    Steam may leave the empty install dir behind, which does not count."""
    stream_home, target = _bootstrapped(main_steam, tmp_path)
    (target / "compatdata" / "1623730" / "pfx").mkdir(parents=True)
    staging = _staging(target, 1623730)

    _uninstall_on_host(main_steam, 1623730, "Palworld", leftover=leftover)
    res = provisioner.ensure_all(stream_home, steam_root=main_steam)

    assert not (target / "appmanifest_1623730.acf").exists()
    assert not (target / "common" / "Palworld").is_symlink()
    assert not staging.exists()
    assert (target / "compatdata" / "1623730" / "pfx").is_dir()  # saves stay
    assert res.retracted == ["Palworld"]


def test_ensure_all_retracts_compat_tools_the_host_uninstalled(main_steam: Path,
                                                               tmp_path: Path):
    stream_home, target = _bootstrapped(main_steam, tmp_path)

    _uninstall_on_host(main_steam, 2805730, "Proton 9.0 (Beta)")
    provisioner.ensure_all(stream_home, steam_root=main_steam)

    assert not (target / "appmanifest_2805730.acf").exists()
    assert not (target / "common" / "Proton 9.0 (Beta)").is_symlink()


def test_ensure_all_keeps_apps_installed_in_the_sandbox(main_steam: Path,
                                                        tmp_path: Path):
    """Steam installs into a real directory, never a symlink: an app the
    sandbox installed itself is not the provisioner's to remove."""
    stream_home, target = _bootstrapped(main_steam, tmp_path)
    _make_manifest(target, 4628710, "Proton 11.0", "Proton 11.0")
    (target / "common" / "Proton 11.0" / "proton").write_text("x")

    res = provisioner.ensure_all(stream_home, steam_root=main_steam)

    assert (target / "appmanifest_4628710.acf").exists()
    assert (target / "common" / "Proton 11.0" / "proton").exists()
    assert res.retracted == []


def test_ensure_all_keeps_shared_games_outside_the_app_filter(main_steam: Path,
                                                              tmp_path: Path):
    """The profile's app filter limits what gets shared, not what the host
    has: a previously shared game the host still has stays."""
    stream_home, target = _bootstrapped(main_steam, tmp_path)

    provisioner.ensure_all(stream_home, steam_root=main_steam, app_ids=[999])

    assert (target / "appmanifest_1623730.acf").exists()
    assert (target / "common" / "Palworld").is_symlink()


def _with_depot(manifest: Path, gid: str, flags: int = 4) -> None:
    text = manifest.read_text().rstrip().removesuffix("}")
    text = text.replace('"StateFlags"\t\t"4"', f'"StateFlags"\t\t"{flags}"')
    manifest.write_text(
        text + '\t"InstalledDepots"\n\t{\n\t\t"1716751"\n\t\t{\n'
        f'\t\t\t"manifest"\t\t"{gid}"\n\t\t\t"size"\t\t"1"\n\t\t}}\n\t}}\n}}\n')


def test_host_depot_update_without_buildid_reaches_the_sandbox(
        main_steam: Path, tmp_path: Path):
    """A depot from another app (Ubisoft Connect, depotfromapp) updates
    without the game's buildid moving. The sandbox copy keeps the old depot
    manifest, Steam flags it UpdateRequired and downloads what the host
    already has, on every host-side update of that depot."""
    stream_home, target = _bootstrapped(main_steam, tmp_path)
    host = main_steam / "steamapps" / "appmanifest_1623730.acf"
    dst = target / "appmanifest_1623730.acf"
    _with_depot(dst, "111", flags=6)           # sandbox: behind, update pending
    _with_depot(host, "222")                   # host: same buildid, newer depot
    upper, _ = config.overlay_dirs(stream_home, main_steam / "steamapps")
    partial = upper / "common" / "Palworld" / "half.pak"
    partial.parent.mkdir(parents=True)
    partial.write_text("partial sandbox update")

    res = provisioner.ensure_all(stream_home, steam_root=main_steam)

    assert '"manifest"\t\t"222"' in dst.read_text()
    assert '"StateFlags"\t\t"4"' in dst.read_text()
    assert not partial.exists()
    assert res.stale_uppers_purged == 1


@pytest.mark.parametrize("sandbox_flags,host_flags", [
    (4, 4),   # sandbox current: it may have updated the depot itself
    (6, 6),   # host is behind as well: nothing better to copy
])
def test_depot_difference_alone_keeps_the_sandbox_manifest(
        main_steam: Path, tmp_path: Path, sandbox_flags: int, host_flags: int):
    stream_home, target = _bootstrapped(main_steam, tmp_path)
    dst = target / "appmanifest_1623730.acf"
    _with_depot(dst, "111", flags=sandbox_flags)
    _with_depot(main_steam / "steamapps" / "appmanifest_1623730.acf", "222",
                flags=host_flags)

    provisioner.ensure_all(stream_home, steam_root=main_steam)

    assert '"manifest"\t\t"111"' in dst.read_text()
