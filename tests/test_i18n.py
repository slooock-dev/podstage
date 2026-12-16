"""Tests for the GUI translation layer (stdlib-only, no PyQt6 needed)."""

import ast
import pathlib
import re
import string

import pytest

from podstage import resources
from podstage.ui import codes, i18n
from podstage.ui.translations import de

UI_DIR = pathlib.Path(i18n.__file__).parent
CLIENT_UI_DIR = UI_DIR.parent / "client" / "ui"
WEB_DIR = resources.ROOT / "assets" / "web"
# First argument of t("...") or t('...') in the web front end. Escapes are
# reduced to the escaped character; call sites pass plain literals.
_WEB_T = re.compile(r"""\bt\(\s*(?:"((?:[^"\\\n]|\\.)*)"|'((?:[^'\\\n]|\\.)*)')""")
LOCALE_VARS = ("PS_LANG", "LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE")


def _clear_locale(monkeypatch):
    for v in LOCALE_VARS:
        monkeypatch.delenv(v, raising=False)


def _tr_keys(path: pathlib.Path) -> set[str]:
    keys: set[str] = set()
    for node in ast.walk(ast.parse(path.read_text())):
        if (isinstance(node, ast.Call) and isinstance(node.func, ast.Name)
                and node.func.id == "tr" and node.args
                and isinstance(node.args[0], ast.Constant)
                and isinstance(node.args[0].value, str)):
            keys.add(node.args[0].value)
    return keys


def _web_keys(path: pathlib.Path) -> set[str]:
    return {re.sub(r"\\(.)", r"\1", dq or sq)
            for dq, sq in _WEB_T.findall(path.read_text())}


def _source_keys() -> set[str]:
    """Every literal string passed as the first arg to tr() across the
    desktop and Deck client UIs and to t() in the web front end, plus the
    code texts that ui.codes passes to tr() by lookup."""
    keys: set[str] = (set(codes.BLOCKER_TEXT.values()) | set(codes.GAME_STATUS_TEXT.values())
                      | set(codes.GAME_KIND_TEXT.values()))
    for p in UI_DIR.rglob("*.py"):
        if p.name == "i18n.py" or "translations" in p.parts:
            continue
        keys |= _tr_keys(p)
    for p in CLIENT_UI_DIR.glob("*.py"):
        keys |= _tr_keys(p)
    for pattern in ("*.mjs", "*.html"):
        for p in WEB_DIR.rglob(pattern):
            keys |= _web_keys(p)
    return keys


def _fields(s: str) -> set[str]:
    return {name for _, name, _, _ in string.Formatter().parse(s) if name}


@pytest.fixture(autouse=True)
def _restore_language():
    yield
    i18n.set_language("en")  # explicit override wins → deterministic reset


# -- language detection -----------------------------------------------------

def test_default_is_english(monkeypatch):
    _clear_locale(monkeypatch)
    assert i18n.detect() == "en"


def test_ds_lang_env_override(monkeypatch):
    _clear_locale(monkeypatch)
    monkeypatch.setenv("LANG", "en_US.UTF-8")
    monkeypatch.setenv("PS_LANG", "de")
    assert i18n.detect() == "de"


def test_explicit_override_beats_env(monkeypatch):
    _clear_locale(monkeypatch)
    monkeypatch.setenv("PS_LANG", "de")
    assert i18n.detect("en") == "en"


def test_auto_falls_through_to_locale(monkeypatch):
    _clear_locale(monkeypatch)
    monkeypatch.setenv("LANG", "de_DE.UTF-8")
    assert i18n.detect("auto") == "de"


def test_locale_variants_normalize(monkeypatch):
    _clear_locale(monkeypatch)
    for value in ("de", "de_DE.UTF-8", "de-DE", "de:en"):
        monkeypatch.setenv("LANG", value)
        assert i18n.detect() == "de", value


def test_unknown_language_falls_back_to_english(monkeypatch):
    _clear_locale(monkeypatch)
    monkeypatch.setenv("LANG", "fr_FR.UTF-8")
    assert i18n.detect() == "en"


def test_set_language_and_current(monkeypatch):
    _clear_locale(monkeypatch)
    assert i18n.set_language("de") == "de"
    assert i18n.tr("Preview") == "Vorschau"
    assert i18n.set_language("en") == "en"
    assert i18n.tr("Preview") == "Preview"


# -- translation lookup -----------------------------------------------------

def test_tr_english_is_identity():
    i18n.set_language("en")
    assert i18n.tr("Preview") == "Preview"


def test_tr_german_lookup():
    i18n.set_language("de")
    assert i18n.tr("Preview") == "Vorschau"


def test_tr_missing_falls_back_to_source():
    i18n.set_language("de")
    assert i18n.tr("a string with no translation") == "a string with no translation"


