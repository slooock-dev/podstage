import json
import os
import threading

import pytest

from podstage.core import savesync


@pytest.fixture
def env(tmp_path):
    host, sandbox, vault = tmp_path / "host", tmp_path / "sandbox", tmp_path / "vault"
    vault.mkdir()
    (vault / "pairs.json").write_text(
        json.dumps([{"host": str(host), "sandbox": str(sandbox)}])
    )
    return host, sandbox, vault


def write(path, text, mtime=None):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    if mtime is not None:
        os.utime(path, ns=(mtime, mtime))


def bump(path, text):
    """Change content and give the file a distinct mtime."""
    write(path, text)
    st = path.stat()
    os.utime(path, ns=(st.st_mtime_ns + 5_000_000_000, st.st_mtime_ns + 5_000_000_000))


def snaps(vault):
    d = vault / "snapshots"
    return sorted(p.name for p in d.iterdir()) if d.is_dir() else []


def synced(env):
    host, sandbox, vault = env
    write(host / "a.sav", "one")
    savesync.pre(vault, 1, "SomeGame")
    savesync.post(vault)
    return host, sandbox, vault


def test_first_sync_copies_the_non_empty_side(env):
    host, sandbox, vault = env
    write(host / "a.sav", "one")
    savesync.pre(vault, 1, "SomeGame")
    assert (sandbox / "a.sav").read_text() == "one"
    assert savesync.status(vault)["status"] == "synced"


def test_first_sync_both_differ_is_conflict(env):
    host, sandbox, vault = env
    write(host / "a.sav", "host")
    write(sandbox / "a.sav", "sandbox")
    savesync.pre(vault, 1, "SomeGame")
    assert savesync.status(vault)["status"] == "conflict"
    assert (host / "a.sav").read_text() == "host"
    assert (sandbox / "a.sav").read_text() == "sandbox"


def test_pre_pulls_host_change_with_snapshot(env):
    host, sandbox, vault = synced(env)
    bump(host / "a.sav", "two")
    savesync.pre(vault, 1, "SomeGame")
    assert (sandbox / "a.sav").read_text() == "two"
    [name] = [n for n in snaps(vault) if "-sandbox-" in n]
    assert (vault / "snapshots" / name / "0" / "a.sav").read_text() == "one"


def test_pre_pushes_missed_post(env):
    host, sandbox, vault = synced(env)
    bump(sandbox / "a.sav", "two")
    savesync.pre(vault, 1, "SomeGame")
    assert (host / "a.sav").read_text() == "two"
    assert any("-host-" in n for n in snaps(vault))


def test_post_pushes_and_detects_parallel_play(env):
    host, sandbox, vault = env
    write(host / "a.sav", "one")
    savesync.pre(vault, 1, "SomeGame")
    bump(sandbox / "a.sav", "sandbox")
    savesync.post(vault)
    assert (host / "a.sav").read_text() == "sandbox"
    savesync.pre(vault, 1, "SomeGame")
    bump(sandbox / "a.sav", "sandbox2")
    bump(host / "a.sav", "host2")
    savesync.post(vault)
    st = savesync.status(vault)
    assert st["status"] == "conflict"
    assert (host / "a.sav").read_text() == "host2"
    assert (sandbox / "a.sav").read_text() == "sandbox2"
    c = st["conflicts"]["0"]
    assert (vault / "snapshots" / c["host_snapshot"] / "0" / "a.sav").read_text() == "host2"
    assert (vault / "snapshots" / c["sandbox_snapshot"] / "0" / "a.sav").read_text() == "sandbox2"
    assert c["host_mtime"] and c["sandbox_mtime"]
    assert st["running"] is None


def test_open_conflict_pre_changes_nothing(env):
    host, sandbox, vault = env
    write(host / "a.sav", "host")
    write(sandbox / "a.sav", "sandbox")
    savesync.pre(vault, 1, "SomeGame")
    before = snaps(vault)
    lines = savesync.pre(vault, 2, "SomeGame")
    assert (host / "a.sav").read_text() == "host"
    assert (sandbox / "a.sav").read_text() == "sandbox"
    assert snaps(vault) == before
    assert any("conflict open" in ln for ln in lines)
    assert savesync.status(vault)["running"]["pid"] == 2


def test_mirror_deletes_extra_files_after_snapshot(env):
    host, sandbox, vault = synced(env)
    write(sandbox / "sub" / "extra.sav", "x")
    write(sandbox / "a.sav", "one", mtime=(sandbox / "a.sav").stat().st_mtime_ns)
    bump(host / "a.sav", "two")
    savesync.pre(vault, 1, "SomeGame")
    savesync.post(vault)  # game ended: resolve refuses while it runs
    # sandbox changed too (extra file) and host changed: conflict, nothing deleted
    assert (sandbox / "sub" / "extra.sav").exists()
    savesync.resolve(vault, "host")
    assert not (sandbox / "sub").exists()
    assert (sandbox / "a.sav").read_text() == "two"
    [name] = [n for n in snaps(vault) if n.endswith("-sandbox-sync")]
    assert (vault / "snapshots" / name / "0" / "sub" / "extra.sav").exists()


