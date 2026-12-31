"""Local Phase 0 ledger. All work and recovery decisions are operator-driven."""

import argparse
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import secrets
import sqlite3
import time

FAILURES = (
    "transient", "environment", "dependency", "code", "test",
    "permission", "security", "licensing", "budget", "human",
)
MAX_ATTEMPTS = 3
MAX_LEASE_SECONDS = 86_400
BASE_SCHEMA = """
CREATE TABLE IF NOT EXISTS objective (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    digest TEXT NOT NULL,
    description TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS task (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    acceptance TEXT NOT NULL,
    role TEXT NOT NULL,
    priority INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending','running','done','blocked'))
        DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    lease_until INTEGER,
    lease_hash TEXT
);
CREATE TABLE IF NOT EXISTS dependency (
    task_id TEXT NOT NULL REFERENCES task(id),
    prerequisite TEXT NOT NULL REFERENCES task(id),
    PRIMARY KEY (task_id, prerequisite)
);
CREATE TABLE IF NOT EXISTS event (
    seq INTEGER PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES task(id),
    kind TEXT NOT NULL,
    timestamp INTEGER NOT NULL,
    detail TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS event_by_task ON event(task_id, seq);
"""
SCHEMA = BASE_SCHEMA + """
CREATE UNIQUE INDEX IF NOT EXISTS one_running_task ON task(state)
    WHERE state = 'running';
"""
READY_TASKS = """
SELECT t.id, t.title, t.acceptance, t.role, t.attempts
FROM task t
WHERE t.state = 'pending' AND NOT EXISTS (
    SELECT 1 FROM dependency d JOIN task p ON p.id = d.prerequisite
    WHERE d.task_id = t.id AND p.state != 'done'
)
AND NOT EXISTS (
    SELECT 1 FROM event e
    WHERE e.seq = (SELECT MAX(seq) FROM event WHERE task_id = t.id)
      AND e.kind = 'defer' AND json_extract(e.detail, '$.resume_after') > ?
)
ORDER BY t.priority, t.id
"""
READY = READY_TASKS + "LIMIT 1"


def digest(value):
    return hashlib.sha256(value.encode()).hexdigest()


def canonical(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False)


def validate_plan(plan):
    from graphlib import TopologicalSorter

    if not plan["objective"].strip() or not plan["tasks"]:
        raise ValueError("An objective and at least one task are required")
    graph = {task["id"]: task["after"] for task in plan["tasks"]}
    if len(graph) != len(plan["tasks"]):
        raise ValueError("Duplicate task ID")
    for task in plan["tasks"]:
        if not all(task[key].strip() for key in ("id", "title", "role", "acceptance")):
            raise ValueError("Task metadata cannot be empty")
        if any(parent not in graph for parent in task["after"]):
            raise ValueError("Unknown prerequisite")
    list(TopologicalSorter(graph).static_order())


def require_serial(db):
    if db.execute(
        "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='parallel_ledger'"
    ).fetchone():
        raise ValueError("Use rades.parallel for a parallel ledger")


def apply_schema(db, script=SCHEMA):
    """Apply RADES table and index declarations in the caller's transaction."""
    for statement in script.split(";"):
        if statement.strip():
            db.execute(statement)


def init(db, plan):
    require_serial(db)
    _init(db, plan)


def _init(db, plan):
    validate_plan(plan)
    fingerprint = digest(canonical(plan))
    current = db.execute("SELECT digest FROM objective").fetchone()
    if current:
        if current["digest"] != fingerprint:
            raise ValueError("Plan differs from this ledger. Preserve it and use a new ledger.")
        return
    db.execute("INSERT INTO objective VALUES (1, ?, ?)", (fingerprint, plan["objective"]))
    for task in plan["tasks"]:
        db.execute(
            "INSERT INTO task (id,title,acceptance,role,priority) VALUES (?,?,?,?,?)",
            tuple(task[key] for key in ("id", "title", "acceptance", "role", "priority")),
        )
    for task in plan["tasks"]:
        db.executemany(
            "INSERT INTO dependency VALUES (?,?)", [(task["id"], key) for key in task["after"]]
        )


def record(db, task_id, kind, now, detail):
    db.execute(
        "INSERT INTO event (task_id,kind,timestamp,detail) VALUES (?,?,?,?)",
        (task_id, kind, now, canonical(detail)),
    )


def claim(db, hypothesis, seconds, now):
    require_serial(db)
    validate_claim(hypothesis, seconds)
    if db.execute("SELECT id FROM task WHERE state = 'running'").fetchone():
        raise ValueError("A task is running. Check its lease and recover if expired.")
    row = db.execute(READY, (now,)).fetchone()
    if not row:
        return None
    return _claim_task(db, row, hypothesis, seconds, now)


