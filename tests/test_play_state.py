"""The web Play state table (assets/web/js/play_state.mjs), run through node.

Skipped without node: the module is plain ES and needs no browser, but CI
images without node have no other way to evaluate it.
"""

import json
import shutil
import subprocess

import pytest

from podstage import config, resources
from podstage.ui.translations import de

NODE = shutil.which("node")
MODULE = resources.ROOT / "assets" / "web" / "js" / "play_state.mjs"

pytestmark = pytest.mark.skipif(NODE is None, reason="node not installed")


def _sandbox(name="deck", blockers=(), state="ready"):
    return {"name": name, "backend": "sunshine", "resolution": "deck", "state": state,
            "blockers": [{"code": c, "detail": "", "overridable": o} for c, o in blockers]}


def _state(running=None, jobs=()):
    return {"session": {"running": running is not None, "sandbox": running,
                        "backend": "sunshine" if running else None, "since": None,
                        "game": None, "perf": None, "gpu": None, "host": None},
            "sandboxes": [], "jobs": list(jobs), "config_rev": "r1"}


def _local(job=None, pairings=(), paired_seen=False, answers=None, anyway=False):
    """``anyway``: the driver first adds startAnywayAnswers, as the button does."""
    return {"job": job, "pairings": list(pairings), "pairedSeen": paired_seen,
            "answers": answers or {}, "anyway": anyway}


_START_JOB = {"id": "j1", "lane": "session", "kind": "start", "sandbox": "deck",
              "state": "running", "progress": None, "started": 1.0}
_HOST_LOCK = ("host_lock", True)
_DESKTOP = ("desktop_steam", True)
_RESOLUTION = ("resolution_needed", True)

CASES = {
    "ready": (_state(), _sandbox(), _local(), ("ready", "start")),
    "resolution": (_state(), _sandbox(blockers=[("resolution_needed", True)]), _local(),
                   ("resolution_needed", "pick_resolution")),
    "question": (_state(), _sandbox(blockers=[("desktop_steam", True)]), _local(),
                 ("question", "confirm_start")),
    "no_login": (_state(), _sandbox(blockers=[("no_login", False)]), _local(),
                 ("blocked", "check_again")),
    "host_lock": (_state(), _sandbox(blockers=[("host_lock", True)]), _local(),
                  ("blocked", "check_again")),
    "starting": (_state(jobs=[_START_JOB]), _sandbox(),
                 _local(job={"id": "j1", "sandbox": "deck", "kind": "start",
                             "state": "running"}),
                 ("starting", "none")),
    "other": (_state(running="tv"), _sandbox("deck", blockers=[("other_session", False)]),
              _local(), ("other_session", "view_other")),
    "unpaired": (_state(running="deck"), _sandbox(state="running"),
                 _local(pairings=[{"id": "p1", "name": "phone", "address": "192.0.2.7"}]),
                 ("running_unpaired", "pair")),
    "running": (_state(running="deck"), _sandbox(state="running"), _local(),
                ("running", "none")),
    "failed": (_state(), _sandbox(),
               _local(job={"id": "j1", "sandbox": "deck", "kind": "start",
                           "state": "failed", "error": "boom"}),
               ("error", "retry")),
}

# Precedence, answered blockers, secondaries and jobs of other callers.
MORE = {
    "resolution_before_question": (_state(), _sandbox(blockers=[_RESOLUTION, _DESKTOP]), _local(),
                                   ("resolution_needed", "pick_resolution", None)),
    "blocked_before_both": (_state(), _sandbox(blockers=[("no_login", False), _RESOLUTION, _DESKTOP]),
                            _local(), ("blocked", "check_again", "login")),
    "picked_resolution_asks_the_question": (
        _state(), _sandbox(blockers=[_RESOLUTION, _DESKTOP]),
        _local(answers={"resolution": "deck"}), ("question", "confirm_start", "cancel")),
    "picked_resolution_alone_is_ready": (_state(), _sandbox(blockers=[_RESOLUTION]),
                                         _local(answers={"resolution": "deck"}),
                                         ("ready", "start", None)),
    "anyway_keeps_the_question": (_state(), _sandbox(blockers=[_HOST_LOCK, _DESKTOP]),
                                  _local(anyway=True), ("question", "confirm_start", "cancel")),
    "anyway_keeps_the_question_for_sandbox_steam": (
        _state(), _sandbox(blockers=[("sandbox_steam_open", True), _DESKTOP]),
        _local(anyway=True), ("question", "confirm_start", "cancel")),
    "anyway_keeps_the_resolution": (_state(), _sandbox(blockers=[_HOST_LOCK, _RESOLUTION]),
                                    _local(anyway=True),
                                    ("resolution_needed", "pick_resolution", None)),
    "account_question_asks_to_close": (
        _state(), _sandbox(blockers=[("desktop_steam_account", True)]), _local(),
        ("question", "confirm_start", "leave_out")),
    "account_answered_is_ready": (
        _state(), _sandbox(blockers=[("desktop_steam_account", True)]),
        _local(answers={"confirm_desktop_steam": True}), ("ready", "start", None)),
    "anyway_keeps_the_account_question": (
        _state(), _sandbox(blockers=[_HOST_LOCK, ("desktop_steam_account", True)]),
        _local(anyway=True), ("question", "confirm_start", "leave_out")),
    "seat_rule_offers_manage": (_state(), _sandbox(blockers=[("seat_rule", False)]),
                                _local(), ("blocked", "check_again", "manage")),
    "seat_rule_offers_no_login": (_state(), _sandbox(blockers=[("seat_rule", False),
                                                               ("no_login", False)]),
                                  _local(), ("blocked", "check_again", "manage")),
    "image_missing_offers_manage": (_state(),
                                    _sandbox(blockers=[("no_login", False),
                                                       ("image_missing", False)]),
                                    _local(), ("blocked", "check_again", "manage")),
    "busy_offers_nothing_else": (_state(), _sandbox(blockers=[("busy", False)]), _local(),
                                 ("blocked", "check_again", None)),
    "start_from_another_caller": (_state(jobs=[_START_JOB]), _sandbox(blockers=[("busy", False)]),
                                  _local(), ("starting", "none", None)),
    "start_of_another_sandbox": (_state(jobs=[_START_JOB]), _sandbox("tv"), _local(),
                                 ("ready", "start", None)),
}

