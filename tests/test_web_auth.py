"""Invite codes, device tokens and the auth step of the web server."""

import hashlib
import json
import logging
import stat
import subprocess

import pytest

from podstage.web import auth, server


def _token(name: str = "phone") -> str:
    return auth.redeem(auth.create_invite()["code"], name)


def _bearer(tok: str) -> dict:
    return {"Authorization": f"Bearer {tok}"}


# -- store ---------------------------------------------------------------------

def test_invite_code_shape_and_single_use():
    inv = auth.create_invite(now=1000)
    assert len(inv["code"]) == 6 and set(inv["code"]) <= set(auth.ALPHABET) and inv["expires"] == 1900
    tok = auth.redeem(inv["code"].lower(), "phone", now=1001)
    check = auth.check(tok)
    assert check is not None and check["name"] == "phone"
    with pytest.raises(auth.AuthError):
        auth.redeem(inv["code"], "laptop", now=1002)


def test_invite_expires_and_burns_after_five_wrong_tries():
    inv = auth.create_invite(now=1000)
    with pytest.raises(auth.AuthError):
        auth.redeem(inv["code"], "phone", now=1901)
    inv = auth.create_invite(now=2000)
    for _ in range(5):
        with pytest.raises(auth.AuthError):
            auth.redeem("ZZZZZZ" if inv["code"] != "ZZZZZZ" else "YYYYYY", "phone", now=2001)
    with pytest.raises(auth.AuthError):
        auth.redeem(inv["code"], "phone", now=2002)


def test_wrong_tries_answer_bad_code_then_no_invite():
    inv = auth.create_invite(now=1000)
    wrong = "ZZZZZZ" if inv["code"] != "ZZZZZZ" else "YYYYYY"
    codes = []
    for _ in range(6):
        with pytest.raises(auth.AuthError) as exc:
            auth.redeem(wrong, "phone", now=1001)
        codes.append(exc.value.code)
    assert codes == ["bad_code"] * 5 + ["no_invite"]


def test_four_wrong_tries_leave_the_invite_usable():
    inv = auth.create_invite(now=1000)
    wrong = "ZZZZZZ" if inv["code"] != "ZZZZZZ" else "YYYYYY"
    for _ in range(4):
        with pytest.raises(auth.AuthError):
            auth.redeem(wrong, "phone", now=1001)
    assert auth.check(auth.redeem(inv["code"], "phone", now=1002))


def test_code_is_normalised_and_a_new_invite_replaces_the_old():
    old = auth.create_invite(now=1000)
    new = auth.create_invite(now=1000)
    if old["code"] != new["code"]:
        with pytest.raises(auth.AuthError):
            auth.redeem(old["code"], "phone", now=1001)
    spaced = f" {new['code'][:3].lower()}-{new['code'][3:]} "
    assert auth.check(auth.redeem(spaced, "phone", now=1001))


def test_no_invite_at_all():
    with pytest.raises(auth.AuthError) as exc:
        auth.redeem("ABCDEF", "phone")
    assert exc.value.code == "no_invite"


def test_store_holds_hashes_only_and_is_private():
    inv = auth.create_invite()
    raw_invite = (auth.WEB_DIR / "invite.json").read_text()
    assert inv["code"] not in raw_invite
    assert hashlib.sha256(inv["code"].encode()).hexdigest() in raw_invite
    tok = auth.redeem(inv["code"], "phone")
    raw = (auth.WEB_DIR / "devices.json").read_text()
    assert tok not in raw and hashlib.sha256(tok.encode()).hexdigest() in raw
    assert stat.S_IMODE((auth.WEB_DIR / "devices.json").stat().st_mode) == 0o600
    assert stat.S_IMODE(auth.WEB_DIR.stat().st_mode) == 0o700
    assert not (auth.WEB_DIR / "invite.json").exists()       # spent


def test_invite_file_is_private():
    auth.create_invite()
    assert stat.S_IMODE((auth.WEB_DIR / "invite.json").stat().st_mode) == 0o600


@pytest.mark.parametrize("name", ["", " ", "x" * 41, "a\nb", "a\x00b", "a\u202eb"])
def test_bad_device_names_are_refused(name):
    inv = auth.create_invite()
    with pytest.raises(auth.AuthError) as exc:
        auth.redeem(inv["code"], name)
    assert exc.value.code == "bad_device"


def test_a_bad_device_name_spends_no_try():
    inv = auth.create_invite()
    for _ in range(6):
        with pytest.raises(auth.AuthError):
            auth.redeem(inv["code"], "")
    assert auth.check(auth.redeem(inv["code"], "phone"))


