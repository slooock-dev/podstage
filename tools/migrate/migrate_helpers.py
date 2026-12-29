"""Helpers shared by the test files of this folder."""

from __future__ import annotations

import contextlib
import io
import os
import sys
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import podstage_migrate as pm  # noqa: E402

FIXTURES = HERE / "fixtures"
HOST_HOME = "/home/player"


def environ(**values: str) -> dict[str, str]:
    """The process environment without the XDG folders of the machine
    the tests run on, plus `values`: the script reads them."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("XDG_")}
    env.update(values)
    return env


def run(*argv: str) -> tuple[int, str, str]:
    """main() with HOME set to the fixture host home."""
    out, err = io.StringIO(), io.StringIO()
    with mock.patch.dict(os.environ, environ(HOME=HOST_HOME), clear=True), \
            contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = pm.main(list(argv))
    return code, out.getvalue(), err.getvalue()


def convert_text(old: dict) -> tuple[dict, pm.Notes]:
    return pm.convert(old, HOST_HOME)