def validate_claim(hypothesis, seconds):
    if not hypothesis.strip() or not 1 <= seconds <= MAX_LEASE_SECONDS:
        raise ValueError("Use a nonempty hypothesis and a lease of 1–86400 seconds")


def _claim_task(db, row, hypothesis, seconds, now):
    task_id = row["id"]
    last = db.execute(
        "SELECT kind,detail FROM event WHERE task_id=? ORDER BY seq DESC LIMIT 1", (task_id,)
    ).fetchone()
    deferred = json.loads(last["detail"]) if last and last["kind"] == "defer" else None
    new_attempt = int(deferred is None)
    if new_attempt:
        starts = db.execute(
            "SELECT detail FROM event WHERE task_id=? AND kind IN ('start','resume')", (task_id,)
        )
        if any(json.loads(start["detail"])["hypothesis"] == hypothesis for start in starts):
            raise ValueError("A retry requires a different corrective hypothesis")
    lease = secrets.token_hex(24)
    db.execute(
        """UPDATE task SET state='running', attempts=attempts+?,
           lease_until=?, lease_hash=? WHERE id=?""",
        (new_attempt, now + seconds, digest(lease), task_id),
    )
    claimed = dict(row)
    claimed["attempt"] = claimed.pop("attempts") + new_attempt
    detail = {"hypothesis": hypothesis, "lease_until": now + seconds}
    if deferred is not None:
        detail["reference"] = deferred["reference"]
        claimed["resume_from"] = detail["reference"]
    record(db, task_id, "start" if new_attempt else "resume", now, detail)
    return {**claimed, "lease": lease}


def transition(db, task_id, action, now, **options):
    require_serial(db)
    return _transition(db, task_id, action, now, **options)


def _transition(db, task_id, action, now, *, lease=None, evidence=None, failure=None, note=None):
    row = db.execute("SELECT * FROM task WHERE id=? AND state='running'", (task_id,)).fetchone()
    if not row:
        raise ValueError("Task is not running")
    expired = row["lease_until"] <= now
    if action == "recover":
        if not expired or not note.strip():
            raise ValueError("Recovery requires an expired lease and a reconciliation checkpoint")
        failure = "environment"
    elif expired or not lease or not secrets.compare_digest(row["lease_hash"], digest(lease)):
        raise ValueError("Current, unexpired lease required")
    if action == "done":
        if not evidence.strip():
            raise ValueError("Provide a verified acceptance artifact reference")
        state = "done"
    else:
        if not note.strip():
            raise ValueError("Provide a checkpoint and a next action or blocker")
        state = "pending"
        if row["attempts"] >= MAX_ATTEMPTS or failure in {
            "permission", "security", "licensing", "budget", "human"
        }:
            state = "blocked"
    db.execute(
        "UPDATE task SET state=?, lease_until=NULL, lease_hash=NULL WHERE id=?", (state, task_id)
    )
    record(db, task_id, action, now, {"evidence": evidence, "failure": failure, "checkpoint": note,
                                    "state": state})
    return {"id": task_id, "state": state}


def checkpoint(db, task_id, lease, reference, now, **options):
    require_serial(db)
    return _checkpoint(db, task_id, lease, reference, now, **options)


def _checkpoint(db, task_id, lease, reference, now, *, renew_seconds=None, defer_seconds=None):
    task = db.execute(
        "SELECT lease_hash, lease_until FROM task WHERE id=? AND state='running'", (task_id,)
    ).fetchone()
    if not task or task["lease_until"] <= now or not secrets.compare_digest(
        task["lease_hash"], digest(lease)
    ):
        raise ValueError("Current, unexpired lease required")
    if not reference.strip():
        raise ValueError("Provide a checkpoint reference")
    detail = {"reference": reference}
    if defer_seconds is not None:
        if renew_seconds is not None or not 1 <= defer_seconds <= MAX_LEASE_SECONDS:
            raise ValueError("Defer the checkpoint for 1–86400 seconds without renewing its lease")
        db.execute(
            "UPDATE task SET state='pending', lease_until=NULL, lease_hash=NULL WHERE id=?",
            (task_id,),
        )
        detail["resume_after"] = now + defer_seconds
        record(db, task_id, "defer", now, detail)
        return detail
    if renew_seconds is not None:
        started = db.execute(
            """SELECT timestamp FROM event WHERE task_id=? AND kind IN ('start','resume')
               ORDER BY seq DESC LIMIT 1""",
            (task_id,),
        ).fetchone()
        deadline = now + renew_seconds
        if started is None or not task["lease_until"] < deadline <= started["timestamp"] + MAX_LEASE_SECONDS:
            raise ValueError("A renewal must extend the lease within 86400 seconds of its start")
        changed = db.execute(
            "UPDATE task SET lease_until=? WHERE id=? AND state='running' AND lease_hash=? AND lease_until=?",
            (deadline, task_id, task["lease_hash"], task["lease_until"]),
        ).rowcount
        if changed != 1:
            raise ValueError("Lease changed before renewal")
        detail.update(previous_lease_until=task["lease_until"], lease_until=deadline)
    record(db, task_id, "checkpoint", now, detail)
    return detail