def test_names_in_use_get_a_number():
    for _ in range(3):
        _token("phone")
    _token("x" * 40)
    _token("x" * 40)
    names = [d["name"] for d in auth.devices()]
    assert names[:3] == ["phone", "phone 2", "phone 3"]
    assert names[4] == "x" * 38 + " 2" and len(names[4]) == auth.DEVICE_NAME_MAX


def test_devices_never_carry_the_hash_and_revoke_by_id_or_name():
    _token("phone")
    _token("laptop")
    listed = auth.devices()
    assert [set(d) for d in listed] == [{"id", "name", "created"}] * 2
    assert all(len(d["id"]) == 8 and int(d["id"], 16) >= 0 for d in listed)
    assert auth.revoke(listed[0]["id"]) and auth.revoke("laptop")
    assert auth.devices() == [] and not auth.revoke("laptop")


def test_check_refuses_empty_and_unknown_tokens():
    _token()
    assert auth.check("") is None and auth.check("nope") is None


def test_a_corrupt_device_store_admits_nobody():
    tok = _token()
    (auth.WEB_DIR / "devices.json").write_text("{")
    assert auth.check(tok) is None
    with pytest.raises(auth.AuthError):
        auth.redeem(auth.create_invite()["code"], "laptop")


def test_token_from_prefers_bearer_over_cookie():
    assert auth.token_from({"Authorization": "Bearer abc", "Cookie": "podstage_token=def"}) == "abc"
    assert auth.token_from({"Cookie": "theme=dark; podstage_token=def"}) == "def"
    assert auth.token_from({"Cookie": "theme"}) == ""
    assert auth.token_from({}) == ""


def test_cookie_header():
    assert auth.cookie_header("t0k") == \
        "podstage_token=t0k; HttpOnly; SameSite=Strict; Path=/; Max-Age=31536000"


# -- routes ----------------------------------------------------------------------

def test_markup_in_a_device_name_is_stored_as_text_and_never_reflected_raw(srv):
    code = auth.create_invite()["code"]
    st, _, _ = srv.call("POST", "/api/v1/auth/pair", body={"code": code, "device": "<b>tv</b>"})
    assert st == 200 and auth.devices()[0]["name"] == "<b>tv</b>"
    st, h, page = srv.call("GET", "/i/%3Cscript%3E")      # the route pattern refuses the segment
    assert st == 404 and h["Content-Type"] == "application/json" and "script" not in json.dumps(page)


def test_invite_page_escapes_the_host_header(srv):
    code = auth.create_invite()["code"]
    st, h, page = srv.call("GET", f"/i/{code}", headers={"Host": '127.0.0.1:"><b>x'})
    assert st == 200 and h["Content-Type"].startswith("text/html")
    assert b"<b>x" not in page and f'value="{code}"'.encode() in page
    assert f"127.0.0.1:{srv.port}".encode() in page
    assert h["Cache-Control"] == "no-store"


def test_routes_need_a_token_cookie_or_bearer(srv):
    st, _, body = srv.call("GET", "/api/v1/auth/devices")
    assert st == 401 and body["error"]["code"] == "unauthorized"
    tok = _token()
    assert srv.call("GET", "/api/v1/auth/devices", headers=_bearer(tok))[0] == 200
    assert srv.call("GET", "/api/v1/auth/devices", headers={"Cookie": f"podstage_token={tok}"})[0] == 200
    auth.revoke("phone")
    assert srv.call("GET", "/api/v1/auth/devices", headers=_bearer(tok))[0] == 401


def test_unauthenticated_post_is_refused_before_its_body_is_used(srv):
    st, _, _ = srv.call("POST", "/api/v1/auth/invite", body={})
    assert st == 401 and not (auth.WEB_DIR / "invite.json").exists()


def test_pair_sets_a_strict_httponly_cookie_and_get_invite_page_does_not_burn(srv):
    code = auth.create_invite()["code"]
    for _ in range(10):
        assert srv.call("GET", f"/i/{code}")[0] == 200
    st, h, body = srv.call("POST", "/api/v1/auth/pair", body={"code": code, "device": "phone"})
    assert st == 200 and "HttpOnly" in h["Set-Cookie"] and "SameSite=Strict" in h["Set-Cookie"]
    assert "Location" not in h
    assert auth.check(body["token"]) is not None


