"""The Deck client stays free of the core, the config and PyQt6 outside client/ui/.

The AST check names what a module imports itself; the subprocess check
reads ``sys.modules`` after the import, which also catches a module that
pulls the core in through another one (``podstage.ui.codes`` importing a
core module would do that without any client file naming it).
"""

import ast
import importlib.util
import re
import subprocess
import sys
from pathlib import Path

SRC = Path(__file__).resolve().parents[1] / "src"
CLIENT = SRC / "podstage/client"

# Modules the client may hold after an import: the package and binvdf only.
_ALLOWED_CORE = ("podstage.core", "podstage.core.binvdf")
_FORBIDDEN = r"podstage\.(core|config|web)(\.|$)"


def _imports(path):
    pkg = "podstage.client" + (".ui" if path.parent.name == "ui" else "")
    for node in ast.walk(ast.parse(path.read_text())):
        if isinstance(node, ast.Import):
            yield from (a.name for a in node.names)
        elif isinstance(node, ast.ImportFrom):
            base = importlib.util.resolve_name("." * node.level + (node.module or ""), pkg) if node.level else node.module
            yield base
            yield from (f"{base}.{a.name}" for a in node.names)


def _loaded_after(modules: list[str]) -> list[str]:
    """``podstage`` modules in ``sys.modules`` after importing ``modules``
    in a fresh interpreter where PyQt6 cannot be imported."""
    code = ("import sys; sys.modules['PyQt6'] = None\n"
            + "".join(f"import {m}\n" for m in modules)
            + "print('\\n'.join(m for m in sys.modules if m.startswith('podstage')))")
    out = subprocess.run([sys.executable, "-c", code], check=False, capture_output=True, text=True)
    assert out.returncode == 0, out.stderr
    return out.stdout.split()


def _client_modules() -> list[str]:
    mods = ["podstage.client" if p.stem == "__init__" else f"podstage.client.{p.stem}"
            for p in sorted(CLIENT.glob("*.py")) if p.stem != "__main__"]
    assert "podstage.client.api" in mods        # a moved package must not pass empty
    return mods


def test_client_imports_nothing_from_core_config_or_web_but_binvdf():
    bad = [(p.name, m) for p in CLIENT.rglob("*.py") for m in _imports(p)
           if re.match(_FORBIDDEN, m)
           and m not in _ALLOWED_CORE and not m.startswith("podstage.core.binvdf.")]
    assert bad == []


def test_client_logic_imports_without_pyqt():
    for mod in _client_modules():                      # everything outside client/ui/
        loaded = _loaded_after([mod])
        assert mod in loaded


def test_client_logic_pulls_in_no_core_module_transitively():
    for mod in _client_modules():
        bad = [m for m in _loaded_after([mod]) if re.match(_FORBIDDEN, m) and m not in _ALLOWED_CORE]
        assert bad == [], mod


def test_shared_ui_helpers_pull_in_no_core_or_config():
    loaded = _loaded_after(["podstage.ui.codes", "podstage.ui.tokens", "podstage.ui.i18n"])
    assert [m for m in loaded if re.match(_FORBIDDEN, m)] == []


def test_guard_rejects_a_core_import_other_than_binvdf(tmp_path):
    bad = tmp_path / "bad.py"
    bad.write_text("from ..core import binvdf\nfrom ..core import games\nimport podstage.config\n")
    found = [m for m in _imports(bad) if re.match(_FORBIDDEN, m) and m not in _ALLOWED_CORE]
    assert found == ["podstage.core.games", "podstage.config"]


def test_client_help_needs_no_pyqt():
    """AppImage mode ``client --help`` runs where Qt's system libraries are missing."""
    code = ("import sys; sys.modules['PyQt6'] = None\n"
            "from podstage.client.__main__ import main\n"
            "sys.exit(main(['--help']))")
    out = subprocess.run([sys.executable, "-c", code], check=False, capture_output=True, text=True)
    assert out.returncode == 0, out.stderr
    assert out.stdout.startswith("usage: podstage client")