def test_symlinks_are_skipped_and_logged(env):
    host, sandbox, vault = env
    write(host / "a.sav", "one")
    os.symlink(host / "a.sav", host / "link.sav")
    lines = savesync.pre(vault, 1, "SomeGame")
    assert not (sandbox / "link.sav").exists()
    assert any("link.sav" in ln for ln in lines)
    assert "link.sav" in (vault / "log.txt").read_text()


def test_retention_keeps_ten_and_conflict_snapshots(env):
    host, sandbox, vault = synced(env)
    for i in range(12):
        bump(host / "a.sav", f"v{i}")
        savesync.pre(vault, 1, "SomeGame")
    assert len(snaps(vault)) == 10
    bump(host / "a.sav", "h")
    bump(sandbox / "a.sav", "s")
    savesync.pre(vault, 1, "SomeGame")
    assert savesync.status(vault)["status"] == "conflict"
    held = savesync.status(vault)["conflicts"]["0"]
    for i in range(12):
        savesync.pre(vault, 1, "SomeGame")
        savesync.request(vault, "host")
    assert held["host_snapshot"] in snaps(vault)
    assert held["sandbox_snapshot"] in snaps(vault)
    assert len(snaps(vault)) == 12


def conflicted(env):
    host, sandbox, vault = env
    write(host / "a.sav", "host")
    write(sandbox / "a.sav", "sandbox")
    savesync.pre(vault, 1, "SomeGame")
    savesync.post(vault)  # game ended: resolve refuses while it runs
    return host, sandbox, vault


def test_resolve_keep_host(env):
    host, sandbox, vault = conflicted(env)
    savesync.request(vault, "host")
    assert savesync.status(vault)["pending_resolution"] == "host"
    savesync.resolve(vault, "host")
    assert (host / "a.sav").read_text() == "host"
    assert (sandbox / "a.sav").read_text() == "host"
    st = savesync.status(vault)
    assert st["status"] == "synced" and st["pending_resolution"] is None
    assert any(n.endswith("-sandbox-sync") for n in snaps(vault))


def test_resolve_keep_sandbox(env):
    host, sandbox, vault = conflicted(env)
    savesync.resolve(vault, "sandbox")
    assert (host / "a.sav").read_text() == "sandbox"
    assert (sandbox / "a.sav").read_text() == "sandbox"
    assert savesync.status(vault)["status"] == "synced"
    assert any(n.endswith("-host-sync") for n in snaps(vault))


def test_restore_snapshots_current_state_first(env):
    host, sandbox, vault = synced(env)
    bump(host / "a.sav", "two")
    savesync.pre(vault, 1, "SomeGame")
    savesync.post(vault)
    [name] = [n for n in snaps(vault) if "-sandbox-" in n]
    savesync.restore(vault, name)
    assert (sandbox / "a.sav").read_text() == "one"
    assert (host / "a.sav").read_text() == "two"
    restored = [n for n in snaps(vault) if n.endswith("-sandbox-restore")]
    assert (vault / "snapshots" / restored[0] / "0" / "a.sav").read_text() == "two"


def test_pre_missing_host_is_not_empty(env):
    host, sandbox, vault = synced(env)
    for p in host.iterdir():
        p.unlink()
    host.rmdir()
    lines = savesync.pre(vault, 1, "SomeGame")
    assert (sandbox / "a.sav").read_text() == "one"
    assert any("host unavailable" in ln for ln in lines)


def test_touch_without_content_change_is_no_change(env):
    host, _sandbox, vault = synced(env)
    bump(host / "a.sav", "one")
    before = snaps(vault)
    savesync.pre(vault, 1, "SomeGame")
    assert snaps(vault) == before


def test_unchanged_tree_is_not_hashed(env, monkeypatch):
    host, _sandbox, vault = env
    for i in range(500):
        write(host / f"d{i % 10}" / f"f{i}.sav", str(i))
    savesync.pre(vault, 1, "SomeGame")
    savesync.post(vault)
    calls = []
    real = savesync._sha256
    monkeypatch.setattr(savesync, "_sha256", lambda p: calls.append(p) or real(p))
    savesync.pre(vault, 1, "SomeGame")
    savesync.post(vault)
    assert calls == []


def test_pre_sets_running_and_post_clears(env):
    host, _sandbox, vault = env
    write(host / "a.sav", "one")
    savesync.pre(vault, 42, "SomeGame")
    run = savesync.status(vault)["running"]
    assert run["pid"] == 42 and run["game"] == "SomeGame" and run["since"] > 0
    savesync.post(vault)
    assert savesync.status(vault)["running"] is None


def test_status_new_without_state(env):
    assert savesync.status(env[2])["status"] == "new"