@pytest.mark.parametrize("payload,code", [
    ({"code": "ZZZZZZ", "device": "phone"}, "bad_code"),
    ({"code": None, "device": "phone"}, "bad_code"),
    ({"device": "phone"}, "bad_code"),
    ({"code": "@", "device": 5}, "bad_device"),
])
def test_pair_refusals_are_403(srv, payload, code):
    live = auth.create_invite()["code"]
    if payload.get("code") == live:
        pytest.skip("random code collided")
    st, h, body = srv.call("POST", "/api/v1/auth/pair", body=payload)
    assert st == 403 and body["error"]["code"] == code and "Set-Cookie" not in h


def test_pair_without_an_invite_is_403_no_invite(srv):
    st, _, body = srv.call("POST", "/api/v1/auth/pair", body={"code": "ABCDEF", "device": "phone"})
    assert st == 403 and body["error"]["code"] == "no_invite"


def test_invite_route_builds_the_url_from_the_request_host(srv, monkeypatch):
    monkeypatch.setattr(server.runtime, "lan_ips", lambda: ["192.0.2.10"])
    server._hosts_cache_clear()
    tok = _token()
    st, _, body = srv.call("POST", "/api/v1/auth/invite", body={},
                           headers={**_bearer(tok), "Host": "192.0.2.10:47800"})
    assert st == 200 and body["url"] == f"http://192.0.2.10:47800/i/{body['code']}"
    assert auth.redeem(body["code"], "laptop")


def test_devices_route_lists_and_deletes(srv):
    tok = _token("phone")
    _token("laptop")
    st, _, body = srv.call("GET", "/api/v1/auth/devices", headers=_bearer(tok))
    assert st == 200 and [d["name"] for d in body["devices"]] == ["phone", "laptop"]
    assert body["current"] == body["devices"][0]["id"]
    assert "hash" not in json.dumps(body)
    laptop = body["devices"][1]["id"]
    assert srv.call("DELETE", "/api/v1/auth/devices/ffffffff", body={}, headers=_bearer(tok))[0] == 404
    assert srv.call("DELETE", "/api/v1/auth/devices/laptop", body={}, headers=_bearer(tok))[0] == 404
    assert srv.call("DELETE", f"/api/v1/auth/devices/{laptop}", body={}, headers=_bearer(tok))[0] == 200
    assert [d["name"] for d in auth.devices()] == ["phone"]


def test_logout_revokes_the_caller_and_clears_the_cookie(srv):
    tok = _token("phone")
    keep = _token("laptop")
    st, h, _ = srv.call("POST", "/api/v1/auth/logout", body={}, headers={"Cookie": f"podstage_token={tok}"})
    assert st == 200 and "Max-Age=0" in h["Set-Cookie"] and "podstage_token=;" in h["Set-Cookie"]
    assert auth.check(tok) is None and auth.check(keep) is not None


def test_unauthenticated_page_redirects_to_login(srv):
    st, h, _ = srv.call("GET", "/")
    assert st == 302 and h["Location"] == "/login"
    assert srv.call("GET", "/", headers=_bearer(_token()))[0] == 200


def test_login_page_is_open_and_not_frameable(srv):
    st, h, page = srv.call("GET", "/login")
    assert st == 200 and h["Content-Type"].startswith("text/html") and b'name="code"' in page
    assert h["X-Frame-Options"] == "DENY" and "frame-ancestors 'none'" in h["Content-Security-Policy"]
    assert h["Referrer-Policy"] == "no-referrer"


def test_unauthenticated_surface_is_exactly_the_listed_routes(srv):
    open_routes = {(r.method, r.pattern) for r in srv.app.routes if not r.auth}
    assert open_routes == {("GET", "/api/v1/hello"), ("POST", "/api/v1/auth/pair"), ("GET", "/i/{code}"),
                           ("GET", "/i/{code}/install.sh"), ("GET", "/login"), ("GET", "/static/{name}"), ("GET", "/static/{dir}/{name}"),
                           ("GET", "/static/{dir}/{sub}/{name}"), ("GET", "/client/podstage.AppImage"),
                           ("GET", "/client/podstage-client.AppImage"), ("GET", "/i/{code}/client"),
                           ("GET", "/client"), ("POST", "/api/v1/auth/request"),
                           ("POST", "/api/v1/auth/request/poll"),
                           ("POST", "/api/v1/auth/request/cancel")}


def test_auth_routes_are_group_core(srv):
    groups = {r.group for r in srv.app.routes
              if "/auth/" in r.pattern or r.pattern.startswith("/i/") or r.pattern == "/login"}
    assert groups == {"core"}


