"""Tests of the host_lock pattern model of podstage_migrate.py: its table of
constructs, the rewrites and refusals, and edges.py built from the table.
Run: python3 -m unittest discover -s tools/migrate"""

from __future__ import annotations

import ast
import re
import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
from migrate_helpers import HERE, convert_text, pm  # noqa: E402
import edges  # noqa: E402


def sample_pattern(c: pm.Construct, sample: str) -> str:
    """The smallest pattern that holds the sample."""
    return edges.prefix(c, sample) + edges.item(c, sample)


def carried(pattern: str) -> bool:
    return pm.translate_pattern(pattern)[0] is not None


# The escapes whose class each engine takes from its own Unicode data, and
# a flag group that turns case folding on: the constructs that match some
# characters differently in Python and in the new program.
_UNICODE_ESCAPE = re.compile(r"\\[wWsSbBdD]")
_FOLD_ON = re.compile(r"\(\?[a-zA-Z]*i")


def differs(sample: str) -> bool:
    return bool(_UNICODE_ESCAPE.search(sample) or _FOLD_ON.search(sample))


def game_notes(pattern: str) -> str:
    _, notes = convert_text({"config_version": 2, "sessions": [], "games": [
        {"id": "example-game", "name": "Example Game", "kind": "native",
         "target": "/opt/run", "host_lock": pattern}]})
    return notes.render()


