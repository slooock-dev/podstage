"""Tests of the commands podstage_migrate.py prints.
Run: python3 -m unittest discover -s tools/migrate"""

from __future__ import annotations

import contextlib
import io
import os
import shlex
import subprocess
import tempfile
import tomllib
import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
from migrate_helpers import convert_text, environ, pm  # noqa: E402


def script_commands(stdout: str) -> list[str]:
    """The printed commands of the data-folder block, in order, and the
    line that copies the output."""
    lines = stdout.splitlines()
    start = next(i for i, x in enumerate(lines) if x.startswith("Commands for the data"))
    return [x.strip() for x in lines[start + 1:] if x.startswith("  ")]


def tokens(command: str) -> list[str]:
    return shlex.split(command)


def move_tokens(src: str, dst: str, label_src: str, label_dst: str) -> list[str]:
    msg = f"skipped: {label_dst} exists, {label_src} not moved"
    return ["if", "[", "-e", src, "]", ";", "then", "rmdir", dst, "2>/dev/null", "||", ":",
            ";", "if", "[", "-e", dst, "]", "||", "[", "-L", dst, "]", ";", "then", "echo",
            msg, ">&2", ";", "else", "mv", "-T", src, dst, ";", "fi", ";", "fi"]


class Commands(unittest.TestCase):
    """The printed commands are a script: they run against an old data tree
    and leave the layout the new program reads."""

    def run_all(self, old_text: str, tree: list[str]) -> tuple[dict, Path, str]:
        """Build `tree` (folders below the data folder, each with a marker
        file) and the homes named in `old_text`, run the script on it and the
        printed commands with `sh -eu`. Returns the new config, the data
        folder and the script output."""
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(lambda: __import__("shutil").rmtree(tmp, ignore_errors=True))
        host = tmp / "host"
        host.mkdir()
        data = tmp / "data" / "podstage"
        for rel in tree:
            rel = rel.replace("@TMP@", str(tmp))
            folder = data / rel if not rel.startswith("/") else Path(rel)
            folder.mkdir(parents=True)
            (folder / "marker").write_text(rel)
        old = tmp / "config.toml"
        old.write_text(old_text.replace("@TMP@", str(tmp)))
        out = tmp / "podstage.toml"
        env = {"HOME": str(host), "XDG_DATA_HOME": str(tmp / "data")}
        with mock.patch.dict(os.environ, environ(**env), clear=True), \
                contextlib.redirect_stdout(io.StringIO()) as buf:
            self.assertEqual(pm.main([str(old), "--out", str(out)]), 0)
        text = buf.getvalue()
        commands = script_commands(text)
        script = "\n".join(c for c in commands)
        done = subprocess.run(["sh", "-eu", "-c", script], env={**env, "PATH": os.environ["PATH"]},
                              capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stderr)
        return tomllib.loads(out.read_text()), data, text

    def test_095_renames_run_in_order_and_leave_the_new_layout(self) -> None:
        # The second sandbox has a reserved name and holds the renamed games:
        # its folder is renamed first, the game folders below it by the new
        # sandbox name. A parallel proton game and a umu game, in two sandboxes.
        old = """
[[sessions]]
name = "stream-b"
home = "@TMP@/homes/b"
sunshine_port_base = 48300
[[sessions.games]]
id = "game"
name = "Example Game"
kind = "proton"
target = "/opt/a.exe"
[[sessions.games]]
id = "quest"
name = "Sample Quest"
kind = "umu"
target = "/opt/q.exe"

[[sessions]]
name = "adopt-check"
home = "@TMP@/homes/a"
sunshine_port_base = 47989
[[sessions.games]]
id = "game"
name = "Demo Racer"
kind = "proton"
target = "/opt/b.exe"
[[sessions.games]]
id = "quest"
name = "Sample Quest"
kind = "umu"
target = "/opt/q2.exe"
"""
        tree = [f"{area}/{sb}/{gid}" for area in ("saves", "own")
                for sb in ("adopt-check", "stream-b") for gid in ("game", "quest")]
        cfg, data, text = self.run_all(old, tree)
        self.assertEqual([sb["name"] for sb in cfg["sandbox"]],
                         ["stream-b", "adopt-check-sandbox"])
        self.assertEqual([g["id"] for g in cfg["game"]],
                         ["game", "quest", "game-adopt-check", "quest-adopt-check"])
        want = {("stream-b", "game"): "stream-b/game",
                ("stream-b", "quest"): "stream-b/quest",
                ("adopt-check-sandbox", "game-adopt-check"): "adopt-check/game",
                ("adopt-check-sandbox", "quest-adopt-check"): "adopt-check/quest"}
        for area in ("saves", "own"):
            found = {(p.parent.name, p.name) for p in (data / area).glob("*/*")}
            self.assertEqual(found, set(want), area)
            for (sb, gid), old_path in want.items():
                self.assertEqual((data / area / sb / gid / "marker").read_text(),
                                 f"{area}/{old_path}")
        # Every game a sandbox shows has its vault where the new program looks.
        for sb in cfg["sandbox"]:
            for g in cfg["game"]:
                if g["id"] not in sb["hidden_games"]:
                    self.assertTrue((data / "saves" / sb["name"] / g["id"]).is_dir(),
                                    (sb["name"], g["id"]))
        # The proton shortcut id derives from target and name, the umu one from
        # the launcher path: only the umu game is a new shortcut.
        self.assertEqual(text.count("is a new shortcut"), 1)

    def test_010_renames_move_state_vaults_and_umu_prefixes(self) -> None:
        old = """
config_version = 2
[[sessions]]
name = "stream-a"
home = "@TMP@/homes/a"
sunshine_port_base = 47989
[[sessions]]
name = "stream-b"
home = "@TMP@/homes/b"
sunshine_port_base = 48300
[[games]]
id = "Bad_Id"
name = "Sample Quest"
kind = "umu"
target = "/opt/q.exe"
prefix_per_sandbox = true
[[games]]
id = "batch"
name = "Example Game"
kind = "native"
target = "/opt/g"
"""
        tree = ["games/Bad_Id/prefix", "saves/_shared/Bad_Id", "games/batch/prefix"]
        for sb in ("stream-a", "stream-b"):
            tree += [f"saves/{sb}/Bad_Id", f"own/{sb}/Bad_Id", f"saves/{sb}/batch"]
        for h in ("a", "b"):
            tree += [f"@TMP@/homes/{h}/Games/umu/podstage-Bad_Id"]
        cfg, data, text = self.run_all(old, tree)
        tmp = data.parent.parent
        for h in ("a", "b"):
            base = tmp / "homes" / h / "Games" / "umu"
            self.assertTrue((base / "podstage-sample-quest" / "marker").is_file())
            self.assertFalse((base / "podstage-Bad_Id").exists())
        self.assertIn("is a new shortcut", text)
        self.assertEqual([g["id"] for g in cfg["game"]], ["sample-quest", "example-game"])
        for sb in ("stream-a", "stream-b"):
            self.assertTrue((data / "saves" / sb / "sample-quest" / "marker").is_file())
            self.assertTrue((data / "saves" / sb / "example-game" / "marker").is_file())
            self.assertTrue((data / "own" / sb / "sample-quest" / "marker").is_file())
            self.assertFalse((data / "saves" / sb / "Bad_Id").exists())
        self.assertTrue((data / "games" / "sample-quest" / "prefix" / "marker").is_file())
        self.assertTrue((data / "games" / "example-game" / "prefix" / "marker").is_file())
        self.assertTrue((data / "saves" / "_shared" / "sample-quest" / "marker").is_file())
        self.assertFalse((data / "games" / "Bad_Id").exists())

    def test_every_printed_command_is_quoted_per_argument(self) -> None:
        hostile_id = "a b'c\"$(touch x);`y`"
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(lambda: __import__("shutil").rmtree(tmp, ignore_errors=True))
        home = tmp / "ho me'$(z)" / "h"
        out = tmp / "out file 'q$(w)'.toml"
        old = tmp / "config.toml"
        old.write_text(f"""
config_version = 2
[[sessions]]
name = "stream-a"
home = {pm.tstr(str(home))}
sunshine_port_base = 47989
[[games]]
id = {pm.tstr(hostile_id)}
name = "Sample Quest"
kind = "umu"
target = "/opt/q.exe"
prefix_per_sandbox = true
""")
        (tmp / "host").mkdir()
        with mock.patch.dict(os.environ, environ(HOME=str(tmp / "host")), clear=True), \
                contextlib.redirect_stdout(io.StringIO()) as buf:
            self.assertEqual(pm.main([str(old), "--out", str(out)]), 0)
        text = buf.getvalue()
        lines = text.splitlines()
        cp = next(x.strip() for x in lines if x.strip().startswith("cp -n"))
        self.assertEqual(tokens(cp), ["cp", "-n", "--", str(out),
                                      f"{tmp}/host/.config/podstage/podstage.toml"])
        commands = script_commands(text)[3:-1]
        sid = "sample-quest"
        want = [
            move_tokens(f"$D/games/{hostile_id}", f"$D/games/{sid}",
                        f"games/{hostile_id}", f"games/{sid}"),
            move_tokens(f"$D/saves/_shared/{hostile_id}", f"$D/saves/_shared/{sid}",
                        f"saves/_shared/{hostile_id}", f"saves/_shared/{sid}"),
            move_tokens(f"$D/saves/stream-a/{hostile_id}", f"$D/saves/stream-a/{sid}",
                        f"saves/stream-a/{hostile_id}", f"saves/stream-a/{sid}"),
            move_tokens(f"$D/own/stream-a/{hostile_id}", f"$D/own/stream-a/{sid}",
                        f"own/stream-a/{hostile_id}", f"own/stream-a/{sid}"),
            move_tokens(f"{home}/Games/umu/podstage-{hostile_id}",
                        f"{home}/Games/umu/podstage-{sid}",
                        f"{home}/Games/umu/podstage-{hostile_id}",
                        f"{home}/Games/umu/podstage-{sid}"),
        ]
        self.assertEqual([tokens(c) for c in commands], want)

    def test_a_name_that_is_no_folder_name_gets_no_command(self) -> None:
        cfg, notes = convert_text({"config_version": 2, "sessions": [], "games": [
            {"id": "../x", "name": "Example Game", "kind": "native", "target": "/x"}]})
        text = notes.render()
        self.assertEqual([g["id"] for g in cfg["game"]], ["example-game"])
        self.assertNotIn("Commands for the data folders", text)
        self.assertIn("cannot be one folder name", text)