def test_request_log_never_names_the_invite_code(srv, monkeypatch):
    lines: list[str] = []

    class _List(logging.Handler):
        def emit(self, record):
            lines.append(record.getMessage())

    logger = logging.getLogger("podstage.web")
    handler = _List(logging.DEBUG)
    monkeypatch.setattr(logger, "level", logging.DEBUG)
    logger.addHandler(handler)
    try:
        code = auth.create_invite()["code"]
        assert srv.call("GET", f"/i/{code}")[0] == 200
        assert srv.call("GET", f"/i/{code}/install.sh")[0] == 200
    finally:
        logger.removeHandler(handler)
    assert lines and not [x for x in lines if code in x]


def _script(srv, code, headers=None):
    st, h, body = srv.call("GET", f"/i/{code}/install.sh", headers=headers)
    return st, h, body.decode() if isinstance(body, bytes) else body


def test_install_script_names_host_and_code_once_and_parses(srv, tmp_path):
    code = auth.create_invite()["code"]
    st, h, text = _script(srv, code)
    assert st == 200 and h["Content-Type"].startswith("text/x-shellscript")
    assert h["Cache-Control"] == "no-store"
    host = f"127.0.0.1:{srv.port}"
    assert text.count(host) == 1 and text.count(code) == 1
    assert f"host='{host}'" in text and f"code='{code}'" in text
    assert "{{" not in text and "set -eu" in text
    f = tmp_path / "install.sh"
    f.write_text(text)
    assert subprocess.run(["sh", "-n", str(f)], check=False, capture_output=True).returncode == 0
    # Fetching the script spends nothing: the code still signs in.
    assert auth.redeem(code, "steamdeck")


def _dead(text: str) -> bool:
    """The script for a code that is not the live invite: no download."""
    return "exit 1" in text and "curl" not in text


@pytest.mark.parametrize("code", ["abc", "abcde1", "ABCDE", "ABCDEFG", "ABC-EF", "ABC.EF"])
def test_install_script_for_a_malformed_code_is_the_dead_script(srv, code):
    auth.create_invite()
    st, _, text = _script(srv, code)
    assert st == 200 and _dead(text) and code not in text


def test_install_script_takes_the_code_in_lower_case(srv):
    # The invite page renders the code as the link carried it; sign-in accepts any case.
    code = auth.create_invite()["code"]
    st, _, text = _script(srv, code.lower())
    assert st == 200 and f"code='{code}'" in text


def test_install_script_needs_the_live_invite(srv):
    st, _, text = _script(srv, "ABCDEF")
    assert st == 200 and _dead(text)
    inv = auth.create_invite(now=1000)                # long expired
    assert _dead(_script(srv, inv["code"])[2])


def test_install_script_guesses_spend_the_invites_tries(srv):
    code = auth.create_invite()["code"]
    wrong = "ZZZZZZ" if code != "ZZZZZZ" else "YYYYYY"
    for _ in range(auth.MAX_TRIES):
        assert _dead(_script(srv, wrong)[2])
    # A count-free check would be an oracle for the code; five guesses burn it.
    assert _dead(_script(srv, code)[2])
    with pytest.raises(auth.AuthError):
        auth.redeem(code, "steamdeck")


@pytest.mark.parametrize("host", ["127.0.0.1$(reboot)", "x';reboot;'", "`id`", "127.0.0.1;id"])
def test_install_script_refuses_a_host_with_shell_metacharacters(srv, host):
    code = auth.create_invite()["code"]
    st, _, body = _script(srv, code, headers={"Host": host})
    assert st == 421 and "#!/bin/sh" not in json.dumps(body)


def test_install_script_never_takes_a_port_it_did_not_check(srv):
    code = auth.create_invite()["code"]
    st, _, text = _script(srv, code, headers={"Host": "127.0.0.1:$(reboot)"})
    assert st == 200 and "$(reboot)" not in text and f"host='127.0.0.1:{srv.port}'" in text


def test_invite_page_offers_the_client_download_before_the_console_line(srv):
    code = auth.create_invite()["code"]
    st, _, page = srv.call("GET", f"/i/{code.lower()}")
    text = page.decode()
    assert st == 200
    # The download that names host and code, then the console line; -S
    # prints curl's own errors, the dead-code script prints the rest.
    download = text.index(f'href="/i/{code}/client" download ')
    console = text.index(f"curl -fSsL http://127.0.0.1:{srv.port}/i/{code}/install.sh | sh")
    assert download < console
    # The code as text, upper case like the host shows it, and one line on
    # the single use; the device field suggests the default name.
    assert f'<p class="invite-code mono" data-role="code">{code}</p>' in text
    assert "Use the client or this browser: the code works once." in text
    assert 'placeholder="steamdeck"' in text


# -- link invites ----------------------------------------------------------------

