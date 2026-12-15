"""Persist exact-head GitHub CI observations independently of implementation attempts."""

from dataclasses import dataclass
import time


SCHEMA = """
CREATE TABLE IF NOT EXISTS ci_wait (
    pr INTEGER NOT NULL,
    head TEXT NOT NULL,
    started INTEGER NOT NULL,
    next_poll INTEGER NOT NULL,
    polls INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'queued',
    run INTEGER,
    conclusion TEXT,
    PRIMARY KEY(pr,head)
);
"""

PENDING = frozenset({"queued", "in_progress", "api_unavailable"})
MAX_AGE = 24 * 60 * 60
MAX_POLLS = 108
MAX_INTERVAL = 15 * 60
PROBE_LEASE = 45  # Two GitHub calls, each with a 15-second timeout.


@dataclass(frozen=True)
class Observation:
    status: str
    run: int | None = None
    conclusion: str | None = None


class TransientApiError(Exception):
    """The request can be retried without changing the candidate."""


def classify(runs, head):
    if not runs:
        return Observation("queued")
    run = runs[0]
    if run["head_sha"] != head:
        return Observation("head_changed")
    if type(run["id"]) is not int or run["id"] <= 0:
        raise ValueError("Invalid GitHub Actions run identifier")
    status = run["status"]
    if status in {"queued", "requested", "waiting", "pending"}:
        return Observation("queued", run["id"])
    if status == "in_progress":
        return Observation("in_progress", run["id"])
    if status != "completed":
        raise ValueError("Unknown GitHub Actions run status")
    conclusion = run["conclusion"]
    if conclusion == "success":
        return Observation("success", run["id"], conclusion)
    if conclusion == "cancelled":
        return Observation("cancelled", run["id"], conclusion)
    if conclusion in {"action_required", "failure", "neutral", "skipped", "stale", "timed_out",
                      "startup_failure"}:
        return Observation("failed", run["id"], conclusion)
    raise ValueError("Unknown GitHub Actions conclusion")


def current(db, pr, head):
    return dict(db.execute("SELECT * FROM ci_wait WHERE pr=? AND head=?", (pr, head)).fetchone())


def tick(db, pr, head, probe, clock=time.time):
    """Reserve a due poll, release SQLite while querying, then fence late observations."""
    now = int(clock())
    with db:
        db.execute("BEGIN IMMEDIATE")
        db.execute("""
            INSERT INTO ci_wait(pr,head,started,next_poll) VALUES(?,?,?,?)
            ON CONFLICT(pr,head) DO NOTHING
        """, (pr, head, now, now))
        row = current(db, pr, head)
        if row["status"] not in PENDING:
            return row
        if now >= row["started"] + MAX_AGE:
            db.execute("UPDATE ci_wait SET status='wait_limit' WHERE pr=? AND head=?", (pr, head))
            return current(db, pr, head)
        if row["next_poll"] > now:
            return row
        if row["polls"] >= MAX_POLLS:
            db.execute("UPDATE ci_wait SET status='wait_limit' WHERE pr=? AND head=?", (pr, head))
            return current(db, pr, head)
        poll = row["polls"] + 1
        db.execute("UPDATE ci_wait SET polls=?,next_poll=? WHERE pr=? AND head=?",
                   (poll, now + PROBE_LEASE, pr, head))

    try:
        outcome = probe()
    except TransientApiError:
        outcome = Observation("api_unavailable")
    finished = max(now, int(clock()))
    delay = min(MAX_INTERVAL, 15 * (2 ** min(poll - 1, 6)))
    with db:
        db.execute("""
            UPDATE ci_wait SET status=?,run=COALESCE(?,run),conclusion=?,next_poll=min(?,started+?)
            WHERE pr=? AND head=? AND polls=? AND status IN ('queued','in_progress','api_unavailable')
        """, (outcome.status, outcome.run, outcome.conclusion, finished + delay, MAX_AGE, pr, head, poll))
        return current(db, pr, head)


def wait(db, pr, head, probe, seconds, *, clock=time.time, monotonic=time.monotonic, sleep=time.sleep):
    """Wait for a finite invocation; a later process can start from the same row."""
    deadline = monotonic() + seconds
    while True:
        row = tick(db, pr, head, probe, clock)
        if row["status"] not in PENDING:
            return row
        delay = max(1, row["next_poll"] - int(clock()))
        remaining = deadline - monotonic()
        if delay >= remaining:
            return row
        sleep(delay)
