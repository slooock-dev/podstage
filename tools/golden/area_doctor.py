"""firewall: the stream, mDNS and web firewall verdicts of doctor for
firewalld answers and ufw files. firewall-cmd is faked (doctor._run
answers from input/case.json); the 0.10 config.toml with the port bases
and the [web] table is written by the recorder and not stored: its keys
name a stream implementation."""

from __future__ import annotations

import dataclasses
import json

from fixtures import FIX, Case

_UFW_HEAD = "*filter\n:ufw-user-input - [0:0]\n### RULES ###\n"
_UFW_TAIL = "### END RULES ###\nCOMMIT\n"


def _rules(*lines: str) -> str:
    return _UFW_HEAD + "".join(f"-A ufw-user-input {line}\n" for line in lines) + _UFW_TAIL


_ALL_DEFAULT = ["-p tcp --dport 47984 -j ACCEPT", "-p tcp --dport 47989 -j ACCEPT",
                "-p tcp --dport 48010 -j ACCEPT", "-p udp --dport 47998:48000 -j ACCEPT",
                "-p udp --dports 48100,48200 -j ACCEPT", "-p udp --dport 5353 -j ACCEPT",
                "-p tcp --dport 47800 -j ACCEPT"]

# name -> neutral description of the host
_CASES = {
    "no-firewall": {"bases": [], "web": {"enabled": True}},
    "firewalld-all-open": {"bases": [47989], "web": {"enabled": True},
                           "firewalld": {"state": "running", "ports": "1025-65535/tcp "
                                         "1025-65535/udp", "mdns": "yes"}},
    "firewalld-some-closed": {"bases": [47989, 48989], "web": {"enabled": True, "port": 47801},
                              "firewalld": {"state": "running",
                                            "ports": "47984/tcp 47989/tcp 48010/tcp "
                                                     "47998-48000/udp 8080/tcp",
                                            "mdns": "no"}},
    "firewalld-query-fails": {"bases": [], "web": {"enabled": True},
                              "firewalld": {"state": "running", "ports_rc": 1,
                                            "ports": "FirewallD is not running", "mdns": ""}},
    "firewalld-web-off": {"bases": [50000], "web": {"enabled": False},
                          "firewalld": {"state": "running", "ports": "", "mdns": "no"}},
    "firewalld-loopback-web": {"bases": [], "web": {"enabled": True, "bind": "127.0.0.1"},
                               "firewalld": {"state": "running", "ports": "", "mdns": "yes"}},
    "ufw-all-open": {"bases": [], "web": {"enabled": True},
                     "ufw": {"enabled": "ENABLED=yes", "rules": _rules(*_ALL_DEFAULT)}},
    "ufw-shadowed": {"bases": [], "web": {"enabled": True},
                     "ufw": {"enabled": "ENABLED=yes", "rules": _rules(
                         "-p tcp --dport 47989 -j DROP", "-p tcp --dport 47800 -j REJECT",
                         *_ALL_DEFAULT, "-p udp --dport 48000 -j DROP")}},
    "ufw-restricted": {"bases": [], "web": {"enabled": True},
                       "ufw": {"enabled": "ENABLED = \"yes\"", "rules": _rules(
                           "-p tcp --dport 47984 -s 192.168.0.0/16 -j ACCEPT",
                           "-p tcp --dport 47989 -i eth0 -j ACCEPT",
                           "-p udp --dport 5353 -m limit --limit 3/min -j ACCEPT",
                           "-p tcp --dports 47984,47989,48010 -j ACCEPT",
                           "-p tcp --dport 1:65535 -j ACCEPT")}},
    "ufw-unreadable-recorded": {
        "bases": [], "web": {"enabled": True},
        "ufw": {"enabled": "ENABLED=yes", "rules": None},
        "fix_record": {"stream firewall": ["47984/tcp", "47989/tcp", "48010/tcp",
                                           "47998/udp", "47999/udp", "48000/udp",
                                           "48100/udp", "48200/udp"],
                       "mdns firewall": True, "web firewall": ["47800/tcp"]}},
    "ufw-unreadable-other-base": {
        "bases": [49000], "web": {"enabled": True, "port": 47802},
        "ufw": {"enabled": "ENABLED=yes", "rules": None},
        "fix_record": {"stream firewall": ["47984/tcp"], "web firewall": ["47800/tcp"]}},
    "ufw-installed-disabled": {"bases": [], "web": {"enabled": True},
                               "ufw": {"enabled": "ENABLED=no", "rules": _rules()}},
    "ufw-not-installed": {"bases": [], "web": {"enabled": True},
                          "ufw": {"enabled": "ENABLED=yes", "rules": _rules(),
                                  "binary": False}},
}