def _id(name: str) -> str:
    return next(d["id"] for d in auth.devices() if d["name"] == name)


def test_link_invite_adds_a_token_to_the_device():
    browser = _token("notebook")
    code = auth.create_invite(link=_id("notebook"))["code"]
    client = auth.redeem(code, "steamdeck")
    assert auth.check(browser) == auth.check(client)
    assert [d["name"] for d in auth.devices()] == ["notebook"]
    assert not (auth.WEB_DIR / "invite.json").exists()


def test_a_normal_invite_still_creates_a_device():
    _token("notebook")
    auth.redeem(auth.create_invite(link=_id("notebook"))["code"], "client")
    _token("phone")
    assert [d["name"] for d in auth.devices()] == ["notebook", "phone"]


def test_revoke_ends_every_token_of_the_device():
    browser = _token("notebook")
    client = auth.redeem(auth.create_invite(link=_id("notebook"))["code"], "client")
    assert auth.revoke("notebook")
    assert auth.check(browser) is None and auth.check(client) is None


def test_sign_out_ends_one_token_and_the_device_with_its_last():
    browser = _token("notebook")
    client = auth.redeem(auth.create_invite(link=_id("notebook"))["code"], "client")
    assert auth.sign_out(browser)
    assert auth.check(browser) is None and auth.check(client)["name"] == "notebook"
    assert auth.sign_out(client) and auth.devices() == []
    assert not auth.sign_out(client) and not auth.sign_out("")


def test_a_one_token_store_loads_and_takes_a_link():
    """devices.json as 0.9.0 writes it: one ``hash`` per device. A linked
    token lands in ``linked``; ``hash`` keeps the first token, so a 0.9.0
    reading the file still admits it."""
    tok = "t" * 43
    auth._dir()
    (auth.WEB_DIR / "devices.json").write_text(json.dumps({"devices": [
        {"id": "0a1b2c3d", "name": "notebook", "created": 1000,
         "hash": hashlib.sha256(tok.encode()).hexdigest()}]}))
    assert auth.check(tok)["id"] == "0a1b2c3d"
    client = auth.redeem(auth.create_invite(link="0a1b2c3d")["code"], "client")
    stored = json.loads((auth.WEB_DIR / "devices.json").read_text())["devices"][0]
    assert stored["hash"] == hashlib.sha256(tok.encode()).hexdigest()
    assert stored["linked"] == [hashlib.sha256(client.encode()).hexdigest()]
    assert auth.check(tok) == auth.check(client)


def test_link_invite_of_a_revoked_device_is_spent():
    _token("notebook")
    code = auth.create_invite(link=_id("notebook"))["code"]
    auth.revoke("notebook")
    with pytest.raises(auth.AuthError) as exc:
        auth.redeem(code, "client")
    assert exc.value.code == "no_invite" and auth.devices() == []
    assert not (auth.WEB_DIR / "invite.json").exists()


def test_link_invite_needs_a_device():
    with pytest.raises(auth.AuthError) as exc:
        auth.create_invite(link="ffffffff")
    assert exc.value.code == "bad_device" and not (auth.WEB_DIR / "invite.json").exists()


def test_link_invite_refuses_a_bad_name_like_any_invite():
    """The answer must not tell a link invite from a normal one."""
    _token("notebook")
    code = auth.create_invite(link=_id("notebook"))["code"]
    with pytest.raises(auth.AuthError) as exc:
        auth.redeem(code, "")
    assert exc.value.code == "bad_device"
    assert auth.check(auth.redeem(code, "client"))["name"] == "notebook"


def test_link_invite_route_links_the_caller_only(srv):
    """The device comes from the caller's token; an id or name in the body
    cannot attach the code to another device."""
    phone = _token("phone")
    _token("laptop")
    other = _id("laptop")
    st, _, body = srv.call("POST", "/api/v1/auth/invite", headers=_bearer(phone),
                           body={"link": True, "id": other, "device": other})
    assert st == 200 and body["device"] == "phone"
    st, _, paired = srv.call("POST", "/api/v1/auth/pair", body={"code": body["code"], "device": "laptop"})
    assert st == 200 and auth.check(paired["token"])["name"] == "phone"
    st, _, body = srv.call("POST", "/api/v1/auth/invite", headers=_bearer(phone), body={"link": other})
    assert st == 200 and "device" not in body
    tok = auth.redeem(body["code"], "client")
    assert auth.check(tok)["name"] == "client"


