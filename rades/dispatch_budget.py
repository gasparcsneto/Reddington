"""Strict dispatch accounting for the optional RADES parallel batch budget."""

import json
import os
import re
import secrets
import stat

from rades import ledger


FIELDS = ("tokens", "model_calls")
MAX_COUNT = 1_000_000_000_000
MAX_OBSERVATION_BYTES = 4096
RECEIPT = re.compile(r"[A-Za-z0-9][A-Za-z0-9_./:-]{0,127}")
SOURCES = ("provider_reported", "no_model_calls")

SCHEMA = """
CREATE TABLE parallel_budget (
    id INTEGER PRIMARY KEY CHECK(id=1),
    tokens INTEGER NOT NULL,
    model_calls INTEGER NOT NULL
);
CREATE TABLE parallel_task_budget (
    task_id TEXT PRIMARY KEY REFERENCES task(id),
    tokens INTEGER NOT NULL,
    model_calls INTEGER NOT NULL
);
CREATE TABLE parallel_budget_reservation (
    fence INTEGER PRIMARY KEY REFERENCES event(seq),
    task_id TEXT NOT NULL REFERENCES task(id),
    worker TEXT NOT NULL,
    lease_hash TEXT NOT NULL,
    tokens INTEGER NOT NULL,
    model_calls INTEGER NOT NULL,
    observed_tokens INTEGER,
    observed_model_calls INTEGER,
    source TEXT,
    receipt_hash TEXT UNIQUE,
    observed_at INTEGER
);
"""


def quantities(record):
    if not isinstance(record, dict) or record.keys() != set(FIELDS):
        raise ValueError("Specify tokens and model_calls exactly")
    if any(type(record[key]) is not int or not 0 <= record[key] <= MAX_COUNT for key in FIELDS):
        raise ValueError("Budget quantities must be bounded nonnegative integers")
    if record["tokens"] and not record["model_calls"]:
        raise ValueError("Nonzero tokens require model calls")
    return record


def plan_budget(plan):
    if "budget" not in plan:
        if any("budget" in task for task in plan["tasks"]):
            raise ValueError("Per-task budgets require a batch budget")
        return None
    limit = quantities(plan["budget"])
    reservations = {}
    for task in plan["tasks"]:
        if "budget" not in task:
            raise ValueError(f"Missing budget for task {task['id']}")
        allocation = quantities(task["budget"])
        if any(allocation[key] > limit[key] for key in FIELDS):
            raise ValueError(f"Task {task['id']} exceeds the batch budget")
        reservations[task["id"]] = allocation
    return limit, reservations


def install(db, configuration):
    if configuration is None:
        return
    limit, reservations = configuration
    ledger.apply_schema(db, SCHEMA)
    db.execute(
        "INSERT INTO parallel_budget VALUES (1,?,?)", tuple(limit[key] for key in FIELDS)
    )
    db.executemany(
        "INSERT INTO parallel_task_budget VALUES (?,?,?)",
        ((task, values["tokens"], values["model_calls"]) for task, values in reservations.items()),
    )


def allowances(db):
    return {
        row["task_id"]: {key: row[key] for key in FIELDS}
        for row in db.execute("SELECT task_id,tokens,model_calls FROM parallel_task_budget")
    }


def configuration(db):
    tables = db.execute(
        """SELECT count(*) FROM sqlite_schema WHERE type='table'
           AND name IN ('parallel_budget','parallel_task_budget','parallel_budget_reservation')"""
    ).fetchone()[0]
    if tables != 3:
        raise ValueError("Missing strict budget tables")
    row = db.execute("SELECT tokens,model_calls FROM parallel_budget WHERE id=1").fetchone()
    if not row:
        raise ValueError("Missing strict budget configuration")
    return quantities(dict(row))