def test_pre_missing_sandbox_pulls_host(env):
    import shutil

    host, sandbox, vault = synced(env)
    shutil.rmtree(sandbox)
    lines = savesync.pre(vault, 1, "SomeGame")
    assert (host / "a.sav").read_text() == "one"
    assert (sandbox / "a.sav").read_text() == "one"
    assert any("sandbox missing" in ln for ln in lines)


def test_post_missing_sandbox_changes_nothing(env):
    import shutil

    host, sandbox, vault = synced(env)
    savesync.pre(vault, 1, "SomeGame")
    shutil.rmtree(sandbox)
    lines = savesync.post(vault)
    assert (host / "a.sav").read_text() == "one"
    assert not sandbox.exists()
    assert any("sandbox unavailable" in ln for ln in lines)


def test_resolve_refuses_missing_kept_side(env):
    import shutil

    host, sandbox, vault = conflicted(env)
    shutil.rmtree(host)
    with pytest.raises(FileNotFoundError):
        savesync.resolve(vault, "host")
    assert (sandbox / "a.sav").read_text() == "sandbox"
    assert savesync.status(vault)["status"] == "conflict"


def test_mirror_never_writes_through_symlinked_dir(env, tmp_path):
    host, sandbox, vault = env
    write(host / "other.sav", "o")
    savesync.pre(vault, 1, "SomeGame")
    savesync.post(vault)
    elsewhere = tmp_path / "elsewhere"
    write(elsewhere / "x.sav", "keep")
    os.symlink(elsewhere, host / "profile")
    write(sandbox / "profile" / "x.sav", "changed")
    lines = savesync.pre(vault, 1, "SomeGame")
    assert (elsewhere / "x.sav").read_text() == "keep"
    assert any("symlinked directory" in ln for ln in lines)


# --- watcher, reconcile, command line --------------------------------------


def fake_proc(tmp_path, procs, start=None, argv=None):
    """procs: {pid: environ dict}; start: {pid: start time} (default 100);
    argv: {pid: [argv...]} (default a game binary). Returns the fake root."""
    proc = tmp_path / "proc"
    proc.mkdir(parents=True, exist_ok=True)
    ns = proc / "self" / "ns"
    ns.mkdir(parents=True, exist_ok=True)
    if not (ns / "pid").is_symlink():
        (ns / "pid").symlink_to("pid:[4026531836]")
    for pid, envd in procs.items():
        d = proc / str(pid)
        d.mkdir()
        (d / "environ").write_bytes(
            b"\0".join(f"{k}={v}".encode() for k, v in envd.items()) + b"\0"
        )
        t = (start or {}).get(pid, 100)
        # comm with a space and a paren: stat is parsed after the last ')'
        fields = ["S"] + ["0"] * 18 + [str(t)] + ["0"] * 5
        (d / "stat").write_text(f"{pid} (Some Game) " + " ".join(fields) + "\n")
        args = (argv or {}).get(pid, ["/games/SomeGame/game.bin"])
        (d / "cmdline").write_bytes(b"\0".join(a.encode() for a in args) + b"\0")
    return proc


def root_with(env, tmp_path):
    """Vault root holding the env vault under the game id."""
    _host, _sandbox, vault = env
    root = tmp_path / "vaults"
    root.mkdir()
    (root / "some-game").symlink_to(vault)
    return root


def test_game_alive_by_env_marker(tmp_path):
    proc = fake_proc(tmp_path, {7: {"PODSTAGE_SAVES_GAME": "some-game"}, 8: {"X": "1"}})
    assert savesync.game_alive("some-game", 999, proc)
    assert savesync.game_alive("other", 8, proc)
    assert not savesync.game_alive("other", 999, proc)


def test_reconcile_runs_post_for_dead_game(env, tmp_path):
    host, sandbox, vault = env
    write(host / "a.sav", "one")
    savesync.pre(vault, 4242, "some-game", fake_proc(tmp_path, {}))
    write(sandbox / "b.sav", "two")
    root = root_with(env, tmp_path)
    proc = fake_proc(tmp_path, {})
    savesync.reconcile(root, proc=proc)
    assert (host / "b.sav").read_text() == "two"
    assert savesync.status(vault)["running"] is None


def test_reconcile_leaves_live_game_alone(env, tmp_path):
    host, _sandbox, vault = env
    write(host / "a.sav", "one")
    proc = fake_proc(tmp_path, {4242: {}})
    savesync.pre(vault, 4242, "some-game", proc)
    savesync.reconcile(root_with(env, tmp_path), proc=proc)
    assert savesync.status(vault)["running"] is not None


def test_reconcile_skips_ids(env, tmp_path):
    host, _sandbox, vault = env
    write(host / "a.sav", "one")
    savesync.pre(vault, 4242, "some-game")
    proc = fake_proc(tmp_path, {})
    savesync.reconcile(root_with(env, tmp_path), skip={"some-game"}, proc=proc)
    assert savesync.status(vault)["running"] is not None


