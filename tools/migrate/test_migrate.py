"""Tests of podstage_migrate.py on the fixtures of this folder only.

Run: python3 -m unittest discover -s tools/migrate
Every test works in a temporary directory; no real config is read.
"""

from __future__ import annotations

import ast
import builtins
import os
import tempfile
import tomllib
import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
from migrate_helpers import FIXTURES, HERE, convert_text, pm, run  # noqa: E402


class Fixtures(unittest.TestCase):
    def check(self, version: str) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "podstage.toml"
            code, stdout, _ = run(str(FIXTURES / f"config-{version}.toml"), "--out", str(out))
            self.assertEqual(code, 0)
            self.assertEqual(out.read_text(), (FIXTURES / f"expected-{version}.toml").read_text())
            # The file is TOML; the list is the last section of the output.
            tomllib.loads(out.read_text())
            self.assertGreater(stdout.index("Not carried or changed:"), stdout.index("cp -n"))
            self.assertIn("Not touched:", stdout.split("Not carried or changed:", 1)[1])

    def test_095_fixture_gives_the_expected_file(self) -> None:
        self.check("0.9.5")

    def test_010_fixture_gives_the_expected_file(self) -> None:
        self.check("0.10")

    def test_list_names_what_was_left_out(self) -> None:
        _, stdout, _ = run(str(FIXTURES / "config-0.10.toml"), "--dry-run")
        for fragment in (
                "sandbox 'stream-c'",       # HOME is the host home
                "game 'Lookahead Game'",    # lookaround
                "game 'Run Mount Game'",    # mount below /var/run
                "game 'Desktop Umu Game'",  # desktop prefix plus WINEPREFIX
                "game 'Zero",               # format character in the name
                "'adoptable-sandbox'",      # reserved sandbox name
                "'demo-racer-2'",           # reserved game id
                "Devices and their tokens",
                "keeps them in the checkout",  # unplaced sandbox folders
        ):
            self.assertIn(fragment, stdout)


class HostSettings(unittest.TestCase):
    def test_mouse_keyboard_off_is_carried_and_on_is_left_out(self) -> None:
        # 0.11 passes mouse and keyboard by default; 0.10 wrote the key only when true.
        for old, want in (({"mouse_keyboard": False}, False),
                          ({"experimental": {"mouse_input": False}}, False),
                          ({"mouse_keyboard": True}, None),
                          ({"experimental": {"mouse_input": True}}, None),
                          ({}, None)):
            cfg, _ = convert_text({"config_version": 2, **old})
            self.assertEqual(cfg["host"].get("mouse_keyboard"), want, old)


class Unread(unittest.TestCase):
    def test_keys_the_script_does_not_read_are_listed(self) -> None:
        _, notes = convert_text({
            "config_version": 2, "top_extra": 1, "web": {"enabled": "yes", "web_extra": 1},
            "sessions": [{"name": "stream-a", "sunshine_port_base": 47989, "box_extra": 1}],
            "games": [{"id": "example-game", "name": "Example Game", "kind": "native",
                       "target": "/opt/example/run", "game_extra": 1}]})
        text = notes.render()
        for fragment in ("`top_extra`", "`web.web_extra`", "`web.enabled`", "`box_extra`",
                         "`game_extra`"):
            self.assertIn(fragment, text)