def snapshot(db, now, limit):
    if limit is None:
        return None
    state = db.execute(
        """SELECT r.fence,r.tokens,r.model_calls,r.observed_tokens,r.observed_model_calls,
                  a.fence IS NOT NULL AND t.lease_until>?1 AS running
           FROM parallel_budget_reservation r
           LEFT JOIN parallel_assignment a ON a.fence=r.fence
           JOIN task t ON t.id=r.task_id ORDER BY r.fence""", (now,),
    )
    held = dict.fromkeys(FIELDS, 0)
    recorded = dict.fromkeys(FIELDS, 0)
    missing = []
    exceeded = []
    for row in state:
        if row["observed_tokens"] is None:
            for key in FIELDS:
                held[key] += row[key]
            if not row["running"]:
                missing.append(row["fence"])
        else:
            for key in FIELDS:
                recorded[key] += row["observed_" + key]
            if any(row["observed_" + key] > row[key] for key in FIELDS):
                exceeded.append(row["fence"])
    remaining = {key: limit[key] - held[key] - recorded[key] for key in FIELDS}
    reasons = []
    if missing:
        reasons.append("observations_required")
    if exceeded:
        reasons.append("reservation_exceeded")
    if any(value < 0 for value in remaining.values()):
        reasons.append("batch_budget_exceeded")
    return {
        "limit": limit,
        "reserved": held,
        "confirmed": recorded,
        "remaining": remaining,
        "pause_reasons": reasons,
        "pending_observation_fences": missing,
        "exceeded_reservation_fences": exceeded,
    }


def reserve(db, task, worker, fence, lease):
    allocation = db.execute(
        """INSERT INTO parallel_budget_reservation(fence,task_id,worker,lease_hash,tokens,model_calls)
           SELECT ?,task_id,?,?,tokens,model_calls FROM parallel_task_budget WHERE task_id=?
           RETURNING tokens,model_calls""",
        (fence, worker, ledger.digest(lease), task),
    ).fetchone()
    if not allocation:
        raise ValueError("The task budget is missing")
    return dict(allocation)


def observation_values(observation):
    if not isinstance(observation, dict) or observation.keys() != {*FIELDS, "source", "receipt"}:
        raise ValueError("Specify tokens, model_calls, source and receipt")
    counts = quantities({key: observation[key] for key in FIELDS})
    source = observation["source"]
    receipt = observation["receipt"]
    if source not in SOURCES:
        raise ValueError("Use provider_reported or no_model_calls; estimates cannot settle a strict budget")
    if source == "no_model_calls" and any(counts.values()):
        raise ValueError("no_model_calls requires zero tokens and calls")
    if not isinstance(receipt, str) or not RECEIPT.fullmatch(receipt):
        raise ValueError("Use a short canonical receipt identifier")
    return (counts["tokens"], counts["model_calls"], source, ledger.digest(receipt))


def load_observation(path):
    def unique_fields(pairs):
        document = dict(pairs)
        if len(document) != len(pairs):
            raise ValueError("Duplicate observation field")
        return document

    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(descriptor, "rb") as source:
        metadata = os.fstat(source.fileno())
        if not stat.S_ISREG(metadata.st_mode):
            raise ValueError("Use a regular observation file")
        raw = source.read(MAX_OBSERVATION_BYTES + 1)
    if len(raw) > MAX_OBSERVATION_BYTES:
        raise ValueError("Observation exceeds the input limit")
    return json.loads(raw, object_pairs_hook=unique_fields)


def reconcile(db, claim, observation, now):
    values = observation_values(observation)
    row = db.execute(
        """SELECT r.*,a.fence IS NOT NULL AND t.lease_until>?1 AS running
           FROM parallel_budget_reservation r
           LEFT JOIN parallel_assignment a ON a.fence=r.fence
           JOIN task t ON t.id=r.task_id WHERE r.fence=?2""", (now, claim["fence"]),
    ).fetchone()
    if (
        not row
        or row["task_id"] != claim["id"]
        or row["worker"] != claim["worker"]
        or not secrets.compare_digest(row["lease_hash"], ledger.digest(claim["lease"]))
    ):
        raise ValueError("The original budget reservation receipt is required")
    if row["receipt_hash"] is not None:
        previous = tuple(row[key] for key in ("observed_tokens", "observed_model_calls", "source", "receipt_hash"))
        if previous != values:
            raise ValueError("A different observation is already recorded for this fence")
        return False
    if row["running"]:
        raise ValueError("Finish or defer the assignment before reconciling its usage")
    if db.execute(
        "SELECT 1 FROM parallel_budget_reservation WHERE receipt_hash=?", (values[3],)
    ).fetchone():
        raise ValueError("The receipt already belongs to a different fence")
    db.execute(
        """UPDATE parallel_budget_reservation
           SET observed_tokens=?,observed_model_calls=?,source=?,receipt_hash=?,observed_at=?
           WHERE fence=?""", (*values, now, claim["fence"]),
    )
    return True