_DRIVER = """
import {{ ACCOUNT_CHOICES, ANSWER_FOR, RESOLUTION_PRESETS, screenFor, startAnywayAnswers }}
  from {module};
const cases = {cases};
const out = {{}};
for (const [name, [state, sandbox, local]] of Object.entries(cases)) {{
  const answers = local.anyway ? startAnywayAnswers(sandbox, local) : {{}};
  local.answers = {{ ...local.answers, ...answers }};
  out[name] = {{ ...screenFor(state, sandbox, local), answers }};
}}
console.log(JSON.stringify({{ screens: out, presets: RESOLUTION_PRESETS,
                              account: ACCOUNT_CHOICES, answerFor: ANSWER_FOR }}));
"""


@pytest.fixture(scope="module")
def results(tmp_path_factory):
    driver = tmp_path_factory.mktemp("play_state") / "driver.mjs"
    cases = {name: case[:3] for name, case in {**CASES, **MORE}.items()}
    driver.write_text(_DRIVER.format(module=json.dumps(MODULE.as_uri()),
                                     cases=json.dumps(cases)))
    proc = subprocess.run([NODE, str(driver)], capture_output=True, text=True,
                          timeout=30, check=False)
    assert proc.returncode == 0, proc.stderr
    return json.loads(proc.stdout)


@pytest.mark.parametrize("name", list(CASES))
def test_state_table(results, name):
    screen = results["screens"][name]
    assert (screen["state"], screen["main"]) == CASES[name][3]


def test_host_lock_alone_offers_start_anyway(results):
    assert results["screens"]["host_lock"]["secondary"] == "start_anyway"


def test_non_overridable_blocker_offers_no_start_anyway(results):
    assert results["screens"]["no_login"]["secondary"] != "start_anyway"


@pytest.mark.parametrize("name", list(MORE))
def test_precedence_and_answers(results, name):
    screen = results["screens"][name]
    assert (screen["state"], screen["main"], screen["secondary"]) == MORE[name][3]


def test_start_anyway_never_confirms_the_desktop_steam(results):
    for name in ("anyway_keeps_the_question", "anyway_keeps_the_question_for_sandbox_steam",
                 "anyway_keeps_the_resolution"):
        assert "confirm_desktop_steam" not in results["screens"][name]["answers"]
        assert "resolution" not in results["screens"][name]["answers"]
    assert results["screens"]["anyway_keeps_the_question"]["answers"] == {"force": True}
    assert results["screens"]["anyway_keeps_the_account_question"]["answers"] == {"force": True}


def test_question_names_its_blocker(results):
    assert results["screens"]["question"]["question"] == "desktop_steam"
    assert results["screens"]["account_question_asks_to_close"]["question"] == (
        "desktop_steam_account")


def test_answers_are_start_request_fields(results):
    """What Play and the Manage page's answer() send: StartRequest fields."""
    from dataclasses import fields

    from podstage.core.actions.types import StartRequest
    known = {f.name for f in fields(StartRequest)}
    assert set(results["answerFor"].values()) <= known
    # Manage's account question: start anyway leaves out, close is primary.
    assert [(field, primary) for _, field, primary in results["account"]] == [
        ("leave_out_taken_over", False), ("confirm_desktop_steam", True)]
    assert {label for label, _, _ in results["account"]} <= set(de.TEXTS)


def test_resolution_presets_match_the_config(results):
    assert results["presets"] == {k: list(v) for k, v in config.RESOLUTION_PRESETS.items()}


_BRIDGE_DRIVER = """
import {{ moonlightBridge, moonlightOffered }} from {module};
const post = {{ postMessage() {{}} }};
const connect = {{ name: "host-sunshine", app: "Steam Big Picture" }};
const running = {{ state: "running" }};
console.log(JSON.stringify({{
  android: moonlightOffered(running, connect, moonlightBridge({{ podstageAndroid: post }})),
  browser: moonlightOffered(running, connect, moonlightBridge({{}})),
  no_post_message: moonlightOffered(running, connect,
                                    moonlightBridge({{ podstageAndroid: {{}} }})),
  unpaired: moonlightOffered({{ state: "running_unpaired" }}, connect, post),
  no_app: moonlightOffered(running, {{ ...connect, app: "" }}, post),
  no_connect: moonlightOffered(running, null, post),
}}));
"""


def test_open_in_moonlight_only_with_the_android_bridge(tmp_path):
    driver = tmp_path / "bridge.mjs"
    driver.write_text(_BRIDGE_DRIVER.format(module=json.dumps(MODULE.as_uri())))
    proc = subprocess.run([NODE, str(driver)], capture_output=True, text=True,
                          timeout=30, check=False)
    assert proc.returncode == 0, proc.stderr
    assert json.loads(proc.stdout) == {"android": True, "browser": False,
                                       "no_post_message": False, "unpaired": False,
                                       "no_app": False, "no_connect": False}