def test_logout_keeps_the_linked_client(srv):
    browser = _token("notebook")
    st, _, body = srv.call("POST", "/api/v1/auth/invite", headers=_bearer(browser), body={"link": True})
    client = auth.redeem(body["code"], "client")
    st, h, _ = srv.call("POST", "/api/v1/auth/logout", body={},
                        headers={"Cookie": f"podstage_token={browser}"})
    assert st == 200 and "Max-Age=0" in h["Set-Cookie"]
    assert auth.check(browser) is None and auth.check(client)["name"] == "notebook"


# -- access requests ---------------------------------------------------------------

def test_access_request_allow_then_poll_yields_token_once():
    req = auth.request_access("steamdeck", "192.0.2.20", now=1000)
    assert set(req) == {"id", "poll", "check"}
    assert auth.poll_access(req["id"], req["poll"], now=1001) == {"state": "pending"}
    assert auth.devices() == []                        # no device before the pickup
    assert auth.allow_request(req["id"], now=1001) and not auth.allow_request(req["id"], now=1001)
    got = auth.poll_access(req["id"], req["poll"], now=1002)
    assert got["state"] == "allowed" and set(got) == {"state", "token"}
    assert auth.check(got["token"])["name"] == "steamdeck"
    assert auth.poll_access(req["id"], req["poll"], now=1003) == {"state": "unknown"}
    assert [d["name"] for d in auth.devices()] == ["steamdeck"]


def test_access_request_name_is_made_unique_at_pickup():
    _token("steamdeck")
    req = auth.request_access(" steamdeck ", "192.0.2.20", now=1000)
    assert auth.pending_requests(now=1001)[0]["name"] == "steamdeck"
    auth.allow_request(req["id"], now=1001)
    tok = auth.poll_access(req["id"], req["poll"], now=1002)["token"]
    assert auth.check(tok)["name"] == "steamdeck 2"


def test_access_request_wrong_poll_secret_reveals_nothing():
    """A wrong secret answers as an unknown id does, whatever the state: the
    id is shown on the host and is no proof of the requester."""
    req = auth.request_access("steamdeck", "192.0.2.20", now=1000)
    unknown = {"state": "unknown"}
    assert auth.poll_access(req["id"], "x" * 32, now=1001) == unknown
    assert auth.poll_access("ffffffff", req["poll"], now=1001) == unknown
    assert auth.poll_access(req["id"], "", now=1001) == unknown
    assert auth.poll_access(req["id"], None, now=1001) == unknown  # type: ignore[arg-type]
    auth.allow_request(req["id"], now=1001)
    assert auth.poll_access(req["id"], req["poll"][:-1], now=1002) == unknown
    assert auth.devices() == []
    assert auth.poll_access(req["id"], req["poll"], now=1003)["state"] == "allowed"


def test_access_request_deny_and_expiry_yield_no_token():
    a = auth.request_access("steamdeck", "192.0.2.20", now=1000)
    assert auth.deny_request(a["id"], now=1000) and not auth.deny_request(a["id"], now=1000)
    assert not auth.allow_request(a["id"], now=1000)
    assert auth.poll_access(a["id"], a["poll"], now=1001) == {"state": "denied"}
    assert auth.poll_access(a["id"], a["poll"], now=1002) == {"state": "unknown"}
    b = auth.request_access("notebook", "192.0.2.21", now=2000)
    assert auth.poll_access(b["id"], b["poll"], now=2000 + auth.REQUEST_TTL) == {"state": "expired"}
    assert auth.poll_access(b["id"], b["poll"], now=2001 + auth.REQUEST_TTL) == {"state": "unknown"}
    c = auth.request_access("laptop", "192.0.2.22", now=3000)
    assert not auth.allow_request(c["id"], now=3000 + auth.REQUEST_TTL)
    assert not auth.deny_request(c["id"], now=3000 + auth.REQUEST_TTL)
    d = auth.request_access("tv", "192.0.2.23", now=4000)
    assert auth.allow_request(d["id"], now=4001)
    assert auth.poll_access(d["id"], d["poll"], now=4000 + auth.REQUEST_TTL) == {"state": "expired"}
    assert auth.devices() == []


def test_access_request_one_pending_at_a_time():
    a = auth.request_access("steamdeck", "192.0.2.20", now=1000)
    with pytest.raises(auth.AuthError) as exc:
        auth.request_access("notebook", "192.0.2.21", now=1001)
    assert (exc.value.code, exc.value.status) == ("request_pending", 409)
    assert [r["id"] for r in auth.pending_requests(now=1001)] == [a["id"]]
    auth.deny_request(a["id"], now=1001)                          # an answered one frees the slot
    b = auth.request_access("notebook", "192.0.2.21", now=1002)
    auth.allow_request(b["id"], now=1002)
    c = auth.request_access("laptop", "192.0.2.22", now=1003)
    assert [r["id"] for r in auth.pending_requests(now=1003)] == [c["id"]]
    # Expired, the slot is free again without any answer.
    d = auth.request_access("tv", "192.0.2.23", now=1003 + auth.REQUEST_TTL)
    assert [r["id"] for r in auth.pending_requests(now=1004 + auth.REQUEST_TTL)] == [d["id"]]