class Table(unittest.TestCase):
    """The accepted set and the cases are one table: a construct without a
    row is refused, and a row without cases fails here."""

    def test_every_accepting_branch_takes_a_row_of_the_table(self) -> None:
        # Every row has a branch that takes it, and every branch names a row.
        tree = ast.parse((HERE / "podstage_migrate.py").read_text(encoding="utf-8"))
        names = []
        for node in ast.walk(tree):
            if isinstance(node, ast.Call) and getattr(node.func, "id", None) == "take":
                self.assertEqual(len(node.args), 2, ast.unparse(node))
                self.assertIsInstance(node.args[0], ast.Constant, ast.unparse(node))
                names.append(node.args[0].value)
        self.assertTrue(names)
        self.assertEqual(set(names), set(pm.CONSTRUCTS))

    def test_without_rows_nothing_is_written(self) -> None:
        # The output is written only by `take`, which needs a row, and by
        # `close`, which ends what a row opened: an empty table carries no
        # pattern at all.
        corpus = [sample_pattern(c, s) for c in pm.CONSTRUCTS.values() for s in c.samples]
        corpus += [p for p, _ in edges.CORE_REFUSES] + ["(?i)a|b", "x", "|", "(?i)", "[]]"]
        with mock.patch.dict(pm.CONSTRUCTS, clear=True):
            for pattern in corpus:
                self.assertIsNone(pm.translate_pattern(pattern)[0], pattern)

    def test_each_sample_is_carried_through_its_row(self) -> None:
        for name, c in pm.CONSTRUCTS.items():
            for s in c.samples:
                text, why, used = pm.read_pattern(sample_pattern(c, s))
                self.assertIsNotNone(text, (name, s, why))
                self.assertIn(name, used, s)

    def test_without_its_row_no_sample_is_carried(self) -> None:
        for name, c in pm.CONSTRUCTS.items():
            with mock.patch.dict(pm.CONSTRUCTS):
                del pm.CONSTRUCTS[name]
                for s in c.samples:
                    text, why, _ = pm.read_pattern(sample_pattern(c, s))
                    self.assertIsNone(text, (name, s))
                    self.assertIn("no tested case", why)

    def test_edges_has_cases_of_every_row_alone_nested_and_folded(self) -> None:
        for name, c in pm.CONSTRUCTS.items():
            cases = edges.own_cases(c)
            for form in edges.FORMS:
                self.assertTrue(cases[form], (name, form))
                for pattern in cases[form]:
                    text, _, used = pm.read_pattern(pattern)
                    self.assertIsNotNone(text, pattern)
                    self.assertIn(name, used, pattern)
                    if form == "folded":
                        self.assertTrue(pattern.startswith("(?i)"), pattern)

    def test_cases_are_at_the_limit(self) -> None:
        # One more in the outer count is refused: the model, not the search,
        # ends each case.
        for name in ("literal", "perl-class-word", "group-capture", "alternation-empty", "lazy"):
            for pattern in edges.own_cases(pm.CONSTRUCTS[name])["nested"]:
                m = re.search(r"\{(\d+)\}$", pattern)
                more = pattern[:m.start()] + "{" + str(int(m.group(1)) + 1) + "}"
                self.assertFalse(carried(more), more)

    def test_a_row_says_every_rewrite_it_makes(self) -> None:
        # A sample is written as read unless a row it went through names a
        # rewrite, so the note on the entry names each change.
        for name, c in pm.CONSTRUCTS.items():
            for s in c.samples:
                pattern = sample_pattern(c, s)
                text, _, used = pm.read_pattern(pattern)
                rewrites = [r for r in used if pm.CONSTRUCTS[r].rewrite]
                self.assertEqual(text != pattern, bool(rewrites), (name, s, text))

    def test_a_row_names_the_difference_of_its_constructs(self) -> None:
        # A row is all constructs that match some characters differently in
        # the new program, with the sentence that says which, or none.
        for name, c in pm.CONSTRUCTS.items():
            kinds = {differs(s) for s in c.samples}
            self.assertEqual(len(kinds), 1, name)
            self.assertEqual(bool(c.difference), kinds.pop(), name)

    def test_each_row_has_its_own_sentence(self) -> None:
        # Pinned per row: (the rewrite sentence, the start of the difference
        # sentence). A row that takes another row's sentence tells the person
        # something false about their pattern, silently.
        digit, word = "`\\d` and `\\D`:", "`\\w`, `\\W`, `\\b` and `\\B`:"
        space, fold = "`\\s` and `\\S`:", "The `i` flag:"
        capturing = "capturing groups are written as non-capturing groups"
        said = {
            "literal-brace": ("a `{` that starts no count is written `\\{`", ""),
            "perl-class-digit": ("", digit),
            "perl-class-word": ("", word),
            "perl-class-space": ("", space),
            "escape-angle": ("`\\<` and `\\>` are written `<` and `>`", ""),
            "escape-non-ascii": ("an escaped non-ASCII character is written without the "
                                 "backslash", ""),
            "escape-word-boundary": ("", word),
            "escape-end": ("`\\Z` is written `\\z`", ""),
            "item-perl-class-digit": ("", digit),
            "item-perl-class-word": ("", word),
            "item-perl-class-space": ("", space),
            "item-escape-angle": ("`\\<` and `\\>` in a class are written `<` and `>`", ""),
            "item-escape-non-ascii": ("an escaped non-ASCII character in a class is written "
                                      "without the backslash", ""),
            "item-bracket": ("a `[` in a class is written `\\[`", ""),
            "item-close-first": ("a `]` first in a class is written `\\]`", ""),
            "item-doubled": ("`&&` and `~~` in a class are written `&\\&` and `~\\~`", ""),
            "group-capture": (capturing, ""),
            "group-named": ("named groups are written as non-capturing groups", ""),
            "group-flags-fold": ("", fold),
            "flags-fold": ("", fold),
            "repeat-open-min": ("`{,n}` is written `{0,n}`", ""),
        }
        for name, c in pm.CONSTRUCTS.items():
            rewrite, lead = said.get(name, ("", ""))
            self.assertEqual(c.rewrite, rewrite, name)
            self.assertEqual(c.difference[:len(lead)] if lead else c.difference, lead, name)
        self.assertLessEqual(set(said), set(pm.CONSTRUCTS))

    def test_the_note_says_each_difference_and_only_then(self) -> None:
        for name, c in pm.CONSTRUCTS.items():
            for s in c.samples:
                pattern = sample_pattern(c, s)
                used = pm.read_pattern(pattern)[2]
                said = {pm.CONSTRUCTS[r].difference for r in used} - {""}
                text = game_notes(pattern)
                self.assertEqual(pm.DIFFERS in text, bool(said), (name, s))
                for sentence in said:
                    self.assertEqual(text.count(sentence), 1, (name, s))


