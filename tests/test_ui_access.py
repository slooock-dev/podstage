"""Device and access-request logic of the desktop Devices page, the Setup
page's answer dialog and the tray (stdlib-only, no PyQt6)."""

import time

import pytest

from podstage import config
from podstage.ui import access, i18n
from podstage.web import auth


@pytest.fixture(autouse=True)
def _english():
    i18n.set_language("en")
    yield
    i18n.set_language("en")


def _switch(on: bool) -> None:
    config.CONFIG_FILE.write_text(f"[web]\naccess_requests = {'true' if on else 'false'}\n")


def test_answer_allow_and_deny_reach_the_request():
    req = auth.request_access("steamdeck", "192.168.1.50")
    assert access.answer(req["id"], True) == "allowed"
    assert auth.poll_access(req["id"], req["poll"])["state"] == "allowed"
    req = auth.request_access("phone", "192.168.1.51")
    assert access.answer(req["id"], False) == "denied"
    assert auth.poll_access(req["id"], req["poll"]) == {"state": "denied"}


def test_answer_allow_while_switched_off_denies():
    req = auth.request_access("steamdeck", "192.168.1.50")
    _switch(False)
    assert access.answer(req["id"], True) == "off"
    assert auth.poll_access(req["id"], req["poll"]) == {"state": "denied"}


def test_answer_unreadable_config_counts_as_off():
    req = auth.request_access("steamdeck", "192.168.1.50")
    config.CONFIG_FILE.write_text("[web\n")
    assert access.answer(req["id"], True) == "off"


def test_answer_for_a_request_no_longer_pending_is_gone():
    req = auth.request_access("steamdeck", "192.168.1.50")
    auth.deny_request(req["id"])
    assert access.answer(req["id"], True) == "gone"
    assert access.answer("nope", False) == "gone"


def test_outcome_lines_name_the_device():
    assert access.outcome_text("allowed", "steamdeck") == "'steamdeck' allowed."
    assert access.outcome_text("denied", "steamdeck") == "'steamdeck' denied."
    assert access.outcome_text("gone", "steamdeck") == \
        "The request expired or was answered elsewhere."
    assert access.outcome_text("off", "steamdeck") == \
        "Access requests are switched off. The request was denied."


def test_signed_in_line_carries_date_and_time():
    created = int(time.mktime((2026, 12, 16, 9, 5, 0, 0, 0, -1)))
    assert access.signed_in_text(created) == "Signed in 2026-12-16 09:05"


def test_notes_name_the_web_service_and_the_switch():
    assert access.web_note(True) == ""
    for state in (False, None):
        assert access.web_note(state) == \
            "Devices sign in through the web service. Turn it on in Setup."
    assert access.requests_note(True) == ""
    assert access.requests_note(False) == \
        "Access requests are switched off: devices sign in with a code."


def test_revoke_question_names_the_device():
    title, text = access.revoke_question("steamdeck")
    assert title == "Revoke 'steamdeck'?"
    assert text == "'steamdeck' has to sign in again with a new code."


def test_listing_reads_the_devices():
    assert access.listing() == ([], "")
    auth.redeem(auth.create_invite()["code"], "phone")
    devices, error = access.listing()
    assert [d["name"] for d in devices] == ["phone"] and error == ""


def test_listing_reports_an_unreadable_store():
    auth.WEB_DIR.mkdir(parents=True, exist_ok=True)
    (auth.WEB_DIR / "devices.json").write_text("{")
    assert access.listing() == ([], "devices.json is unreadable")