def test_access_request_rate_limit_per_address():
    a = auth.request_access("steamdeck", "192.0.2.20", now=1000)
    assert auth.cancel_request(a["id"], a["poll"], now=1000)
    with pytest.raises(auth.AuthError) as exc:
        auth.request_access("steamdeck", "192.0.2.20", now=1000 + auth.REQUEST_INTERVAL - 1)
    assert (exc.value.code, exc.value.status) == ("too_many", 429)
    b = auth.request_access("notebook", "192.0.2.21", now=1001)    # another address
    auth.cancel_request(b["id"], b["poll"], now=1001)
    auth.request_access("steamdeck", "192.0.2.20", now=1000 + auth.REQUEST_INTERVAL)


def test_a_denied_address_waits_out_the_request_lifetime():
    a = auth.request_access("steamdeck", "192.0.2.20", now=1000)
    assert auth.deny_request(a["id"], now=1010)
    assert auth.poll_access(a["id"], a["poll"], now=1011) == {"state": "denied"}
    for late in (1010 + auth.REQUEST_INTERVAL, 1010 + auth.REQUEST_TTL - 1):
        with pytest.raises(auth.AuthError) as exc:
            auth.request_access("steamdeck", "192.0.2.20", now=late)
        assert (exc.value.code, exc.value.status) == ("too_many", 429)
    b = auth.request_access("notebook", "192.0.2.21", now=1020)    # another address
    auth.cancel_request(b["id"], b["poll"], now=1020)
    auth.request_access("steamdeck", "192.0.2.20", now=1010 + auth.REQUEST_TTL)


def test_deny_all_does_not_block_the_address():
    """Switching requests off is no verdict on the device."""
    auth.request_access("steamdeck", "192.0.2.20", now=1000)
    auth.deny_all_requests(now=1001)
    auth.request_access("steamdeck", "192.0.2.20", now=1000 + auth.REQUEST_INTERVAL)


def test_an_allow_survives_a_corrupt_device_store():
    a = auth.request_access("steamdeck", "192.0.2.20", now=1000)
    assert auth.allow_request(a["id"], now=1001)
    (auth.WEB_DIR / "devices.json").write_text("{")
    with pytest.raises(auth.AuthError) as exc:
        auth.poll_access(a["id"], a["poll"], now=1002)
    assert exc.value.code == "store_invalid"
    (auth.WEB_DIR / "devices.json").unlink()
    got = auth.poll_access(a["id"], a["poll"], now=1003)
    assert got["state"] == "allowed" and got["token"]
    assert [d["name"] for d in auth.devices()] == ["steamdeck"]


@pytest.mark.parametrize("name", ["", " ", "x" * 41, "a\nb", "a\u202eb", None])
def test_access_request_refuses_a_bad_name_and_stores_nothing(name):
    with pytest.raises(auth.AuthError) as exc:
        auth.request_access(name, "192.0.2.20", now=1000)  # type: ignore[arg-type]
    assert exc.value.code == "bad_device"
    assert not (auth.WEB_DIR / "requests.json").exists()
    auth.request_access("steamdeck", "192.0.2.20", now=1001)       # no rate-limit hit


def test_access_request_files_are_private():
    req = auth.request_access("steamdeck", "192.0.2.20", now=1000)
    path = auth.WEB_DIR / "requests.json"
    raw = path.read_text()
    assert req["poll"] not in raw and hashlib.sha256(req["poll"].encode()).hexdigest() in raw
    assert stat.S_IMODE(path.stat().st_mode) == 0o600
    assert stat.S_IMODE(auth.WEB_DIR.stat().st_mode) == 0o700
    auth.allow_request(req["id"], now=1000)
    tok = auth.poll_access(req["id"], req["poll"], now=1001)["token"]
    assert tok not in path.read_text() and tok not in (auth.WEB_DIR / "devices.json").read_text()


def test_access_request_carries_a_check_number():
    req = auth.request_access("steamdeck", "192.0.2.20", now=1000)
    assert isinstance(req["check"], int) and 10 <= req["check"] <= 99
    assert auth.pending_requests(now=1001) == [
        {"id": req["id"], "name": "steamdeck", "address": "192.0.2.20", "created": 1000,
         "check": req["check"]}]