class Refusals(unittest.TestCase):
    def test_refuses_to_overwrite(self) -> None:
        for extra in ((), ("--dry-run",)):
            with tempfile.TemporaryDirectory() as tmp:
                out = Path(tmp) / "podstage.toml"
                out.write_text("keep me\n")
                code, _, err = run(str(FIXTURES / "config-0.10.toml"), "--out", str(out),
                                   *extra)
                self.assertEqual(code, 2)
                self.assertIn("never overwrites", err)
                self.assertEqual(out.read_text(), "keep me\n")

    def test_dry_run_writes_nothing(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "podstage.toml"
            code, stdout, _ = run(str(FIXTURES / "config-0.9.5.toml"), "--out", str(out),
                                  "--dry-run")
            self.assertEqual(code, 0)
            self.assertEqual(list(Path(tmp).iterdir()), [])
            self.assertIn("schema = 1", stdout)
            self.assertIn("Not carried or changed:", stdout)

    def test_a_newer_config_is_refused(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            old = Path(tmp) / "config.toml"
            old.write_text("config_version = 3\n")
            code, _, err = run(str(old), "--out", str(Path(tmp) / "out.toml"))
            self.assertEqual(code, 1)
            self.assertIn("newer", err)
            self.assertFalse((Path(tmp) / "out.toml").exists())


class Imports(unittest.TestCase):
    def test_only_standard_library_imports(self) -> None:
        tree = ast.parse((HERE / "podstage_migrate.py").read_text())
        names: set[str] = set()
        for node in ast.walk(tree):
            if isinstance(node, ast.Import):
                names |= {a.name.split(".")[0] for a in node.names}
            elif isinstance(node, ast.ImportFrom):
                self.assertEqual(node.level, 0, "no relative import")
                names.add((node.module or "").split(".")[0])
        self.assertTrue(names)
        self.assertEqual(sorted(n for n in names if n not in sys.stdlib_module_names), [])
        self.assertNotIn("podstage", names)


class ReadOnly(unittest.TestCase):
    def test_never_opens_the_old_config_for_writing(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            old = Path(tmp) / "config.toml"
            old.write_bytes((FIXTURES / "config-0.10.toml").read_bytes())
            os.utime(old, ns=(1_000_000_000, 1_000_000_000))
            before = (old.read_bytes(), old.stat().st_mtime_ns)
            target = str(old)
            seen: list[tuple[str, object]] = []
            real_open, real_os_open = builtins.open, os.open

            def spy_open(file, mode="r", *a, **k):
                if str(file) == target:
                    seen.append(("open", mode))
                return real_open(file, mode, *a, **k)

            def spy_os_open(path, flags, *a, **k):
                if str(path) == target:
                    seen.append(("os.open", flags))
                return real_os_open(path, flags, *a, **k)

            with mock.patch.object(builtins, "open", spy_open), \
                    mock.patch.object(os, "open", spy_os_open):
                code, _, _ = run(str(old), "--out", str(Path(tmp) / "out.toml"))
            self.assertEqual(code, 0)
            self.assertEqual(len(seen), 1, seen)
            kind, how = seen[0]
            if kind == "open":
                self.assertEqual(how, "rb")
            else:
                self.assertEqual(how & (os.O_WRONLY | os.O_RDWR | os.O_CREAT | os.O_TRUNC), 0)
            self.assertEqual((old.read_bytes(), old.stat().st_mtime_ns), before)


class Rules(unittest.TestCase):
    def one_game(self, **fields) -> tuple[dict, str]:
        game = {"id": "example-game", "name": "Example Game", "kind": "native",
                "target": "/opt/example/run"}
        game.update(fields)
        cfg, notes = convert_text({"config_version": 2, "games": [game], "sessions": []})
        return cfg, notes.render()

    def test_reserved_names_are_renamed_and_said(self) -> None:
        cfg, notes = convert_text({
            "config_version": 2,
            "sessions": [{"name": "adopt-check", "sunshine_port_base": 47989}],
            "games": [{"id": "leftover", "name": "Demo Racer", "kind": "native",
                       "target": "/opt/racer/run"},
                      {"id": "own-add", "name": "Sample Quest", "kind": "native",
                       "target": "/opt/quest/run"}]})
        self.assertEqual(cfg["sandbox"][0]["name"], "adopt-check-sandbox")
        self.assertEqual(cfg["sandbox"][0]["home"], "adopt-check")
        self.assertEqual([g["id"] for g in cfg["game"]], ["demo-racer", "sample-quest"])
        text = notes.render()
        self.assertIn("reserved", text)
        self.assertIn("'leftover'", text)

    def test_sandbox_over_the_home_is_left_out(self) -> None:
        base = {"config_version": 2, "sessions_home_root": "/home/player/boxes"}
        for home in ("~", "~/", "/home/player", "/home", "/", "/home/player/../player"):
            cfg, notes = convert_text({
                **base, "sessions": [{"name": "stream-a", "home": home,
                                      "sunshine_port_base": 47989}]})
            self.assertEqual(cfg["sandbox"], [], home)
            self.assertIn("home directory or a folder above", notes.render())
        cfg, _ = convert_text({**base, "sessions": [
            {"name": "stream-a", "home": "~/boxes/a", "sunshine_port_base": 47989}]})
        self.assertEqual(len(cfg["sandbox"]), 1)
        cfg, _ = convert_text({"config_version": 2, "sessions_home_root": "/",
                               "sessions": [{"name": "home", "sunshine_port_base": 47989}]})
        self.assertEqual(cfg["sandbox"], [])

    def test_games_the_new_rules_refuse_are_left_out(self) -> None:
        refused = [
            {"name": "Name\u200bZero"}, {"name": "Tab\tName"}, {"name": "x" * 129},
            {"target": "bad\x07target"},
            {"mounts": ["/var/run/x"]}, {"mounts": ["/var/lock"]}, {"mounts": ["rel/x"]},
            {"kind": "umu", "prefix": "~/.wine", "env": {"WINEPREFIX": "~/.other"}},
            {"kind": "proton", "shared_prefix": "/var/run/pfx"},
            {"kind": "proton", "shared_prefix": "a:b"},
            {"kind": "proton", "shared_prefix": "relative/pfx"},
            {"host_lock": "x(?=y)"}, {"workdir": "relative"},
            {"kind": "proton", "target": "/x.exe"},  # shared without a pinned tool
        ]
        for fields in refused:
            cfg, notes = self.one_game(**fields)
            self.assertEqual(cfg["game"], [], fields)
            self.assertIn("left out", notes)
        for fields in ({"mounts": ["/var/runx/ok"]},
                       {"kind": "proton", "target": "/x.exe", "compat_tool": "GE-Proton9-20"},
                       {"kind": "proton", "target": "/x.exe", "compat_tool": "proton_experimental",
                        "shared_prefix": "~/.steam/compatdata/1"}):
            cfg, _ = self.one_game(**fields)
            self.assertEqual(len(cfg["game"]), 1, fields)

    def test_legacy_ids_merge_and_clash(self) -> None:
        game = {"id": "example-game", "name": "Example Game", "kind": "native",
                "target": "/opt/a/run"}
        other = {**game, "target": "/opt/b/run"}
        cfg, notes = convert_text({
            "sessions": [
                {"name": "stream-a", "sunshine_port_base": 47989, "games": [game]},
                {"name": "stream-b", "sunshine_port_base": 48300, "games": [game]},
                {"name": "stream-c", "sunshine_port_base": 48600, "games": [other]}]})
        self.assertEqual([g["id"] for g in cfg["game"]],
                         ["example-game", "example-game-stream-c"])
        hidden = {s["name"]: s["hidden_games"] for s in cfg["sandbox"]}
        self.assertEqual(hidden, {"stream-a": ["example-game-stream-c"],
                                  "stream-b": ["example-game-stream-c"],
                                  "stream-c": ["example-game"]})
        self.assertIn("example-game-stream-c", notes.render())

    def test_save_pair_without_a_host_folder_is_not_carried(self) -> None:
        cfg, notes = self.one_game(saves=[{"host": ""}, {"sandbox": "x"},
                                          {"host": "~/saves"}])
        self.assertEqual(cfg["game"][0]["saves"], [{"host": "~/saves", "sandbox": ""}])
        self.assertIn("no host folder", notes)

    def test_numbers_out_of_range_fall_back_and_are_said(self) -> None:
        cfg, notes = convert_text({"config_version": 2, "sessions": [{
            "name": "stream-a", "sunshine_port_base": 47989, "preview_interval_s": 2 ** 40,
            "moonshine_disconnect_grace_min": -3, "moonshine_fec_percent": 500}]})
        sb = cfg["sandbox"][0]
        self.assertEqual((sb["preview_interval_s"], sb["disconnect_grace_min"],
                          sb["fec_percent"]), (10, 10, -1))
        text = notes.render()
        for key in ("preview_interval_s", "moonshine_disconnect_grace_min",
                    "moonshine_fec_percent"):
            self.assertIn(key, text)

    def test_twin_entries_keep_the_id_each_sandbox_listed(self) -> None:
        # Two spellings of one path: the key is the expanded target.
        a = {"id": "example-game", "name": "Example Game", "kind": "proton",
             "target": "~/Games/g/run.exe"}
        b = {**a, "id": "example-game-2", "target": "${HOST_HOME}/Games/g/run.exe"}
        cfg, notes = convert_text({"sessions": [
            {"name": "stream-a", "sunshine_port_base": 47989, "games": [a]},
            {"name": "stream-b", "sunshine_port_base": 48300, "games": [b]}]})
        self.assertEqual([g["id"] for g in cfg["game"]], ["example-game", "example-game-2"])
        hidden = {s["name"]: s["hidden_games"] for s in cfg["sandbox"]}
        self.assertEqual(hidden, {"stream-a": ["example-game-2"],
                                  "stream-b": ["example-game"]})
        text = notes.render()
        self.assertIn("(example-game-2) is hidden here", text)
        self.assertIn("(example-game) is hidden here", text)

    def test_a_host_home_behind_a_link_is_resolved_before_targets_compare(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            real = Path(tmp).resolve() / "real"
            real.mkdir()
            (Path(tmp) / "link").symlink_to(real)
            a = {"id": "example-game", "name": "Example Game", "kind": "proton",
                 "target": "~/g/run.exe"}
            b = {**a, "id": "example-game-2", "target": f"{real}/g/run.exe"}
            cfg, _ = pm.convert({"sessions": [
                {"name": "stream-a", "sunshine_port_base": 47989, "games": [a]},
                {"name": "stream-b", "sunshine_port_base": 48300, "games": [b]}]},
                str(Path(tmp) / "link"))
        hidden = {s["name"]: s["hidden_games"] for s in cfg["sandbox"]}
        self.assertEqual(hidden, {"stream-a": ["example-game-2"],
                                  "stream-b": ["example-game"]})

    def test_twin_entries_of_a_missing_kind_are_proton(self) -> None:
        # No `kind` is proton in the old program: the two are one game, and
        # the same id in two sandboxes is no clash.
        a = {"id": "example-game", "name": "Example Game", "target": "/opt/g.exe"}
        cfg, notes = convert_text({"sessions": [
            {"name": "stream-a", "sunshine_port_base": 47989, "games": [a]},
            {"name": "stream-b", "sunshine_port_base": 48300, "games": [a]}]})
        self.assertEqual([(g["id"], g["kind"]) for g in cfg["game"]],
                         [("example-game", "proton")])
        self.assertNotIn("given a new id", notes.render())

    def test_native_twins_in_one_sandbox_are_both_shown(self) -> None:
        # A native entry's shortcut id carries the id: two ids, two shortcuts.
        a = {"id": "example-game", "name": "Example Game", "kind": "native", "target": "/x"}
        b = {**a, "id": "example-game-2"}
        cfg, _ = convert_text({"sessions": [
            {"name": "stream-a", "sunshine_port_base": 47989, "games": [a, b]}]})
        self.assertEqual([g["id"] for g in cfg["game"]], ["example-game", "example-game-2"])
        self.assertEqual(cfg["sandbox"][0]["hidden_games"], [])

    def test_proton_twins_in_one_sandbox_show_one(self) -> None:
        a = {"id": "example-game", "name": "Example Game", "kind": "proton",
             "target": "/opt/g.exe"}
        b = {**a, "id": "example-game-2"}
        cfg, _ = convert_text({"sessions": [
            {"name": "stream-a", "sunshine_port_base": 47989, "games": [a, b]}]})
        self.assertEqual(cfg["sandbox"][0]["hidden_games"], ["example-game-2"])

    def test_shortcut_id_is_the_old_programs(self) -> None:
        import zlib
        with tempfile.TemporaryDirectory() as tmp:
            home = os.path.realpath(tmp)
            c = pm.Converter({}, home)
        g = {"kind": "proton", "target": "~/g/run.exe", "name": "Example Game", "id": "x"}
        self.assertEqual(c.shortcut_id(g),
                         zlib.crc32(f'"{home}/g/run.exe"Example Game'.encode()) | 0x80000000)
        n = {**g, "kind": "native"}
        self.assertEqual(c.shortcut_id(n), zlib.crc32(
            b'"/home/player/.local/share/podstage/launchers/x.sh"Example Game')
            | 0x80000000)

    def test_twin_autostart_moves_to_the_shown_entry(self) -> None:
        # stream-a lists `a` and starts `b`, which is hidden there (another
        # spelling of one target, one Steam shortcut): the autostart moves to
        # the shown entry, and the list says so.
        a = {"id": "example-game", "name": "Example Game", "kind": "proton",
             "target": "~/Games/g/run.exe"}
        b = {**a, "id": "example-game-2", "target": "${HOST_HOME}/Games/g/run.exe"}
        cfg, notes = convert_text({"sessions": [
            {"name": "stream-a", "sunshine_port_base": 47989, "games": [a],
             "autostart_game": "example-game-2"},
            {"name": "stream-b", "sunshine_port_base": 48300, "games": [b]}]})
        auto = {s["name"]: s["autostart_game"] for s in cfg["sandbox"]}
        self.assertEqual(auto, {"stream-a": "example-game", "stream-b": ""})
        self.assertIn("autostart is now 'example-game'", notes.render())

    def test_the_same_id_twice_in_one_sandbox_is_refused(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            old = Path(tmp) / "config.toml"
            old.write_text(
                '[[sessions]]\nname = "stream-a"\n'
                '[[sessions.games]]\nid = "g"\nname = "A"\nkind = "native"\ntarget = "/a"\n'
                '[[sessions.games]]\nid = "g"\nname = "B"\nkind = "native"\ntarget = "/b"\n')
            code, _, err = run(str(old), "--out", str(Path(tmp) / "o.toml"))
            self.assertEqual(code, 1)
            self.assertIn("twice", err)
            self.assertFalse((Path(tmp) / "o.toml").exists())

    def test_legacy_rules_apply_per_entry(self) -> None:
        listed = {"id": "listed-game", "name": "Demo Racer", "kind": "umu",
                  "target": "/opt/racer.exe"}
        shared_proton = {"id": "example-game", "name": "Example Game", "kind": "proton",
                         "target": "/opt/g.exe", "compat_tool": "GE-Proton9-20"}
        shared_umu = {"id": "sample-quest", "name": "Sample Quest", "kind": "umu",
                      "target": "/opt/q.exe"}
        cfg, notes = convert_text({
            "config_version": 2, "games": [shared_proton, shared_umu],
            "sessions": [{"name": "stream-a", "sunshine_port_base": 47989,
                          "games": [listed]}]})
        mode = {g["id"]: g["prefix_mode"] for g in cfg["game"]}
        self.assertEqual(mode, {"example-game": "shared", "sample-quest": "shared",
                                "listed-game": "parallel"})
        by = {g["id"]: g for g in cfg["game"]}
        self.assertNotIn("WINEPREFIX", by["sample-quest"]["env"])
        self.assertIn("WINEPREFIX", by["listed-game"]["env"])
        text = notes.render()
        self.assertEqual(text.count("umu-run's default prefix folder"), 1)
        self.assertEqual(by["sample-quest"]["source"], "")
        self.assertEqual(by["listed-game"]["source"], "manual")

    def test_desktop_games_keep_the_mode_they_return_to(self) -> None:
        # 0.10's prefix_per_sandbox beside shared_prefix is the mode the
        # game returns to. 0.10's own conversion set it only for games on a
        # prefix of their sandbox, so a 0.9.5 desktop game returns to shared.
        def desktop(gid: str, **more: object) -> dict:
            return {"id": gid, "name": gid.replace("-", " ").title(), "kind": "proton",
                    "target": f"/opt/{gid}.exe", "compat_tool": "GE-Proton9-20",
                    "shared_prefix": f"~/.steam/compatdata/{len(gid)}", **more}
        cfg, _ = convert_text({
            "config_version": 2,
            "games": [desktop("example-game", prefix_per_sandbox=True),
                      desktop("sample-quest")],
            "sessions": [{"name": "stream-a", "sunshine_port_base": 47989,
                          "games": [desktop("demo-racer")]}]})
        by = {g["id"]: g for g in cfg["game"]}
        self.assertEqual({g: by[g]["prefix_mode"] for g in by}, dict.fromkeys(by, "desktop"))
        self.assertEqual(by["example-game"]["prefix_base"], "parallel")
        self.assertNotIn("prefix_base", by["demo-racer"])
        self.assertNotIn("prefix_base", by["sample-quest"])
        # Only a desktop game carries the key.
        cfg, _ = convert_text({"config_version": 2, "games": [
            {"id": "tool-game", "name": "Tool Game", "kind": "proton",
             "target": "/opt/t.exe", "prefix_per_sandbox": True}]})
        self.assertNotIn("prefix_base", cfg["game"][0])

    def test_malformed_input_ends_with_one_line_and_writes_nothing(self) -> None:
        cases = {
            "bad_name": b'[[sessions]]\nname = 5\n',
            "hidden": (b'config_version = 2\n[[sessions]]\nname = "stream-a"\n'
                       b'hidden_games = "x"\n'),
            "name_list": b'[[sessions]]\nname = ["a"]\n',
            "sessions_scalar": b'sessions = 3\n',
            "web_scalar": b'web = 3\n',
            "not_utf8": b'name = "\xff\xfe"\n',
            "not_toml": b'[[[',
        }
        for label, data in cases.items():
            with tempfile.TemporaryDirectory() as tmp:
                old = Path(tmp) / "config.toml"
                old.write_bytes(data)
                out = Path(tmp) / "o.toml"
                code, stdout, err = run(str(old), "--out", str(out))
                self.assertNotIn("Traceback", err, label)
                if code != 0:
                    self.assertEqual(code, 1, label)
                    self.assertEqual(len(err.strip().splitlines()), 1, label)
                    self.assertFalse(out.exists(), label)
                else:
                    tomllib.loads(out.read_text())

    def test_an_error_opening_the_output_is_one_line(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            code, _, err = run(str(FIXTURES / "config-0.10.toml"), "--out",
                               str(Path(tmp) / "missing" / "o.toml"))
            self.assertEqual(code, 1)
            self.assertEqual(len(err.strip().splitlines()), 1)
            self.assertNotIn("Traceback", err)

    def test_writer_round_trips_awkward_text(self) -> None:
        tricky = 'a "quoted" \\ back\tslash\nnewline \x01 \u00e9 \u65e5\u672c'
        cfg, _ = self.one_game(args=tricky, env={"OK_KEY": 'x\\y"'})
        data = tomllib.loads(pm.render(cfg))
        self.assertEqual(data["game"][0]["args"], tricky)
        self.assertEqual(data["game"][0]["env"], {"OK_KEY": 'x\\y"'})


if __name__ == "__main__":
    unittest.main()