def test_tr_formats_named_fields():
    i18n.set_language("de")
    assert i18n.tr("Profile '{name}' saved.", name="deck") == "Profil 'deck' gespeichert."
    i18n.set_language("en")
    assert i18n.tr("Profile '{name}' saved.", name="deck") == "Profile 'deck' saved."


# -- catalog integrity ------------------------------------------------------

# Source strings without a German entry. Most read the same in German; the
# rest are open. The set only shrinks: a new string needs its de.py entry
# (identical text included), and a key leaving this state must leave here.
MISSING_DE = {
    "Autostart", "DualSense (PS5)", "DualShock 4 (PS4)", "Gamepad",
    "Host", "Host | {path}", "Linux", "Login", "Logo", "Logs", "Name", "Overlay",
    "Pairings", "Pause", "Performance", "Port", "Proton", "Sandbox",
    "Sandbox {name} | {path}", "Session", "Setup", "Snapshots", "Start", "Stop",
    "Switch Pro", "Updates", "Xbox 360", "Xbox One", "Xbox Series",
}


def test_every_source_string_has_a_german_entry():
    missing = _source_keys() - set(de.TEXTS)
    assert missing - MISSING_DE == set(), "add these to de.py"
    assert MISSING_DE - missing == set(), "drop these from MISSING_DE"


def test_web_scan_reads_both_quote_styles(tmp_path):
    p = tmp_path / "x.mjs"
    p.write_text('t("Sign in"); t(\'It\\\'s {n}\', { n }); split("no"); t(name);\n')
    assert _web_keys(p) == {"Sign in", "It's {n}"}


def test_web_front_end_strings_are_scanned():
    assert "Sign in" in _source_keys()


def test_no_orphan_translations():
    """Every German key must correspond to a real tr() call (catches typos)."""
    orphans = set(de.TEXTS) - _source_keys()
    assert not orphans, f"de.py has keys not used in the UI: {orphans}"


def test_placeholders_match_across_languages():
    for src, dst in de.TEXTS.items():
        assert _fields(src) == _fields(dst), f"placeholder mismatch for {src!r}"


# -- shared text rules (R4, R5) ---------------------------------------------

def test_blocker_texts_name_no_pages():
    """The blocker sentence states the state; the button beside it carries
    the action. A page name does not exist on the web and Deck surfaces."""
    named = {c: t for c, t in codes.BLOCKER_TEXT.items() if "page" in t.lower()}
    assert not named, named


def test_blocker_texts_are_short():
    long = {c: t for c, t in codes.BLOCKER_TEXT.items() if len(t) > 90}
    assert not long, long


def test_no_cli_as_only_way_out():
    bad = {k for k in _source_keys()
           if "podstage web invite" in k or "podstage sandbox setup" in k}
    assert not bad, bad


# -- German terms --------------------------------------------------------------

# One German word per concept, matching the desktop: Session (compounds:
# Session-Start), Präfix, Konto, anmelden. Whole words, any case; the
# placeholders ({prefix}) are English field names, not text.
# Suffixes count (eingeloggte, Prefixe, Accountdaten); Sitzung also as the
# end of a compound (Spielsitzung). No leading part for prefix: WINEPREFIX
# is the variable's name.
_OFF_TERMS = re.compile(r"\b(?:\w*sitzung\w*|prefix\w*|account\w*|einlogg\w*|eingeloggt\w*)\b",
                        re.IGNORECASE)


def test_german_uses_one_term_per_concept():
    bad = {k: v for k, v in de.TEXTS.items()
           if _OFF_TERMS.search(re.sub(r"\{\w*\}", "", v))}
    assert not bad, bad


def test_german_term_guard_matches_words_not_parts():
    words = ("Sitzung", "Sitzungsstart", "Login-Sitzung", "Spielsitzung", "Prefix", "Prefixe",
             "Account", "Accountdaten", "einloggen", "Eingeloggt", "eingeloggte",
             "WINEPREFIX", "{prefix}", "Konto", "Präfix", "Session-Start", "anmelden")
    hits = [w for w in words if _OFF_TERMS.search(re.sub(r"\{\w*\}", "", w))]
    assert hits == list(words[:11])


_LOWER_MOONLIGHT = re.compile(r"\bmoonlight\b")
_CODE_SPAN = re.compile(r"`moonlight (?:pair|list)\b[^`]*`")


def _lower_moonlight(text: str) -> bool:
    return bool(_LOWER_MOONLIGHT.search(_CODE_SPAN.sub("", text)))


def test_moonlight_is_capitalised():
    """The product is "Moonlight"; lowercase appears only in backticked commands."""
    bad = [k for k in _source_keys() | set(de.TEXTS.values()) if _lower_moonlight(k)]
    assert not bad, bad


def test_moonlight_guard_matches_prose_not_commands():
    assert _lower_moonlight("PIN from moonlight")
    assert _lower_moonlight("Run `moonlight` first")
    assert not _lower_moonlight("Run `moonlight pair` first")
    assert not _lower_moonlight("PIN from Moonlight")