def test_pending_requests_read_without_writing():
    """The desktop calls it from a file watcher on the GUI thread: no lock,
    no write, expired entries left out only."""
    auth.request_access("steamdeck", "192.0.2.20", now=1000)
    path = auth.WEB_DIR / "requests.json"
    before = path.read_bytes(), path.stat().st_mtime_ns
    assert auth.pending_requests(now=1000 + auth.REQUEST_TTL) == []
    assert (path.read_bytes(), path.stat().st_mtime_ns) == before
    path.write_text("{")
    assert auth.pending_requests() == []


def test_a_corrupt_request_store_is_replaced_on_the_next_request():
    auth._dir()
    (auth.WEB_DIR / "requests.json").write_text("[1, 2")
    req = auth.request_access("steamdeck", "192.0.2.20", now=1000)
    assert [r["id"] for r in auth.pending_requests(now=1001)] == [req["id"]]


# -- CLI -------------------------------------------------------------------------

def test_cli_invite_devices_revoke(capsys, monkeypatch):
    from podstage import cli
    monkeypatch.setattr(cli.runtime, "lan_ips", lambda: ["192.0.2.10", "192.0.2.11"])
    assert cli.main(["web", "invite"]) == 0
    out = capsys.readouterr().out
    code = out.split("http://192.0.2.10:47800/i/")[1].split()[0]
    assert f"http://192.0.2.11:47800/i/{code}" in out
    auth.redeem(code, "phone")
    assert cli.main(["web", "devices"]) == 0
    assert "phone" in capsys.readouterr().out
    assert cli.main(["web", "revoke", "phone"]) == 0
    assert cli.main(["web", "revoke", "phone"]) == 1
    assert auth.devices() == []


def test_cli_invite_on_loopback_prints_the_loopback_url(capsys, monkeypatch):
    from podstage import cli, config
    config.CONFIG_FILE.write_text('[web]\nbind = "127.0.0.1"\nport = 47801\n')
    monkeypatch.setattr(cli.runtime, "lan_ips", lambda: ["192.0.2.10"])
    assert cli.main(["web", "invite"]) == 0
    out = capsys.readouterr().out
    assert "http://127.0.0.1:47801/i/" in out and "192.0.2.10" not in out


def test_a_late_allow_leaves_time_for_the_pickup():
    a = auth.request_access("steamdeck", "192.0.2.20", now=1000)
    assert auth.allow_request(a["id"], now=999 + auth.REQUEST_TTL)
    late = 999 + auth.REQUEST_TTL + auth.PICKUP_GRACE - 1
    got = auth.poll_access(a["id"], a["poll"], now=late)
    assert got["state"] == "allowed" and got["token"]
    b = auth.request_access("notebook", "192.0.2.21", now=2000)
    assert auth.deny_request(b["id"], now=1999 + auth.REQUEST_TTL)
    assert auth.poll_access(b["id"], b["poll"], now=2000 + auth.REQUEST_TTL) == {"state": "expired"}


def test_cancel_frees_the_slot_and_ends_the_request():
    a = auth.request_access("steamdeck", "192.0.2.20", now=1000)
    assert auth.cancel_request(a["id"], a["poll"], now=1001)
    assert auth.pending_requests(now=1001) == []
    assert auth.poll_access(a["id"], a["poll"], now=1002) == {"state": "unknown"}
    assert not auth.allow_request(a["id"], now=1002)
    assert not auth.cancel_request(a["id"], a["poll"], now=1002)
    # The same device asks again once the interval passed: no 409.
    b = auth.request_access("steamdeck", "192.0.2.20", now=1000 + auth.REQUEST_INTERVAL)
    assert [r["id"] for r in auth.pending_requests(now=1031)] == [b["id"]]


def test_cancel_with_a_wrong_secret_leaves_the_request():
    a = auth.request_access("steamdeck", "192.0.2.20", now=1000)
    assert not auth.cancel_request(a["id"], "wrong", now=1001)
    assert not auth.cancel_request("nope", a["poll"], now=1001)
    assert [r["id"] for r in auth.pending_requests(now=1001)] == [a["id"]]


def test_deny_all_requests_ends_every_pending_one():
    a = auth.request_access("steamdeck", "192.0.2.20", now=1000)
    assert auth.deny_all_requests(now=1001) == 1
    assert auth.pending_requests(now=1001) == []
    assert auth.poll_access(a["id"], a["poll"], now=1002) == {"state": "denied"}
    assert auth.deny_all_requests(now=1003) == 0
