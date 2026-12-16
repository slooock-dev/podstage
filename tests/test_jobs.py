import threading
import types
from typing import ClassVar

import pytest

from podstage.core import jobs, log


def test_job_runs_and_reports_result_progress_and_log():
    r = jobs.JobRunner()

    def work(ctx):
        ctx.progress(step=1, of=2)
        log.get("t").info("hello")
        return {"ok": True}

    j = r.wait(r.submit("session", "start", work).id, 5)
    assert (j.state, j.result, j.progress, j.log) == ("done", {"ok": True}, {"step": 1, "of": 2}, ["hello"])


def test_a_job_names_its_sandbox():
    r = jobs.JobRunner()
    j = r.wait(r.submit("session", "start", lambda ctx: None, sandbox="deck").id, 5)
    assert j.to_dict()["sandbox"] == "deck"
    assert r.wait(r.submit("session", "x", lambda ctx: None).id, 5).to_dict()["sandbox"] == ""


def test_one_job_per_lane_other_lane_free():
    r = jobs.JobRunner()
    gate = threading.Event()
    a = r.submit("session", "start", lambda ctx: gate.wait(5))
    with pytest.raises(jobs.LaneBusy) as e:
        r.submit("session", "stop", lambda ctx: None)
    assert e.value.job.id == a.id
    r.submit("maintenance", "build", lambda ctx: None)
    gate.set()
    assert r.wait(a.id, 5).state == "done"


def test_failure_and_blockers_are_states_not_crashes():
    class B(RuntimeError):
        blockers: ClassVar = [types.SimpleNamespace(to_dict=lambda: {"code": "no_login"})]

    r = jobs.JobRunner()
    assert r.wait(r.submit("session", "x", lambda c: 1 / 0).id, 5).error == "division by zero"
    j = r.wait(r.submit("session", "y", lambda c: (_ for _ in ()).throw(B())).id, 5)
    assert (j.state, j.blockers) == ("blocked", [{"code": "no_login"}])


def test_a_failure_keeps_its_action_code():
    from podstage.core.actions import ActionError

    def refused(ctx):
        raise ActionError("not_login_session", "replaced", 409)

    r = jobs.JobRunner()
    j = r.wait(r.submit("session", "finish_login", refused).id, 5)
    assert (j.state, j.code, j.error) == ("failed", "not_login_session", "replaced")
    assert j.to_dict()["code"] == "not_login_session"
    assert r.wait(r.submit("session", "x", lambda c: 1 / 0).id, 5).to_dict()["code"] == ""


def test_unknown_lane_is_refused_and_old_jobs_are_dropped():
    r = jobs.JobRunner()
    with pytest.raises(ValueError):
        r.submit("x", "k", lambda c: None)
    ids = [r.wait(r.submit("session", "k", lambda c: None).id, 5).id for _ in range(25)]
    assert r.get(ids[0]) is None and r.get(ids[-1]) is not None


def test_finished_state_never_serialises_without_its_outcome(monkeypatch):
    # Hold the worker inside its final write, then serialise from another thread.
    in_final, release = threading.Event(), threading.Event()

    def held_time():
        in_final.set()
        release.wait(5)
        return 1.0

    monkeypatch.setattr(jobs, "time", types.SimpleNamespace(time=held_time))
    r = jobs.JobRunner()
    job = r.submit("session", "k", lambda c: {"ok": True})
    assert in_final.wait(5)
    seen: list[dict] = []
    reader = threading.Thread(target=lambda: seen.append(job.to_dict()))
    reader.start()
    reader.join(0.2)
    release.set()
    reader.join(5)
    (d,) = seen
    assert (d["state"], d["result"], d["finished"]) in [("running", None, None), ("done", {"ok": True}, 1.0)]