def _fake_run(fw: dict | None):
    def run(cmd: list[str], timeout: int = 10) -> tuple[int, str]:
        if fw is None or cmd[0] != "firewall-cmd":
            return 127, f"[Errno 2] No such file or directory: '{cmd[0]}'"
        if cmd[1:] == ["--state"]:
            return (0, fw["state"]) if fw["state"] == "running" else (252, "not running")
        if cmd[1:] == ["--list-ports"]:
            return fw.get("ports_rc", 0), fw["ports"]
        if cmd[1:] == ["--query-service=mdns"]:
            return (0, "yes") if fw["mdns"] == "yes" else (1, fw["mdns"])
        return 1, "unknown"
    return run


def record_firewall(env) -> list[Case]:
    dr, c = env.m["doctor"], env.m["config"]
    cases = []
    for name, spec in _CASES.items():
        env.reset(real=True)
        cfg = c.AppConfig(sessions=[c.SessionConfig(name=f"stream-{chr(97 + i)}",
                                                    sunshine_port_base=b)
                                    for i, b in enumerate(spec["bases"])],
                          web=c.WebConfig(**spec["web"]))
        cfg.save(c.CONFIG_FILE)
        ufw = spec.get("ufw")
        if ufw is not None:
            if ufw.get("binary", True):
                env.root.write(f"{FIX}/sbin/ufw", "#!/bin/sh\n", mode=0o755)
            env.root.write(f"{FIX}/etc/ufw/ufw.conf", f"# ufw\n{ufw['enabled']}\nLOGLEVEL=low\n")
            if ufw["rules"] is not None:
                env.root.write(f"{FIX}/etc/ufw/user.rules", ufw["rules"])
        if "fix_record" in spec:
            env.root.write(f"{FIX}/data/ufw-fix.json", json.dumps(spec["fix_record"]))
        env.patch(dr, "_run", _fake_run(spec.get("firewalld")))
        case = Case("firewall", name, "podstage.core.doctor.check_stream_firewall",
                    "port bases, [web] settings and firewalld answers as in "
                    "input/case.json; ufw files as in input/tree",
                    ids=["R-DOC-04", "T-DOC-01", "R-SET-08"],
                    notes=["also check_mdns and check_web_firewall; bases [] means no "
                           "sandbox (the default base applies)",
                           "ufw lives in /fix/sbin (on the search path of ufw); a "
                           "firewalld state other than running means not running"])
        case.put_json("input/case.json", {
            "stream_port_bases": spec["bases"],
            "web": dataclasses.asdict(c.WebConfig(**spec["web"])),
            "firewalld": spec.get("firewalld"), "ufw_search_dirs": [f"{FIX}/sbin"],
            "ufw_conf": f"{FIX}/etc/ufw/ufw.conf", "ufw_rules": f"{FIX}/etc/ufw/user.rules",
            "fix_record": f"{FIX}/data/ufw-fix.json"})
        case.put_tree("input", env.root, [f"{FIX}/sbin", f"{FIX}/etc", f"{FIX}/data"],
                      mtimes=False)
        out = {}
        for check in (dr.check_stream_firewall, dr.check_mdns, dr.check_web_firewall):
            r = check()
            out[check.__name__] = {"name": r.name, "status": r.status.value,
                                   "detail": r.detail, "fix": r.fix}
        case.put_json("expected/result.json", out)
        cases.append(case)
    return cases
