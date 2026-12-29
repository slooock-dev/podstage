"""Tests of docs/migrating-with-an-agent.md: what an agent that follows it
line by line does before it has a yes.
Run: python3 -m unittest discover -s tools/migrate"""

from __future__ import annotations

import re
import unittest
from pathlib import Path

GUIDE = Path(__file__).resolve().parents[2] / "docs" / "migrating-with-an-agent.md"

# A line that changes or names a change to what the person has.
CHANGE = re.compile(r"\b(stop|disable|rm|remove|removes|mv|rmdir)\b|\bRun the data-folder\b",
                    re.IGNORECASE)
ASKS = re.compile(r"\b[Aa]sk\b.*\bwait\b")


class Guide(unittest.TestCase):
    def setUp(self) -> None:
        self.text = GUIDE.read_text(encoding="utf-8")

    def test_guide_asks_before_every_stop_and_removal(self) -> None:
        # Per section: an asking line of an earlier section does not cover a
        # later step. A heading is a title and no step.
        asked, seen = False, 0
        for number, line in enumerate(self.text.splitlines(), 1):
            if line.startswith("#"):
                asked = False
                continue
            asked = asked or bool(ASKS.search(line))
            if CHANGE.search(line):
                seen += 1
                self.assertTrue(asked, f"line {number} comes before the question: {line}")
        self.assertGreater(seen, 4)

    def test_guide_lists_containers_and_names_them_in_the_question(self) -> None:
        listing = "podman ps --filter name=podstage --format '{{.Names}}'"
        question = self.text.index("Wait for a yes.")
        self.assertIn(listing, self.text[:question])
        asked = " ".join(self.text[:question].split())
        for named in ("podstage-web.service", "each sandbox whose status is `running`",
                      "every listed container"):
            self.assertIn(named, asked)

    def test_guide_host_lock_question_is_informed(self) -> None:
        # The lock guards a prefix against a second writer; "yes" to an
        # either/or picks nothing.
        asked = " ".join(self.text.split())
        self.assertIn("a launch is no longer blocked by a desktop process", asked)
        self.assertIn("remove the line, remove the table, or neither", asked)

    def test_guide_heading_and_spellings(self) -> None:
        first = next(x for x in self.text.splitlines() if x.startswith("## "))
        self.assertIn("ask, then stop the old program", first)
        self.assertNotIn("${XDG_CONFIG_HOME", self.text)
        self.assertNotIn("lies in none of", self.text)
        self.assertIn("is in none of the refused classes", " ".join(self.text.split()))


if __name__ == "__main__":
    unittest.main()
