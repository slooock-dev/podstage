"""The `host_lock` cases of podstage_migrate.py, built from its table
`CONSTRUCTS`, and patterns the new core refuses. Printed as JSON for
crates/core/tests/migrate_output.rs, which loads every carried case in the
core and checks the verdict on each refused one.

Per row and sample: the sample alone, nested in a counted repeat, and
under (?i), each at the model's limit: the largest count the script still
carries; where the count cap ends the search first, the repeat is wrapped
in one more, so the size model ends it. Rows that wrap or repeat also nest
into themselves to the depth model's limit. With them runs a fixed sample
of the cross product: the first sample of every row inside the first
structure of every row, and every structure inside every other around a
literal. `--cross` prints the whole product (every sample inside every
structure, and every row inside every pair of structures) for the ignored
test that loads it.

Searches the script's own verdict; reads no config.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path
from typing import Callable

sys.path.insert(0, str(Path(__file__).resolve().parent))
import podstage_migrate as pm  # noqa: E402

DEPTH_MAX = 40
FORMS = ("alone", "nested", "folded")

# Patterns the new core refuses as Python writes them, with the script's
# verdict: "refused" (the game is left out) or "rewritten" (capturing and
# named groups are written as non-capturing groups, and the written
# pattern loads).
CORE_REFUSES = [
    ("(?:.{0,50}){30}", "refused"), (".{600}x.{600}", "refused"),
    ("(?:.{1000}){2}", "refused"), ("(?:x.{30}){40}", "refused"),
    ("(?s)(?:.{500}){3}", "refused"), ("(?i:.){2000}", "refused"),
    ("x|y(?:q|r(?:q|r(?:q|r(?:q|r(?:q|r(?:q|r(?:q|r[ab]*)*)*)*)*)*)*)*", "refused"),
    (r"(?:\w{8}){8}", "refused"), ("a{100000}", "refused"), ("(?:abc){20000}", "refused"),
    ("[\\<]x{2000}", "refused"), ("(?:(?:a|){10}){819}", "refused"),
    (r"(?:\U0001F600{0,10}){819}", "refused"), (r"(?:(?:\U0001F600?){10}){819}", "refused"),
    (r"(?:(?:\xe9|){10}){819}", "refused"), (r"(?:\U0001F600{10}|){819}", "refused"),
    ("(?:((a)){10}){819}", "rewritten"), ("(?:(((a))){10}){819}", "rewritten"),
    ("(?:((((a)))){10}){819}", "rewritten"), ("(?:(?P<x>(?P<y>a)){10}){819}", "rewritten"),
    ("(?:(?:(a)|(b)){10}){409}", "rewritten"), ("(?:(?:((a))|b){10}){409}", "rewritten"),
    ("(?:(?:a|(?:)){10}){819}", "refused"), ("(?:(?:(?:)|a){10}){819}", "refused"),
    ("(?:(?:a|()){10}){819}", "refused"), ("(?:(?:(?:)|(?:)|a){10}){819}", "refused"),
    ("(?:(?:a|(?:(?:))){10}){819}", "refused"), ("(?:(?:a|(?:){3}){10}){819}", "refused"),
    ("(?:(?:(?:a|(?:)){10}|b){10}){74}", "refused"),
]


def accepted(pattern: str) -> bool:
    return pm.translate_pattern(pattern)[0] is not None


def script_verdict(pattern: str) -> str:
    """"refused", "rewritten" (written without capturing or named groups)
    or "carried" (anything else)."""
    text = pm.translate_pattern(pattern)[0]
    if text is None:
        return "refused"
    if text != pattern and "(" not in text.replace("(?:", ""):
        return "rewritten"
    return "carried"


def largest(make: Callable[[int], str], lo: int, hi: int) -> str | None:
    """The pattern of the biggest n in lo..hi the script accepts (accepted
    is monotone in n), None when even `lo` is refused."""
    if not accepted(make(lo)):
        return None
    while lo < hi:
        mid = (lo + hi + 1) // 2
        if accepted(make(mid)):
            lo = mid
        else:
            hi = mid - 1
    return make(lo)


def at_limit(item: str, prefix: str = "") -> str | None:
    """`prefix + item{n}` with the largest n the script carries. While n is
    the count cap, the item is wrapped as `(?:item{cap})` and searched
    again, so the size model ends the search. None when n = 1 is refused."""
    best = largest(lambda n: f"{prefix}{item}{{{n}}}", 1, pm.COUNT_MAX)
    while best is not None and best.endswith(f"{{{pm.COUNT_MAX}}}"):
        item = f"(?:{item}{{{pm.COUNT_MAX}}})"
        deeper = largest(lambda n: f"{prefix}{item}{{{n}}}", 1, pm.COUNT_MAX)
        if deeper is None:
            break
        best = deeper
    return best


def item(c: pm.Construct, sample: str) -> str:
    """The sample as one item a repeat applies to."""
    if c.place == "anchor":
        return f"(?:{sample})"
    if c.place == "wrap":
        return sample.replace("{}", "a")
    if c.place == "repeat":
        return f"(?:a{sample})"
    if c.place == "prefix":
        return "a"
    return sample


def prefix(c: pm.Construct, sample: str) -> str:
    return sample if c.place == "prefix" else ""


def wrapper(c: pm.Construct, sample: str) -> Callable[[str], str] | None:
    """The structure of a wrap or repeat sample around one item, itself one
    item; None for other rows."""
    if c.place == "wrap":
        return lambda x: sample.replace("{}", x)
    if c.place == "repeat":
        return lambda x: f"(?:{x}{sample})"
    return None


def own_cases(c: pm.Construct) -> dict[str, list[str]]:
    """The cases of one row by form; a form a sample has no carried case
    in is missing for that sample."""
    forms: dict[str, list[str | None]] = {"alone": [], "nested": [], "folded": [], "deep": []}
    for s in c.samples:
        it, pre = item(c, s), prefix(c, s)
        forms["alone"].append(at_limit(it, pre))
        # An item too large for ten copies (`\w`) is nested by two.
        forms["nested"].append(at_limit(f"(?:{it}{{10}})", pre)
                               or at_limit(f"(?:{it}{{2}})", pre))
        forms["folded"].append(at_limit(it, "(?i)" + pre))
        if c.place == "prefix":
            forms["alone"].append(at_limit(".", pre))
        wrap = wrapper(c, s)
        if wrap is not None:
            forms["deep"].append(largest(lambda k, w=wrap: nest(w, k, "a"), 1, DEPTH_MAX))
    if c.place == "atom":
        forms["deep"].append(largest(lambda d: groups(c.samples[0], d), 1, DEPTH_MAX))
    if c is pm.CONSTRUCTS["alternation"]:
        for fold in ("", "(?i)"):
            forms["alone"].append(largest(lambda n, f=fold: f + words(n), 1, 20000))
    return {k: [p for p in v if p is not None] for k, v in forms.items()}


def nest(wrap: Callable[[str], str], k: int, inner: str) -> str:
    for _ in range(k):
        inner = wrap(inner)
    return inner


def groups(atom: str, depth: int) -> str:
    """Alternation, concatenation and repeat at every level of the nest."""
    inner = atom + "*"
    for _ in range(depth):
        inner = f"(?:q|r{inner})*"
    return "x|y" + inner


def words(n: int) -> str:
    return "|".join(f"word{i:05d}" for i in range(n))


def items(all_samples: bool) -> list[tuple[str, str]]:
    """(prefix, item) of every row, every sample or the first."""
    out = []
    for c in pm.CONSTRUCTS.values():
        for s in c.samples if all_samples else c.samples[:1]:
            out.append((prefix(c, s), item(c, s)))
    return out


def wrappers(all_samples: bool) -> list[Callable[[str], str]]:
    out = []
    for c in pm.CONSTRUCTS.values():
        for s in c.samples if all_samples else c.samples[:1]:
            wrap = wrapper(c, s)
            if wrap is not None:
                out.append(wrap)
    return out


def cross(full: bool) -> list[str | None]:
    """Every row inside every structure (one deep: every sample with
    `full`, the first one without) and inside every pair of structures
    (two deep: every row's first sample with `full`, the literal `a`
    without); plain and under (?i). Each at the model's limit."""
    out: list[str | None] = []
    firsts, wraps = items(False), wrappers(False)
    for fold in ("", "(?i)"):
        for pre, it in items(full):
            for w in wrappers(full):
                out.append(at_limit(w(it), fold + pre))
        inner = firsts if full else [("", "a")]
        for w1 in wraps:
            for w2 in wraps:
                for pre, it in inner:
                    out.append(at_limit(w1(w2(it)), fold + pre))
                out.append(largest(lambda k, a=w1, b=w2: fold + nest(lambda x: a(b(x)), k, "a"),
                                   1, DEPTH_MAX))
    return out


def unique(patterns) -> list[str]:
    return list(dict.fromkeys(p for p in patterns if p is not None))


def main() -> None:
    if sys.argv[1:] == ["--cross"]:
        json.dump({"carried": unique(cross(True))}, sys.stdout)
        return
    carried: list[str] = []
    rows: dict[str, int] = {}
    for name, c in pm.CONSTRUCTS.items():
        cases = unique(p for form in own_cases(c).values() for p in form)
        rows[name] = len(cases)
        carried += cases
    carried = unique(carried + cross(False))
    wrong = [p for p, verdict in CORE_REFUSES if script_verdict(p) != verdict]
    assert not wrong, f"a pattern the core refuses has another verdict: {wrong}"
    json.dump({"carried": carried, "core_refuses": CORE_REFUSES, "rows": rows}, sys.stdout)


if __name__ == "__main__":
    main()