class Moves(unittest.TestCase):
    def run_move(self, src_exists: bool, target: str, holds_games: bool = False,
                 after: str = "") -> tuple[Path, Path, str, int]:
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(lambda: __import__("shutil").rmtree(tmp, ignore_errors=True))
        src, dst = tmp / "old", tmp / "new"
        if src_exists:
            src.mkdir()
            (src / "marker").write_text("m")
        if target == "empty":
            dst.mkdir()
        elif target == "file":
            dst.mkdir()
            (dst / "other").write_text("o")
        elif target == "no-parent":
            dst = tmp / "missing" / "new"
        command = pm.move(pm.Raw(shlex.quote(str(src))), pm.Raw(shlex.quote(str(dst))),
                          "old", "new", holds_games)
        done = subprocess.run(["sh", "-eu", "-c", command + after], capture_output=True,
                              text=True, cwd=tmp)
        return src, dst, done.stderr, done.returncode

    def test_an_empty_target_folder_is_replaced(self) -> None:
        src, dst, err, code = self.run_move(True, "empty")
        self.assertEqual((code, err), (0, ""))
        self.assertTrue((dst / "marker").is_file())
        self.assertFalse(src.exists())

    def test_a_target_with_content_is_said_and_left(self) -> None:
        src, dst, err, code = self.run_move(True, "file")
        self.assertEqual(code, 0)
        self.assertEqual(err.strip(), "skipped: new exists, old not moved")
        self.assertTrue((src / "marker").is_file())
        self.assertTrue((dst / "other").is_file())

    def test_a_skipped_sandbox_folder_says_its_game_folders_stay(self) -> None:
        src, _, err, code = self.run_move(True, "file", holds_games=True)
        self.assertEqual(code, 0)
        self.assertEqual(err.strip(), "skipped: new exists, old not moved; the game folders "
                         "in it are not moved either (their commands look below new)")
        self.assertTrue((src / "marker").is_file())

    def test_the_folder_of_a_renamed_sandbox_is_moved_as_one_that_holds_games(self) -> None:
        _, notes = convert_text({"config_version": 2, "sessions": [
            {"name": "adopt-check", "sunshine_port_base": 47989}]})
        moved = [c for phase, c in notes.commands if phase == pm.PHASE_SANDBOX]
        self.assertEqual(len(moved), 2)
        for command in moved:
            self.assertIn("the game folders in it are not moved either", command)

    def test_a_move_that_fails_stops_the_run(self) -> None:
        src, _, err, code = self.run_move(True, "no-parent", after="\ntouch after")
        self.assertNotEqual(code, 0)
        self.assertIn("mv", err)
        self.assertTrue((src / "marker").is_file())
        self.assertFalse((src.parent / "after").exists())

    def test_a_missing_source_is_silent(self) -> None:
        _, dst, err, code = self.run_move(False, "none")
        self.assertEqual((code, err), (0, ""))
        self.assertFalse(dst.exists())

    def test_the_header_says_every_source_is_optional(self) -> None:
        notes = pm.Notes("/srv/data/podstage")
        notes.add("x", "y", [pm.move(pm.data("a"), pm.data("b"), "a", "b")])
        text = notes.render()
        self.assertIn("only after its game or sandbox was used", text)
        self.assertIn("service is started", text)

    def test_the_block_stops_at_a_failure_and_names_the_data_folder(self) -> None:
        # The data folder is the one the script judged by: an absolute
        # XDG_DATA_HOME, else ~/.local/share (a relative value is ignored).
        with tempfile.TemporaryDirectory() as tmp:
            old = Path(tmp) / "old.toml"
            old.write_text('[[sessions]]\nname = "adopt-check"\nsunshine_port_base = 47989\n')
            for value, data in (("rel/data", f"{tmp}/.local/share/podstage"),
                                (f"{tmp}/x y", f"{tmp}/x y/podstage")):
                with mock.patch.dict(os.environ, environ(HOME=tmp, XDG_DATA_HOME=value),
                                     clear=True), contextlib.redirect_stdout(io.StringIO()) as buf:
                    self.assertEqual(pm.main([str(old), "--dry-run",
                                              "--out", f"{tmp}/o.toml"]), 0)
                commands = script_commands(buf.getvalue())
                self.assertEqual(commands[1:3], ["set -e", "D=" + shlex.quote(data)])
                self.assertIn("stops at the first command that fails", buf.getvalue())

    def test_printed_block_is_a_subshell(self) -> None:
        # Pasted into an interactive shell, a bare `set -e` closes it at the
        # first failing command and stays set afterwards.
        notes = pm.Notes("/srv/data/podstage")
        notes.add("x", "y", [pm.move(pm.data("a"), pm.data("b"), "a", "b")])
        block = script_commands(notes.render())
        self.assertEqual((block[0], block[1], block[-1]), ("(", "set -e", ")"))
        self.assertEqual(block.count("set -e"), 1)
        done = subprocess.run(
            ["sh", "-c", "\n".join(block[:-1] + ["false", ")", "echo \"alive $-\""])],
            capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertTrue(done.stdout.startswith("alive "), done.stdout)
        self.assertNotIn("e", done.stdout.split(" ", 1)[1])
        self.assertIn("subshell", notes.render())

    def test_cp_takes_a_path_that_starts_with_a_dash(self) -> None:
        with tempfile.TemporaryDirectory() as tmp, contextlib.chdir(tmp):
            Path("old.toml").write_text('[[sessions]]\nname = "stream-a"\n'
                                        "sunshine_port_base = 47989\n")
            with mock.patch.dict(os.environ, environ(HOME=tmp), clear=True), \
                    contextlib.redirect_stdout(io.StringIO()) as buf:
                self.assertEqual(pm.main(["old.toml", "--out=-x.toml"]), 0)
            cp = next(x.strip() for x in buf.getvalue().splitlines()
                      if x.strip().startswith("cp -n"))
            self.assertEqual(tokens(cp)[:4], ["cp", "-n", "--", "-x.toml"])


if __name__ == "__main__":
    unittest.main()
