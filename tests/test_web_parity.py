"""Every public action has a way in over the web, every play and manage
route calls a public action, only signed-in devices reach them, and every
Manage page is loaded. A feature is one action, one route and one thin
piece per front end (CONTRIBUTING.md)."""

import ast
import re
from collections import Counter

from podstage import resources
from podstage.core import actions
from podstage.web import routes_manage, server

ROUTES = server.default_routes()
MANAGE_JS = resources.ROOT / "assets/web/js/manage"


def test_every_public_action_has_a_route():
    routed = {r.action for r in ROUTES if r.action}
    assert sorted(set(actions.PUBLIC) - routed) == []


def test_play_and_manage_routes_name_a_public_action():
    assert [r.pattern for r in ROUTES
            if r.group in ("play", "manage") and r.action not in actions.PUBLIC] == []


def test_every_manage_page_is_imported_by_the_shell():
    shell = (MANAGE_JS / "shell.mjs").read_text()
    imported = set(re.findall(r'^import\s+"\./([\w-]+\.mjs)";', shell, re.MULTILINE))
    pages = {p.name for p in MANAGE_JS.glob("*.mjs")
             if p.name != "shell.mjs" and "registerPage(" in p.read_text()}
    assert "devices.mjs" in pages
    assert sorted(pages - imported) == []


def test_each_action_has_one_route():
    counts = Counter(r.action for r in ROUTES if r.action)
    assert [a for a, n in counts.items() if n > 1] == []


def test_play_and_manage_routes_need_auth():
    assert [r.pattern for r in ROUTES if r.group in ("play", "manage") and not r.auth] == []


def test_manage_routes_are_served():
    assert routes_manage.ROUTES and set(routes_manage.ROUTES) <= set(ROUTES)
    assert {r.group for r in routes_manage.ROUTES} == {"manage"}


def test_one_route_per_method_and_pattern():
    counts = Counter((r.method, r.pattern) for r in ROUTES)
    assert [k for k, n in counts.items() if n > 1] == []


def _direct_starts(path) -> list[str]:
    """Calls in ``path`` that start or log in a session past play's gates:
    ``runtime.start(...)``, ``Session(...)`` and ``<x>.login(...)`` on
    anything but ``play``. ``function:line`` per hit."""
    tree = ast.parse(path.read_text())
    hits: list[str] = []

    def visit(node, fn: str) -> None:
        for child in ast.iter_child_nodes(node):
            name = child.name if isinstance(child, ast.FunctionDef) else fn
            if isinstance(child, ast.Call):
                f = child.func
                recv = f.value.id if (isinstance(f, ast.Attribute)
                                      and isinstance(f.value, ast.Name)) else ""
                if (isinstance(f, ast.Name) and f.id == "Session"
                        or isinstance(f, ast.Attribute) and (
                            (f.attr == "start" and recv == "runtime")
                            or (f.attr == "login" and recv != "play"))):
                    hits.append(f"{fn}:{child.lineno}")
            visit(child, name)

    visit(tree, "")
    return hits


def test_desktop_and_cli_start_and_log_in_only_through_play():
    """The Qt pages and the CLI hold no copy of the start gates: a session
    starts or logs in through play.start/login. ``podstage runtime start``
    is the raw container start by design; the CLI's Session objects serve
    setup, status and config only."""
    src = resources.ROOT / "src/podstage"
    hits = {str(p.relative_to(src)): h for p in sorted((src / "ui").rglob("*.py"))
            if (h := _direct_starts(p))}
    assert hits == {}
    cli = [h for h in _direct_starts(src / "cli.py")
           if not h.startswith(("cmd_runtime_start:", "_resolve_session:",
                                "cmd_sandbox_list:"))]
    assert cli == []
