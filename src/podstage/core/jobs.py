"""In-memory runner for long actions, one running job per lane.

A job runs ``fn(ctx)`` in a daemon thread. Everything the thread logs through
the ``podstage`` logger lands in ``Job.log``; records from other threads do
not. An exception carrying a ``blockers`` attribute (``actions.types.Blocked``,
matched by attribute to avoid an import cycle) ends the job ``blocked``, any
other exception ``failed``; neither reaches the caller. Jobs are lost when the
process exits. A running job holds ``locks.JOBS_LOCK`` shared, so another
process sees it (``locks.jobs_busy``).
"""

import secrets
import threading
import time
from collections import deque
from collections.abc import Callable
from dataclasses import dataclass, field

from . import locks as _locks
from . import log as _logmod

# ``checks`` runs the read-only doctor, so a check never waits for an image
# build on ``maintenance``.
LANES = ("session", "maintenance", "checks")
LOG_LINES = 500
KEEP_FINISHED = 20


class _Tail(list[str]):
    """List that keeps only its last ``LOG_LINES`` items on append."""

    def append(self, item: str) -> None:
        super().append(item)
        if len(self) > LOG_LINES:
            del self[:-LOG_LINES]


@dataclass
class Job:
    id: str
    lane: str
    kind: str
    state: str = "running"
    progress: dict | None = None
    log: list[str] = field(default_factory=_Tail)
    result: object = None
    blockers: list[dict] = field(default_factory=list)
    error: str = ""
    # The failure's ActionError code, "" for any other exception: a front end
    # tells a lost race from a failed start by it, not by the English error.
    code: str = ""
    # The sandbox the job acts on, "" for none: a viewer of that sandbox
    # shows the job without having started it.
    sandbox: str = ""
    started: float = field(default_factory=time.time)
    finished: float | None = None
    # The runner's lock: it writes the final fields under it, to_dict reads
    # under it. Without it a poll can see a finished state with no result,
    # and stops polling on that wrong view without an error.
    _lock: threading.Lock = field(default_factory=threading.Lock, repr=False, compare=False)

    def to_dict(self) -> dict:
        """Consistent copy; never call it while holding the runner's lock."""
        with self._lock:
            return {
                "id": self.id,
                "lane": self.lane,
                "kind": self.kind,
                "sandbox": self.sandbox,
                "state": self.state,
                "progress": dict(self.progress) if self.progress is not None else None,
                "log": list(self.log),
                "result": self.result,
                "blockers": list(self.blockers),
                "error": self.error,
                "code": self.code,
                "started": self.started,
                "finished": self.finished,
            }


class JobContext:
    """Handed to the job function: progress and extra log lines."""

    def __init__(self, job: Job) -> None:
        self._job = job

    def progress(self, **data) -> None:
        """Replace the job's progress with ``data``."""
        self._job.progress = dict(data)

    def log(self, line: str) -> None:
        self._job.log.append(line)


class LaneBusy(RuntimeError):
    """The lane already runs ``job``."""

    def __init__(self, job: Job) -> None:
        super().__init__(f"lane {job.lane} is busy with job {job.id} ({job.kind})")
        self.job = job


class JobRunner:
    def __init__(self) -> None:
        # Guards _jobs, _lanes, _finished and every job's final fields;
        # shared with each Job for to_dict.
        self._lock = threading.Lock()
        self._jobs: dict[str, Job] = {}
        self._done: dict[str, threading.Event] = {}
        self._lanes: dict[str, str] = {}
        self._finished: deque[str] = deque()

    def submit(self, lane: str, kind: str, fn: Callable[[JobContext], object],
               sandbox: str = "") -> Job:
        """Start ``fn`` in a new thread; :class:`LaneBusy` while the lane runs a job."""
        if lane not in LANES:
            raise ValueError(f"unknown lane: {lane}")
        with self._lock:
            busy = self._lanes.get(lane)
            if busy is not None:
                raise LaneBusy(self._jobs[busy])
            job = Job(id=secrets.token_hex(6), lane=lane, kind=kind, sandbox=sandbox,
                      _lock=self._lock)
            self._jobs[job.id] = job
            self._done[job.id] = threading.Event()
            self._lanes[lane] = job.id
        threading.Thread(target=self._run, args=(job, fn), name=f"podstage-job-{kind}", daemon=True).start()
        return job

    def _run(self, job: Job, fn: Callable[[JobContext], object]) -> None:
        state, result, blockers, error, code = "failed", None, [], "", ""
        try:
            with _locks.job_held(), _logmod.capture(job.log, threading.get_ident()):
                result = fn(JobContext(job))
            state = "done"
        except BaseException as exc:  # noqa: BLE001 - a job must end in a state, whatever it raises
            error = str(exc) or type(exc).__name__
            found_code = getattr(exc, "code", "")
            code = found_code if isinstance(found_code, str) else ""
            found = getattr(exc, "blockers", None)
            if found is not None:
                blockers = [b.to_dict() for b in found]
                state = "blocked"
        finally:
            with self._lock:
                job.state, job.result, job.blockers, job.error = state, result, blockers, error
                job.code = code
                job.finished = time.time()
                done = self._done[job.id]
                del self._lanes[job.lane]
                self._finished.append(job.id)
                while len(self._finished) > KEEP_FINISHED:
                    old = self._finished.popleft()
                    del self._jobs[old]
                    del self._done[old]
            done.set()

    def get(self, job_id: str) -> Job | None:
        with self._lock:
            return self._jobs.get(job_id)

    def active(self) -> list[Job]:
        with self._lock:
            return [j for j in self._jobs.values() if j.state == "running"]

    def wait(self, job_id: str, timeout: float) -> Job:
        """The job once finished, or still running after ``timeout`` seconds.
        KeyError for an unknown or dropped id."""
        with self._lock:
            job, done = self._jobs[job_id], self._done[job_id]
        done.wait(timeout)
        return job
