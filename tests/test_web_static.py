"""The web UI shell: generated tokens.css, the i18n catalog route and the
rules every served page and module keeps."""

import re
import subprocess
import sys

from podstage import config, resources
from podstage.core import backends, games
from podstage.core.actions.types import BLOCKER_CODES
from podstage.ui import tokens
from podstage.web import static


def test_tokens_css_carries_the_desktop_palette():
    css = static.tokens_css()
    assert f"--bg:{tokens.BG}" in css.replace(" ", "") and f"--accent:{tokens.ACCENT}" in css.replace(" ", "")


def test_tokens_and_codes_import_without_pyqt():
    for mod in ("podstage.ui.tokens", "podstage.ui.codes", "podstage.web.server"):
        code = f"import sys; sys.modules['PyQt6'] = None; import {mod}"
        assert subprocess.run([sys.executable, "-c", code], check=False).returncode == 0


def test_tokens_css_is_a_static_manifest_entry(srv):
    st, h, body = srv.call("GET", "/static/tokens.css")
    assert st == 200 and h["Content-Type"].startswith("text/css")
    assert body.decode() == static.tokens_css()
    assert srv.call("GET", "/static/tokens.css", headers={"If-None-Match": h["ETag"]})[0] == 304


def test_i18n_json(srv):
    st, h, body = srv.call("GET", "/static/i18n/de.json")
    assert st == 200 and h["Content-Type"] == "application/json"
    assert body["texts"]["Preview"] == "Vorschau" and set(body["codes"]) == set(BLOCKER_CODES)
    assert srv.call("GET", "/static/i18n/xx.json")[0] == 404


def test_i18n_json_names_the_game_codes(srv):
    body = srv.call("GET", "/static/i18n/de.json")[2]
    assert set(body["game_status"]) == set(games.ENTRY_STATUSES)
    assert set(body["game_kind"]) == set(config.GAME_KINDS)
    assert body["game_status"]["path_missing"] == "Path missing"


def test_i18n_json_english(srv):
    body = srv.call("GET", "/static/i18n/en.json")[2]
    assert body["lang"] == "en" and body["texts"] == {}
    assert body["codes"]["busy"].startswith("Another podstage process")


def test_hello_names_an_explicit_desktop_language(srv):
    assert srv.call("GET", "/api/v1/hello")[2]["lang"] is None          # "auto"
    config.update(lambda c: setattr(c, "language", "de"))
    assert srv.call("GET", "/api/v1/hello")[2]["lang"] == "de"
    config.update(lambda c: setattr(c, "language", "fr"))
    assert srv.call("GET", "/api/v1/hello")[2]["lang"] is None


def test_hello_answers_on_an_unreadable_config(srv):
    config.CONFIG_FILE.write_text("not = [toml")
    st, _, body = srv.call("GET", "/api/v1/hello")
    assert st == 200 and body["lang"] is None


def test_no_script_builds_html_from_strings():
    bad = re.compile(r"innerHTML|outerHTML|insertAdjacentHTML|document\.write")
    hits = [p.name for p in (resources.ROOT / "assets/web").rglob("*.mjs") if bad.search(p.read_text())]
    assert hits == []


def test_pages_load_no_external_resource_and_no_inline_script():
    for p in (resources.ROOT / "assets/web").rglob("*.html"):
        text = p.read_text()
        assert not re.search(r"(src|href)=[\"'](https?:)?//", text), p.name
        assert not re.search(r"<script(?![^>]*\bsrc=)", text), p.name


def test_index_loads_the_shell():
    text = (resources.ROOT / "assets/web/index.html").read_text()
    for ref in ('href="/static/tokens.css"', 'href="/static/css/base.css"',
                'type="module" src="/static/js/app.mjs"', 'id="play"', 'id="manage"'):
        assert ref in text


def test_manage_asks_the_account_question_with_both_answers():
    """answer() offers the shared ACCOUNT_CHOICES (test_play_state checks
    their fields), not a list of its own."""
    text = (resources.ROOT / "assets/web/js/manage/session.mjs").read_text()
    case = re.search(r'case "desktop_steam_account": \{(.*?)\n    \}', text, re.DOTALL).group(1)
    assert "ACCOUNT_CHOICES.map" in case and "answers[pick] = true" in case
    assert '"desktop_steam_account"' in re.search(r"const ASKED = \[(.*?)\];", text, re.DOTALL).group(1)


def test_manage_session_mirrors_the_backends_and_the_fec_default():
    text = (resources.ROOT / "assets/web/js/manage/session.mjs").read_text()
    pairs = re.search(r"const BACKENDS = (\[.*?\]);", text).group(1)
    assert re.findall(r'\["([^"]+)", "([^"]+)"\]', pairs) == [
        (spec.name, spec.label) for spec in backends.BACKENDS.values()]
    fec = re.search(r"const MOONSHINE_FEC_DEFAULT = (\d+);", text).group(1)
    assert int(fec) == config.MOONSHINE_FEC_DEFAULT


def test_editor_takeover_fills_the_form_and_saves_on_save():
    """The takeover dialog writes nothing: the editor fills its form from the
    preview and Save writes, as the desktop's apply_takeover. Only the scan
    takes a shortcut over at once (the takeover route)."""
    manage = resources.ROOT / "assets/web/js/manage"
    tk = (manage / "takeover.mjs").read_text()
    dialog = tk[tk.index("export function openTakeover"):tk.index("function ownRefusal")]
    assert "/takeover" not in dialog and "takeOver(" not in dialog
    gm = (manage / "games.mjs").read_text()
    editor = gm[gm.index("function openEditor("):gm.index("function dirOf(")]
    assert "takeOver(" not in editor and "fill(preview)" in editor
    assert 'libraryRwPending ? ["library_rw"] : []' in editor
    scan = gm[gm.index("async function openScan("):]
    assert "takeOver(" in scan


def test_own_editor_sends_the_files_line_break():
    """A textarea hands back LF only; without newline a CRLF file turns LF
    on every Save, silently."""
    tk = (resources.ROOT / "assets/web/js/manage/takeover.mjs").read_text()
    editor = tk[tk.index("export async function openOwnEditor"):]
    assert "newline: file.newline" in editor