class Rewrites(unittest.TestCase):
    def test_groups_are_written_as_non_capturing_and_said(self) -> None:
        self.assertEqual(pm.translate_pattern("(a)(?P<name>b)c")[0], "(?:a)(?:b)c")
        self.assertEqual(pm.translate_pattern("(?P<n>x)+")[0], "(?:x)+")
        self.assertEqual(pm.translate_pattern("((a)|b)*")[0], "(?:(?:a)|b)*")
        cfg, notes = convert_text({"config_version": 2, "sessions": [], "games": [
            {"id": "example-game", "name": "Example Game", "kind": "native",
             "target": "/opt/run", "host_lock": "run(\\.sh|(?P<ext>\\.bin))"}]})
        self.assertEqual(cfg["game"][0]["host_lock"], "run(?:\\.sh|(?:\\.bin))")
        text = notes.render()
        self.assertIn("capturing groups are written as non-capturing groups", text)
        self.assertIn("named groups are written as non-capturing groups", text)
        for refused in (r"(a)\1", r"(?P<n>a)(?P=n)", r"(a)(?(1)b|c)"):
            self.assertIsNone(pm.translate_pattern(refused)[0], refused)

    def test_differences_name_the_characters(self) -> None:
        text = game_notes(r"(?i)\w+\s\bfile\d")
        for named in ("²", "½", "U+200D", "U+001C", "İ", "ı", "Unicode version"):
            self.assertIn(named, text)
        self.assertNotIn(pm.DIFFERS, game_notes(r"run\.sh"))

    def test_counts_are_written_as_read(self) -> None:
        # The new engine reads leading zeros in a count as Python does.
        for pattern, written in (("a{03}", "a{03}"), ("a{02,05}", "a{02,05}"),
                                 ("a{002,}", "a{002,}"), ("a{,04}", "a{0,04}"),
                                 ("a{,}", "a{0,}"), ("a{0003}?", "a{0003}?")):
            self.assertEqual(pm.translate_pattern(pattern)[0], written)

    def test_empty_groups_are_refused(self) -> None:
        for refused in ("()", "(?:)", "(?P<n>)", "(?i:)", "(?:(?:))", "(?:){3}", "a|(?:)",
                        "(?:a|())", "x()y", "(?:(?:)|a)*"):
            text, why, _ = pm.read_pattern(refused)
            self.assertIsNone(text, refused)
            self.assertIn("empty group", why)
        for fine in ("(?:|)", "(?:a|)", "a|", "|a", "(?:^)"):
            self.assertTrue(carried(fine), fine)

    def test_each_pattern_the_core_refuses_has_its_verdict(self) -> None:
        for pattern, verdict in edges.CORE_REFUSES:
            text = pm.translate_pattern(pattern)[0]
            if verdict == "refused":
                self.assertIsNone(text, pattern)
            else:
                self.assertEqual(verdict, "rewritten")
                self.assertEqual(text, re.sub(r"\((?!\?:)(?:\?P<\w+>)?", "(?:", pattern))
                self.assertNotIn("(", text.replace("(?:", ""))
        self.assertEqual(
            pm.translate_pattern("(?:(?P<x>(?P<y>a)){10}){819}")[0],
            "(?:(?:(?:a)){10}){819}")

    def test_host_lock_rewrites_and_refusals(self) -> None:
        same = {r"a|b": r"a|b", r"x\Z": r"x\z", r"a{,3}": r"a{0,3}", r"a{2,}": r"a{2,}",
                r"a{x}": r"a\{x}", r"{": r"\{", r"[a&&b]": r"[a&\&b]",
                r"[[:alpha:]]": r"[\[:alpha:]]", r"\<w\>": r"<w>", r"(?i)x": r"(?i)x",
                r"(?P<n>x)+": r"(?:x)+", r"[]a]": r"[\]a]", r"a{1,2}?": r"a{1,2}?",
                r"a{,}": r"a{0,}", "[\\é]": "[é]"}
        for old, new in same.items():
            self.assertEqual(pm.translate_pattern(old), (new, ""), old)
        refused = [r"(?=x)", r"(?!x)", r"(?<=x)", r"(?<!x)", r"(a)\1", r"(?P<n>a)(?P=n)",
                   r"(?(1)a|b)", r"(?>a)", r"(?#c)", r"(?a)x", r"(?L)x", r"(?x) a", r"a*+",
                   r"a++", r"a?+", r"\N{DIGIT ONE}", r"\Gx", r"\h", r"\0", r"[\b]",
                   r"\w{100}", r"(?:\w{8}){8}", ".{3000}", "a{100000}", "(?:abc){20000}",
                   "(?:" * 18 + "a" + ")*" * 18, r"[--a]", "[a", "(a", "\\\x01"]
        for old in refused:
            self.assertIsNone(pm.translate_pattern(old)[0], old)
        for fine in (r".{100}", r"(\d){20}", r"\w{4}", "(?:" * 5 + "a" + ")*" * 5):
            self.assertIsNotNone(pm.translate_pattern(fine)[0], fine)