def test_reconcile_applies_pending_resolution_first(env, tmp_path):
    host, sandbox, vault = env
    write(host / "a.sav", "host")
    write(sandbox / "a.sav", "sandbox")
    savesync.pre(vault, 1, "some-game")
    assert savesync.status(vault)["status"] == "conflict"
    savesync.request(vault, "host")
    proc = fake_proc(tmp_path, {})
    savesync.reconcile(root_with(env, tmp_path), proc=proc)
    st = savesync.status(vault)
    assert st["status"] == "synced" and st["pending_resolution"] is None
    assert (sandbox / "a.sav").read_text() == "host"


def test_reconcile_keeps_pending_when_kept_side_missing(env, tmp_path):
    import shutil

    host, sandbox, vault = env
    write(host / "a.sav", "host")
    write(sandbox / "a.sav", "sandbox")
    savesync.pre(vault, 1, "some-game")
    savesync.request(vault, "host")
    shutil.rmtree(host)
    out = savesync.reconcile(root_with(env, tmp_path), proc=fake_proc(tmp_path, {}))
    assert savesync.status(vault)["pending_resolution"] == "host"
    assert "not applied" in (vault / "log.txt").read_text()
    assert out


def test_watcher_runs_post_once_after_kill(env, tmp_path):
    host, sandbox, vault = env
    write(host / "a.sav", "one")
    savesync.pre(vault, 4242, "some-game")
    write(sandbox / "b.sav", "two")
    root = root_with(env, tmp_path)
    proc = fake_proc(tmp_path, {})
    start = threading.Barrier(2)

    def go():
        start.wait()
        savesync.reconcile(root, proc=proc)

    threads = [threading.Thread(target=go) for _ in range(2)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    posts = [ln for ln in (vault / "log.txt").read_text().splitlines() if " post " in ln]
    assert sum("sandbox -> host" in ln for ln in posts) == 1
    assert savesync.status(vault)["running"] is None


def test_main_pre_post_roundtrip(env, capsys):
    host, sandbox, vault = env
    write(host / "a.sav", "one")
    assert savesync.main(["pre", str(vault), "--pid", "5", "--game", "some-game"]) == 0
    assert savesync.status(vault)["running"]["pid"] == 5
    write(sandbox / "b.sav", "two")
    assert savesync.main(["post", str(vault)]) == 0
    assert (host / "b.sav").read_text() == "two"
    assert savesync.main(["reconcile", str(vault.parent), "--skip", "x,y"]) == 0
    assert savesync.main(["resolve", str(vault), "host"]) == 0


def test_main_error_exits_one(tmp_path, capsys):
    assert savesync.main(["restore", str(tmp_path), "nope"]) == 1
    assert "no such snapshot" in capsys.readouterr().err


def test_game_alive_ignores_pid_from_other_namespace(tmp_path):
    proc = fake_proc(tmp_path, {4242: {}})
    assert savesync.game_alive("g", 4242, proc, "pid:[4026531836]")
    assert not savesync.game_alive("g", 4242, proc, "pid:[1]")
    assert not savesync.game_alive("g", 4242, proc, None)
    env_proc = fake_proc(tmp_path / "e", {5: {"PODSTAGE_SAVES_GAME": "g"}})
    assert savesync.game_alive("g", 999, env_proc, "pid:[1]")


def test_stale_marker_from_old_namespace_is_posted(env, tmp_path):
    host, sandbox, vault = env
    write(host / "a.sav", "one")
    old = fake_proc(tmp_path / "old", {})
    (old / "self" / "ns" / "pid").unlink()
    (old / "self" / "ns" / "pid").symlink_to("pid:[1]")
    savesync.pre(vault, 12, "some-game", old)
    write(sandbox / "b.sav", "two")
    new = fake_proc(tmp_path / "new", {12: {}})
    savesync.reconcile(root_with(env, tmp_path), proc=new)
    assert savesync.status(vault)["running"] is None


def test_reconcile_survives_unwritable_log(env, tmp_path):
    host, _sandbox, vault = env
    write(host / "a.sav", "one")
    savesync.pre(vault, 4242, "some-game", fake_proc(tmp_path, {}))
    (vault / "log.txt").write_text("")
    (vault / "log.txt").chmod(0o444)
    savesync.request(vault, "host")
    root = root_with(env, tmp_path)
    savesync.reconcile(root, proc=fake_proc(tmp_path, {}))
    assert savesync.status(vault)["running"] is None
    assert savesync.reconcile(tmp_path / "missing") == []


def test_failing_post_does_not_snapshot_every_tick(env, tmp_path):
    host, sandbox, vault = env
    write(host / "a.sav", "one")
    savesync.pre(vault, 4242, "some-game", fake_proc(tmp_path, {}))
    write(sandbox / "a.sav", "changed")
    host.chmod(0o555)
    try:
        if os.access(host, os.W_OK):
            pytest.skip("directory permissions not enforced")
        root = root_with(env, tmp_path)
        proc = fake_proc(tmp_path, {})
        for _ in range(4):
            savesync.reconcile(root, proc=proc, retry_failed=False)
        assert len(snaps(vault)) == 1
        assert savesync.status(vault)["running"]["failed_at"] > 0
    finally:
        host.chmod(0o755)
    savesync.reconcile(root, proc=proc, retry_failed=False)
    assert savesync.status(vault)["running"] is not None
    savesync.reconcile(root, proc=proc)
    assert savesync.status(vault)["running"] is None


def test_repeated_condition_logs_once(env, tmp_path):
    import shutil

    host, sandbox, vault = env
    write(host / "a.sav", "host")
    write(sandbox / "a.sav", "sandbox")
    savesync.pre(vault, 1, "some-game", fake_proc(tmp_path, {}))
    savesync.request(vault, "host")
    shutil.rmtree(host)
    root = root_with(env, tmp_path)
    proc = fake_proc(tmp_path, {})
    for _ in range(3):
        savesync.reconcile(root, proc=proc)
    text = (vault / "log.txt").read_text()
    assert text.count("not applied") == 1


def test_persistent_post_error_logs_once(env, tmp_path, monkeypatch):
    host, _sandbox, vault = env
    write(host / "a.sav", "one")
    proc = fake_proc(tmp_path, {})
    savesync.pre(vault, 4242, "some-game", proc)

    def boom(_vault):
        raise RuntimeError("persistent")

    monkeypatch.setattr(savesync, "_post_unlocked", boom)
    root = root_with(env, tmp_path)
    for _ in range(3):
        savesync.reconcile(root, proc=proc)
    assert (vault / "log.txt").read_text().count("persistent") == 1


def test_post_error_logged_again_after_recovery(env, tmp_path, monkeypatch):
    host, _sandbox, vault = env
    write(host / "a.sav", "one")
    proc = fake_proc(tmp_path, {})
    root = root_with(env, tmp_path)
    real = savesync._post_unlocked

    def boom(_vault):
        raise RuntimeError("flaky")

    for fail in (True, False, True):
        savesync.pre(vault, 4242, "some-game", proc)
        monkeypatch.setattr(savesync, "_post_unlocked", boom if fail else real)
        savesync.reconcile(root, proc=proc)
        savesync.reconcile(root, proc=proc)
    assert (vault / "log.txt").read_text().count("flaky") == 2


# --- pair identity -----------------------------------------------------------


def test_changed_sandbox_path_is_first_sync_not_mirror(env, tmp_path):
    host, _sandbox, vault = synced(env)
    other = tmp_path / "other"
    write(other / "b.sav", "other game")
    (vault / "pairs.json").write_text(
        json.dumps([{"host": str(host), "sandbox": str(other), "host_real": "/h"}])
    )
    savesync.pre(vault, 1, "SomeGame")
    assert savesync.status(vault)["status"] == "conflict"
    assert (host / "a.sav").read_text() == "one"
    assert not (host / "b.sav").exists()
    assert (other / "b.sav").read_text() == "other game"


def test_reordered_pairs_lose_nothing(tmp_path):
    vault = tmp_path / "vault"
    vault.mkdir()
    h0, s0, h1, s1 = (tmp_path / n for n in ("h0", "s0", "h1", "s1"))
    pairs = [
        {"host": str(h0), "sandbox": str(s0), "host_real": "/real/0"},
        {"host": str(h1), "sandbox": str(s1), "host_real": "/real/1"},
    ]
    (vault / "pairs.json").write_text(json.dumps(pairs))
    write(h0 / "a.sav", "A")
    write(h1 / "b.sav", "B")
    savesync.pre(vault, 1, "SomeGame")
    savesync.post(vault)
    (vault / "pairs.json").write_text(json.dumps(pairs[::-1]))
    savesync.pre(vault, 1, "SomeGame")
    savesync.post(vault)
    assert savesync.status(vault)["status"] == "synced"
    assert [p.name for p in h0.iterdir()] == ["a.sav"] == [p.name for p in s0.iterdir()]
    assert [p.name for p in h1.iterdir()] == ["b.sav"] == [p.name for p in s1.iterdir()]
    # A host change together with a reorder: no side is overwritten.
    bump(h0 / "a.sav", "A2")
    (vault / "pairs.json").write_text(json.dumps(pairs))
    savesync.pre(vault, 1, "SomeGame")
    assert (h0 / "a.sav").read_text() == "A2"
    assert (s0 / "a.sav").read_text() == "A"
    assert (s1 / "b.sav").read_text() == "B"


def test_has_agreed_checks_identity(env):
    host, sandbox, vault = synced(env)
    ident = [str(host), str(sandbox)]
    assert savesync.has_agreed(vault, 0, ident)
    assert not savesync.has_agreed(vault, 0, ["/elsewhere", str(sandbox)])
    assert not savesync.has_agreed(vault, 1, ident)


# --- restore and status against the current pair list -------------------------


def two_pairs(tmp_path):
    """A synced vault with two pairs and a sandbox snapshot of pair 0."""
    vault = tmp_path / "vault"
    vault.mkdir()
    h0, s0, h1, s1 = (tmp_path / n for n in ("h0", "s0", "h1", "s1"))
    pairs = [
        {"host": str(h0), "sandbox": str(s0), "host_real": "/real/0"},
        {"host": str(h1), "sandbox": str(s1), "host_real": "/real/1"},
    ]
    (vault / "pairs.json").write_text(json.dumps(pairs))
    write(h0 / "a.sav", "A")
    write(h1 / "b.sav", "B")
    savesync.pre(vault, 1, "SomeGame")
    savesync.post(vault)
    bump(h0 / "a.sav", "A2")
    savesync.pre(vault, 1, "SomeGame")
    savesync.post(vault)
    [name] = [n for n in snaps(vault) if n.endswith("-sandbox-sync")]
    return vault, pairs, name, (h0, s0, h1, s1)


def files(d):
    return {p.name: p.read_text() for p in d.iterdir()}


def test_restore_skips_snapshot_of_removed_pair(tmp_path):
    vault, pairs, name, (_h0, _s0, h1, s1) = two_pairs(tmp_path)
    (vault / "pairs.json").write_text(json.dumps(pairs[1:]))
    lines = savesync.restore(vault, name)
    assert files(s1) == {"b.sav": "B"}
    assert files(h1) == {"b.sav": "B"}
    assert any("no longer a pair" in ln for ln in lines)


def test_restore_after_reorder_lands_in_the_recorded_folders(tmp_path):
    vault, pairs, name, (h0, s0, _h1, s1) = two_pairs(tmp_path)
    (vault / "pairs.json").write_text(json.dumps(pairs[::-1]))
    savesync.restore(vault, name)
    assert files(s0) == {"a.sav": "A"}
    assert files(s1) == {"b.sav": "B"}
    assert files(h0) == {"a.sav": "A2"}


def test_restore_without_recorded_folders_needs_unchanged_pair_count(tmp_path):
    vault, pairs, name, (_h0, s0, _h1, s1) = two_pairs(tmp_path)
    (vault / "snapshots" / name / "0.json").unlink()
    (vault / "pairs.json").write_text(json.dumps(pairs[1:]))
    savesync.restore(vault, name)
    assert files(s1) == {"b.sav": "B"}
    (vault / "pairs.json").write_text(json.dumps(pairs))
    lines = savesync.restore(vault, name)
    assert files(s0) == {"a.sav": "A"}
    assert any("by index" in ln for ln in lines)


def test_removed_pair_with_conflict_is_ignored(tmp_path):
    vault = tmp_path / "vault"
    vault.mkdir()
    h0, s0, h1, s1 = (tmp_path / n for n in ("h0", "s0", "h1", "s1"))
    pairs = [{"host": str(h0), "sandbox": str(s0)},
             {"host": str(h1), "sandbox": str(s1)}]
    (vault / "pairs.json").write_text(json.dumps(pairs))
    write(h0 / "a.sav", "A")
    write(h1 / "b.sav", "host")
    write(s1 / "b.sav", "sandbox")
    savesync.pre(vault, 1, "SomeGame")
    savesync.post(vault)
    assert savesync.status(vault)["status"] == "conflict"
    (vault / "pairs.json").write_text(json.dumps(pairs[:1]))
    st = savesync.status(vault)
    assert st["status"] == "synced" and st["conflicts"] == {}
    savesync.resolve(vault, "host")
    assert savesync.status(vault)["status"] == "synced"
    # Kept, not deleted: re-adding the pair finds its conflict again.
    assert "1" in json.loads((vault / "state.json").read_text())["pairs"]
    (vault / "pairs.json").write_text(json.dumps(pairs))
    assert savesync.status(vault)["status"] == "conflict"


# --- engine-side running guard, final reconcile --------------------------------

NS = "pid:[4026531836]"  # fake_proc's namespace


def live_marker(env, tmp_path, pid=4242, game="some-game"):
    """Vault with a running marker whose game is alive in a fake proc."""
    proc = fake_proc(tmp_path, {pid: {}})
    savesync.pre(env[2], pid, game, proc)
    return proc


def test_resolve_and_restore_refused_while_game_alive(env, tmp_path, capsys):
    _host, sandbox, vault = conflicted(env)
    proc = live_marker(env, tmp_path)
    with pytest.raises(savesync.GameRunning):
        savesync.resolve(vault, "host", proc=proc)
    [name] = [n for n in snaps(vault) if "-sandbox-" in n]
    with pytest.raises(savesync.GameRunning):
        savesync.restore(vault, name, proc=proc)
    assert (sandbox / "a.sav").read_text() == "sandbox"
    assert savesync.status(vault)["status"] == "conflict"
    dead = fake_proc(tmp_path / "dead", {})
    savesync.resolve(vault, "host", proc=dead)
    assert (sandbox / "a.sav").read_text() == "host"


def test_main_resolve_exits_one_while_game_alive(env, monkeypatch, capsys):
    _host, sandbox, vault = conflicted(env)
    savesync.pre(vault, 4242, "some-game")
    monkeypatch.setattr(savesync, "game_alive", lambda *a, **k: True)
    assert savesync.main(["resolve", str(vault), "host"]) == 1
    assert "running" in capsys.readouterr().err
    assert (sandbox / "a.sav").read_text() == "sandbox"


def test_pending_waits_for_the_game_to_end(env, tmp_path):
    _host, sandbox, vault = conflicted(env)
    savesync.request(vault, "host")
    proc = live_marker(env, tmp_path)
    root = root_with(env, tmp_path)
    savesync.reconcile(root, proc=proc)
    savesync.reconcile(root, proc=proc)
    assert savesync.status(vault)["pending_resolution"] == "host"
    assert (sandbox / "a.sav").read_text() == "sandbox"
    log = (vault / "log.txt").read_text()
    assert log.count("waits until the game ends") == 1
    import shutil
    shutil.rmtree(proc / "4242")
    savesync.reconcile(root, proc=proc)
    st = savesync.status(vault)
    assert st["pending_resolution"] is None and st["status"] == "synced"
    assert (sandbox / "a.sav").read_text() == "host"


class FakeKill:
    """Records signals; a pid in ``stubborn`` survives SIGTERM."""

    def __init__(self, proc, stubborn=()):
        self.proc, self.stubborn, self.sent = proc, set(stubborn), []

    def __call__(self, pid, sig):
        import shutil
        import signal
        self.sent.append((pid, sig))
        if sig == signal.SIGKILL or pid not in self.stubborn:
            shutil.rmtree(self.proc / str(pid), ignore_errors=True)


def test_final_reconcile_terminates_then_posts(env, tmp_path):
    import signal
    host, sandbox, vault = env
    write(host / "a.sav", "one")
    proc = fake_proc(tmp_path, {
        4242: {},
        50: {"PODSTAGE_SAVES_GAME": "some-game"},
        51: {"PODSTAGE_SAVES_GAME": "some-game"},
        60: {"PODSTAGE_SAVES_GAME": "other-game"},
        70: {"X": "1"},
    })
    savesync.pre(vault, 4242, "some-game", proc)
    write(sandbox / "b.sav", "two")
    kill = FakeKill(proc, stubborn={50})
    savesync.reconcile(root_with(env, tmp_path), proc=proc, final=True,
                       kill=kill, grace=0.3)
    # The recorded pid (the hook shell) is never signalled.
    assert kill.sent == [(50, signal.SIGTERM), (51, signal.SIGTERM),
                         (50, signal.SIGKILL)]
    assert (host / "b.sav").read_text() == "two"
    assert savesync.status(vault)["running"] is None


def test_final_reconcile_leaves_skipped_games_alone(env, tmp_path):
    host, sandbox, vault = env
    write(host / "a.sav", "one")
    proc = fake_proc(tmp_path, {4242: {}, 50: {"PODSTAGE_SAVES_GAME": "some-game"}})
    savesync.pre(vault, 4242, "some-game", proc)
    write(sandbox / "b.sav", "two")
    kill = FakeKill(proc)
    savesync.reconcile(root_with(env, tmp_path), skip={"some-game"}, proc=proc,
                       final=True, kill=kill, grace=0.3)
    assert kill.sent == []
    assert not (host / "b.sav").exists()
    assert savesync.status(vault)["running"] is not None


def test_final_reconcile_never_signals_a_pid_from_another_namespace(env, tmp_path):
    host, _sandbox, vault = env
    write(host / "a.sav", "one")
    old = fake_proc(tmp_path / "old", {})
    (old / "self/ns/pid").unlink()
    (old / "self/ns/pid").symlink_to("pid:[1]")
    savesync.pre(vault, 12, "some-game", old)
    proc = fake_proc(tmp_path / "new", {12: {}})
    kill = FakeKill(proc)
    savesync.reconcile(root_with(env, tmp_path), proc=proc, final=True,
                       kill=kill, grace=0.3)
    assert kill.sent == []
    assert savesync.status(vault)["running"] is None


def test_main_reconcile_final_flag(env, monkeypatch):
    seen = {}
    monkeypatch.setattr(savesync, "reconcile",
                        lambda root, skip, final=False: seen.update(
                            root=root, skip=skip, final=final) or [])
    assert savesync.main(["reconcile", "/r", "--final", "--skip", "a"]) == 0
    assert seen["final"] is True and seen["skip"] == {"a"}


ENGINE_ARGV = ["python3", "/home/player/.local/share/podstage/savesync.py",
               "post", "/vault"]


def test_engine_helper_is_neither_alive_nor_signalled(env, tmp_path):
    host, sandbox, vault = env
    write(host / "a.sav", "one")
    marker = {"PODSTAGE_SAVES_GAME": "some-game"}
    proc = fake_proc(tmp_path, {50: marker, 51: marker},
                     argv={50: ENGINE_ARGV,
                           51: ["/usr/bin/python3", "-I", "-m",
                                "podstage.core.savesync", "pre", "/vault"]})
    assert not savesync.game_alive("some-game", 999, proc)
    savesync.pre(vault, 999, "some-game", proc)
    write(sandbox / "b.sav", "two")
    kill = FakeKill(proc)
    savesync.reconcile(root_with(env, tmp_path), proc=proc, final=True,
                       kill=kill, grace=0.3)
    assert kill.sent == []
    assert (host / "b.sav").read_text() == "two"
    assert savesync.status(vault)["status"] == "synced"


def test_pre_records_the_start_time(env, tmp_path):
    _host, _sandbox, vault = env
    proc = fake_proc(tmp_path, {4242: {}}, start={4242: 777})
    savesync.pre(vault, 4242, "some-game", proc)
    assert savesync.status(vault)["running"]["start"] == "777"


def test_reused_recorded_pid_is_not_alive_nor_signalled(env, tmp_path):
    host, sandbox, vault = env
    write(host / "a.sav", "one")
    old = fake_proc(tmp_path / "old", {4242: {}}, start={4242: 100})
    savesync.pre(vault, 4242, "some-game", old)
    write(sandbox / "b.sav", "two")
    # Same namespace inode, the pid now belongs to another process.
    proc = fake_proc(tmp_path / "new", {4242: {}}, start={4242: 999})
    assert not savesync.game_alive("some-game", 4242, proc,
                                   "pid:[4026531836]", "100")
    assert savesync.game_alive("some-game", 4242, old, "pid:[4026531836]", "100")
    kill = FakeKill(proc)
    savesync.reconcile(root_with(env, tmp_path), proc=proc, final=True,
                       kill=kill, grace=0.3)
    assert kill.sent == []
    assert (host / "b.sav").read_text() == "two"


def test_marker_without_start_time_counts_no_pid(tmp_path):
    proc = fake_proc(tmp_path, {4242: {}})
    assert not savesync.game_alive("g", 4242, proc, "pid:[4026531836]", None)


def test_post_waits_for_processes_of_a_forking_launcher(env, tmp_path):
    import shutil

    host, sandbox, vault = env
    write(host / "a.sav", "one")
    proc = fake_proc(tmp_path, {4242: {}, 77: {"PODSTAGE_SAVES_GAME": "some-game"}})
    savesync.pre(vault, 4242, "some-game", proc)
    bump(sandbox / "a.sav", "two")
    lines = savesync.post(vault, proc=proc)
    assert any("still running" in ln for ln in lines)
    assert savesync.status(vault)["running"]["game"] == "some-game"
    assert (host / "a.sav").read_text() == "one"
    root = root_with(env, tmp_path)
    shutil.rmtree(proc / "4242")  # the launcher returned
    savesync.reconcile(root, proc=proc, retry_failed=False)
    assert (host / "a.sav").read_text() == "one"
    shutil.rmtree(proc / "77")  # the forked game ended
    savesync.reconcile(root, proc=proc, retry_failed=False)
    assert (host / "a.sav").read_text() == "two"
    assert savesync.status(vault)["running"] is None


def test_foreign_entries_in_snapshots_are_left_alone(env, monkeypatch):
    host, sandbox, vault = synced(env)
    snapdir = vault / "snapshots"
    (snapdir / "00-kept by hand").mkdir(parents=True)
    (snapdir / "notes.txt").write_text("x")
    monkeypatch.setattr(savesync, "KEEP_SNAPSHOTS", 0)
    bump(host / "a.sav", "two")
    savesync.pre(vault, 1, "SomeGame")
    assert (sandbox / "a.sav").read_text() == "two"
    assert (snapdir / "00-kept by hand").is_dir() and (snapdir / "notes.txt").exists()
    assert savesync.status(vault)["snapshots"] == []


def test_failing_post_of_any_kind_is_not_retried_every_tick(env, tmp_path, monkeypatch):
    host, _sandbox, vault = env
    write(host / "a.sav", "one")
    proc = fake_proc(tmp_path, {})
    savesync.pre(vault, 4242, "some-game", proc)
    calls = []

    def boom(_vault):
        calls.append(1)
        raise RuntimeError("broken")

    monkeypatch.setattr(savesync, "_post_unlocked", boom)
    root = root_with(env, tmp_path)
    for _ in range(3):
        savesync.reconcile(root, proc=proc, retry_failed=False)
    assert len(calls) == 1
    assert savesync.status(vault)["running"]["error"] == "broken"


def test_keep_sandbox_never_creates_a_missing_host_folder(env):
    import shutil

    host, _sandbox, vault = conflicted(env)
    shutil.rmtree(host)
    with pytest.raises(FileNotFoundError):
        savesync.resolve(vault, "sandbox")
    assert not host.exists()
    assert savesync.status(vault)["status"] == "conflict"


def test_restore_into_a_missing_host_folder_is_skipped(env):
    import shutil

    host, _sandbox, vault = conflicted(env)
    name = savesync.status(vault)["conflicts"]["0"]["host_snapshot"]
    shutil.rmtree(host)
    lines = savesync.restore(vault, name)
    assert not host.exists()
    assert any("host unavailable" in ln for ln in lines)
