"""Tests of the sandbox root and HOME rules podstage_migrate.py applies as
the new program does (`config::folders`). Run:
python3 -m unittest discover -s tools/migrate"""

from __future__ import annotations

import contextlib
import io
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
from migrate_helpers import environ, pm  # noqa: E402


class Folders(unittest.TestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name).resolve()
        self.home = self.tmp / "home"
        self.home.mkdir()
        self.config = self.tmp / "xdg-config" / "podstage"
        self.data = self.tmp / "xdg-data" / "podstage"

    def convert(self, old: dict) -> tuple[dict, str]:
        cfg, notes = pm.convert({"config_version": 2, **old}, str(self.home),
                                str(self.config), str(self.data))
        return cfg, notes.render()

    def sandbox(self, **fields) -> dict:
        return {"name": "stream-a", "sunshine_port_base": 47989, **fields}

    def test_a_root_the_new_program_refuses_is_not_carried(self) -> None:
        cases = {
            "/": pm.ROOT_FOLDER,
            "~": pm.OVER_HOME,
            str(self.home.parent): pm.OVER_HOME,
            str(self.config / "boxes"): pm.CONFIG_FOLDER,
            str(self.config.parent): pm.CONFIG_FOLDER,
            str(self.data): pm.DATA_FOLDER,
            str(self.data.parent): pm.DATA_FOLDER,
            "/mnt": pm.MOUNT_BASE, "/media": pm.MOUNT_BASE, "/var/mnt": pm.MOUNT_BASE,
            "/run/media": pm.MOUNT_BASE, "/run/media/player": pm.MOUNT_BASE,
            str(self.data / "saves"): pm.STORES,
            "/tmp/boxes": pm.EMPTIED, "/var/tmp/boxes": pm.EMPTIED,
            "/dev/shm/boxes": pm.EMPTIED, "/run/boxes": pm.EMPTIED,
            "/usr/local/boxes": pm.SYSTEM, "/opt": pm.SYSTEM, "/srv": pm.SYSTEM,
            "/var/lib/boxes": pm.SYSTEM, "/root/boxes": pm.SYSTEM, "/etc/boxes": pm.SYSTEM,
        }
        for root, problem in cases.items():
            cfg, text = self.convert({"sessions_home_root": root,
                                      "sessions": [self.sandbox(),
                                                   self.sandbox(name="stream-b",
                                                                home="/srv/b",
                                                                sunshine_port_base=48300)]})
            self.assertNotIn("sandbox_root", cfg["app"], root)
            self.assertEqual([s["name"] for s in cfg["sandbox"]], ["stream-b"], root)
            self.assertIn(f"`sessions_home_root` {root!r}", text)
            self.assertIn(problem, text, root)

    def test_a_root_the_new_program_takes_is_carried(self) -> None:
        for root in ("/srv/boxes", str(self.data / "homes"), str(self.data / "homes" / "sub"),
                     "/run/media/player/disk/boxes", "/mnt/disk/boxes"):
            cfg, _ = self.convert({"sessions_home_root": root, "sessions": [self.sandbox()]})
            self.assertEqual(cfg["app"].get("sandbox_root"), root)
            self.assertEqual(len(cfg["sandbox"]), 1, root)

    def test_a_home_the_new_program_refuses_leaves_its_sandbox_out(self) -> None:
        (self.tmp / "to-home").symlink_to(self.home)
        (self.tmp / "to-saves").symlink_to(self.data / "saves")
        cases = {
            "~": pm.OVER_HOME, "/": pm.OVER_HOME, str(self.tmp / "to-home"): pm.OVER_HOME,
            str(self.config / "box"): pm.CONFIG_FOLDER, str(self.config): pm.CONFIG_FOLDER,
            str(self.config.parent): pm.CONFIG_FOLDER,
            str(self.data): pm.DATA_FOLDER, str(self.data.parent): pm.DATA_FOLDER,
            str(self.data / "saves" / "box"): pm.STORES, str(self.data / "overlays"): pm.STORES,
            str(self.tmp / "to-saves" / "box"): pm.STORES,
        }
        for home, problem in cases.items():
            cfg, text = self.convert({"sessions": [self.sandbox(home=home)]})
            self.assertEqual(cfg["sandbox"], [], home)
            self.assertIn(f"its HOME {home!r}", text)
            self.assertIn(problem, text, home)

    def test_a_home_below_the_sandbox_root_is_judged_where_it_lies(self) -> None:
        # The default root: `<data>/homes/<name>`; a link there into a store
        # is judged resolved, as the new program judges it.
        homes = self.data / "homes"
        homes.mkdir(parents=True)
        (homes / "stream-a").symlink_to(self.data / "saves")
        cfg, text = self.convert({"sessions": [self.sandbox()]})
        self.assertEqual(cfg["sandbox"], [])
        self.assertIn(f"its HOME {str(homes / 'stream-a')!r}", text)
        self.assertIn(pm.STORES, text)
        # A plain folder under a carried root is taken.
        cfg, _ = self.convert({"sessions_home_root": "/srv/boxes",
                               "sessions": [self.sandbox(home="folder")]})
        self.assertEqual(len(cfg["sandbox"]), 1)

    def test_a_default_root_the_new_program_refuses_ends_the_run(self) -> None:
        # No config loads while `<data>/homes` resolves to a refused folder.
        self.data.mkdir(parents=True)
        (self.data / "homes").symlink_to(self.home)
        with self.assertRaises(ValueError) as caught:
            self.convert({"sessions": [self.sandbox(home="/srv/a")]})
        self.assertIn(repr(str(self.data / "homes")), str(caught.exception))
        self.assertIn(pm.OVER_HOME, str(caught.exception))
        cfg, _ = self.convert({"sessions_home_root": "/srv/boxes", "sessions": []})
        self.assertEqual(cfg["app"]["sandbox_root"], "/srv/boxes")

    def test_a_refused_sandbox_folder_is_the_persons_step(self) -> None:
        # Root, HOME and default root: the text says the move is the
        # person's, what must hold afterwards, and names no command.
        _, root_text = self.convert({"sessions_home_root": "/mnt",
                                     "sessions": [self.sandbox()]})
        _, home_text = self.convert({"sessions": [self.sandbox(home="~")]})
        self.data.mkdir(parents=True)
        (self.data / "homes").symlink_to(self.home)
        with self.assertRaises(ValueError) as caught:
            self.convert({"sessions": [self.sandbox(home="/srv/a")]})
        for text in (root_text, home_text, str(caught.exception)):
            self.assertIn(pm.PERSONS_STEP, text)
            self.assertIn("is in none of the refused classes", text)
            self.assertNotIn("podstage sandbox", text)
            self.assertNotIn("Point that folder", text)

    def test_the_folders_come_from_the_xdg_variables_as_the_new_program_reads_them(self) -> None:
        old = self.tmp / "config.toml"
        old.write_text('config_version = 2\n[[sessions]]\nname = "stream-a"\n'
                       f'home = "{self.tmp}/data/podstage/saves/x"\n'
                       "sunshine_port_base = 47989\n")
        for value, refused in ((str(self.tmp / "data"), True), ("relative", False), ("", False)):
            with mock.patch.dict(os.environ, environ(HOME=str(self.home), XDG_DATA_HOME=value),
                                 clear=True), contextlib.redirect_stdout(io.StringIO()) as buf:
                self.assertEqual(pm.main([str(old), "--dry-run",
                                          "--out", str(self.tmp / "o.toml")]), 0)
            self.assertEqual(pm.STORES in buf.getvalue(), refused, value)


if __name__ == "__main__":
    unittest.main()