def status(db, *, include_events=True, now=None):
    require_serial(db)
    result = _snapshot(db, include_events=include_events)
    now = int(time.time()) if now is None else now
    next_task = db.execute(READY, (now,)).fetchone()
    if any(task["state"] == "running" for task in result["tasks"]):
        next_task = None
    return {**result, "next": dict(next_task) if next_task else None}


def _snapshot(db, *, include_events=True):
    objective = db.execute("SELECT description, digest FROM objective").fetchone()
    if objective is None:
        raise ValueError("Initialize the ledger first")
    tasks = [
        dict(row) for row in db.execute(
            """SELECT t.id,t.title,t.acceptance,t.role,t.priority,t.state,t.attempts,t.lease_until,
                      CASE WHEN e.kind='defer' THEN json_extract(e.detail, '$.resume_after') END AS resume_after
               FROM task t LEFT JOIN event e ON e.seq = (
                   SELECT MAX(seq) FROM event WHERE task_id=t.id
               ) ORDER BY t.id"""
        )
    ]
    prerequisites = {task["id"]: [] for task in tasks}
    for item in db.execute("SELECT * FROM dependency ORDER BY task_id, prerequisite"):
        prerequisites[item["task_id"]].append(item["prerequisite"])
    for task in tasks:
        task["after"] = prerequisites[task["id"]]
        if task["resume_after"] is None:
            del task["resume_after"]
    events = [
        {**dict(row), "detail": json.loads(row["detail"])}
        for row in db.execute("SELECT * FROM event ORDER BY seq")
    ] if include_events else []
    return {
        "objective": dict(objective), "tasks": tasks, "events": events,
    }


def cli():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--db", type=Path, default=Path(".rades/phase-0.sqlite"))
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("init").add_argument("plan", type=Path)
    commands.add_parser("status")
    start = commands.add_parser("start")
    start.add_argument("hypothesis")
    start.add_argument("--seconds", type=int, default=3600)
    for action, field in (("done", "evidence"), ("fail", "note"), ("recover", "note"),
                          ("checkpoint", "reference")):
        command = commands.add_parser(action)
        command.add_argument("task")
        command.add_argument(field)
        if action != "recover":
            command.add_argument("--lease", required=True)
        if action == "fail":
            command.add_argument("--failure", required=True, choices=FAILURES)
        if action == "checkpoint":
            timing = command.add_mutually_exclusive_group()
            timing.add_argument("--renew-seconds", type=int)
            timing.add_argument("--defer-seconds", type=int)
    args = parser.parse_args()

    os.umask(0o077)
    if args.action == "init":
        args.db.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    elif not args.db.is_file():
        parser.error("Ledger missing. Run init first.")
    try:
        with closing(sqlite3.connect(args.db)) as db:
            db.row_factory = sqlite3.Row
            db.execute("PRAGMA foreign_keys=ON")
            with db:
                db.execute("BEGIN" if args.action == "status" else "BEGIN IMMEDIATE")
                now = int(time.time())
                if args.action == "init":
                    require_serial(db)
                    apply_schema(db, SCHEMA)
                    init(db, json.loads(args.plan.read_text(encoding="utf-8")))
                    result = status(db, now=now)
                elif args.action == "status":
                    result = status(db, now=now)
                elif args.action == "start":
                    result = claim(db, args.hypothesis, args.seconds, now)
                elif args.action == "checkpoint":
                    detail = checkpoint(
                        db, args.task, args.lease, args.reference, now,
                        renew_seconds=args.renew_seconds, defer_seconds=args.defer_seconds,
                    )
                    result = {"id": args.task, "checkpoint": args.reference}
                    for key in ("lease_until", "resume_after"):
                        if key in detail:
                            result[key] = detail[key]
                else:
                    result = transition(
                        db, args.task, args.action, now, lease=getattr(args, "lease", None),
                        evidence=getattr(args, "evidence", None), failure=getattr(args, "failure", None),
                        note=getattr(args, "note", None),
                    )
        print(json.dumps(result, indent=2, ensure_ascii=False))
    except (ValueError, KeyError, TypeError, OSError, sqlite3.Error) as error:
        parser.error(str(error))


if __name__ == "__main__":
    cli()