class Patterns(unittest.TestCase):
    def test_a_class_python_and_the_new_engine_read_alike_or_not_at_all(self) -> None:
        import warnings
        # Python reads `--` as a range from "-" to "a": "5" is in it. The new engine
        # reads `--` as a set difference, so the script carries no such class.
        self.assertTrue(re.search(r"[--a]", "5"))
        self.assertIsNone(pm.translate_pattern(r"[--a]")[0])
        # `&&` is two literal ampersands in Python; the rewrite keeps that meaning.
        with warnings.catch_warnings():
            warnings.simplefilter("ignore", FutureWarning)
            self.assertTrue(re.search(r"[a&&b]", "&"))
            self.assertFalse(re.search(r"[a&&b]", "q"))
        self.assertEqual(pm.translate_pattern(r"[a&&b]")[0], r"[a&\&b]")

    def test_escapes_are_carried_only_where_the_new_syntax_takes_them(self) -> None:
        # `\<` and `\>` are word boundaries in the new syntax, even in a class
        # where they are an error: the literal is written without the escape.
        self.assertEqual(pm.translate_pattern(r"[\<\>]")[0], "[<>]")
        self.assertEqual(pm.translate_pattern(r"\<a\>")[0], "<a>")
        self.assertEqual(pm.translate_pattern(r"\.\ \/\-")[0], r"\.\ \/\-")
        for refused in (r"\e", r"\1", r"[\b]", r"[\A]", r"[\Z]", r"\x4", r"\ué"):
            self.assertIsNone(pm.translate_pattern(refused)[0], refused)

    def test_escapes_are_priced_by_code_point_and_surrogates_refused(self) -> None:
        for refused in (r"\ud800", r"[\ud800]", r"\U0000dfff"):
            self.assertIsNone(pm.translate_pattern(refused)[0], refused)
        for fine in (r"\x41", r"\u65e5", r"\U0001F600"):
            self.assertIsNotNone(pm.translate_pattern(fine)[0], fine)

    def test_python_refusals_come_first(self) -> None:
        for refused in ("a{2,1}", "a|?", "(?:a|*)", "*a"):
            self.assertIsNone(pm.translate_pattern(refused)[0], refused)

    def test_a_negated_perl_class_costs_at_least_its_escape(self) -> None:
        def limit(atom: str) -> int:
            best = edges.largest(lambda n: f"{atom}{{{n}}}", 1, 1000)
            return int(re.search(r"\{(\d+)\}", best).group(1)) if best else 0

        self.assertLessEqual(limit(r"[^\d]"), limit(r"\D"))
        self.assertLessEqual(limit(r"[^\s]"), limit(r"\S"))
        self.assertLessEqual(limit(r"[^\w]"), limit(r"\W"))
        self.assertLessEqual(limit(r"[^\D]"), limit(r"\d"))

    def test_dollar_is_said(self) -> None:
        cfg, notes = convert_text({"config_version": 2, "sessions": [], "games": [
            {"id": "example-game", "name": "Example Game", "kind": "native",
             "target": "/x", "host_lock": "run$"},
            {"id": "demo-racer", "name": "Demo Racer", "kind": "native",
             "target": "/y", "host_lock": r"run[$]|\$"}]})
        text = notes.render()
        self.assertEqual(text.count("final newline"), 1)
        self.assertIn("game 'Example Game' (example-game):\n  - `host_lock` has a `$`", text)


if __name__ == "__main__":
    unittest.main()
