"""Coordinate disjoint RADES work in a private, complementary SQLite ledger."""

import argparse
from contextlib import closing, contextmanager
import json
import os
from pathlib import Path
import re
import sqlite3
import stat
import time

from rades import codex_usage, dispatch_budget, ledger


MAX_WORKERS = 3
FORMAT = "rades-parallel-v1"
CAPACITY_FORMAT = "rades-parallel-v2"
BUDGET_FORMAT = "rades-parallel-budget-v1"
IDENTIFIER = re.compile(r"[a-z0-9][a-z0-9_-]{0,63}")
PATH_PART = re.compile(r"[A-Za-z0-9_.-]{1,128}")

SCHEMA = ledger.BASE_SCHEMA + """
CREATE TABLE parallel_ledger (
    id INTEGER PRIMARY KEY CHECK(id=1),
    format TEXT NOT NULL,
    workers INTEGER NOT NULL CHECK(workers BETWEEN 1 AND 3)
);
CREATE TABLE parallel_resource (
    task_id TEXT NOT NULL REFERENCES task(id),
    kind TEXT NOT NULL CHECK(kind IN ('path','component')),
    name TEXT NOT NULL,
    PRIMARY KEY(task_id,kind,name)
);
CREATE TABLE parallel_assignment (
    task_id TEXT PRIMARY KEY REFERENCES task(id),
    worker TEXT NOT NULL UNIQUE,
    fence INTEGER NOT NULL UNIQUE REFERENCES event(seq)
);
"""


def valid_path(value):
    if not isinstance(value, str) or len(value) > 512:
        return False
    parts = value.split("/")
    return all(
        PATH_PART.fullmatch(part) and part not in {".", "..", ".git", ".rades"} for part in parts
    )


def valid_identifier(value):
    return isinstance(value, str) and IDENTIFIER.fullmatch(value)


def resources(plan):
    workers = plan.get("workers")
    if plan.get("mode") != "parallel" or type(workers) is not int or not 1 <= workers <= MAX_WORKERS:
        raise ValueError("Specify parallel mode and a worker count of 1–3")
    entries = []
    for task in plan["tasks"]:
        task_resources = []
        for kind, is_valid in (("path", valid_path), ("component", valid_identifier)):
            names = task.get(kind + "s", [])
            if not isinstance(names, list) or any(not is_valid(name) for name in names):
                raise ValueError(f"Invalid {kind} reservation for {task['id']}")
            if len(names) != len(set(names)):
                raise ValueError(f"Duplicate {kind} reservation for {task['id']}")
            task_resources.extend((task["id"], kind, name) for name in names)
        if not task_resources or len(task_resources) > 64:
            raise ValueError(f"Specify 1–64 resources for {task['id']}")
        entries.extend(task_resources)
    return entries


def conflicts(first, second):
    first_kind, first_name = first
    second_kind, second_name = second
    if first_kind != second_kind:
        return False
    if first_name == second_name:
        return True
    return first_kind == "path" and (
        first_name.startswith(second_name + "/") or second_name.startswith(first_name + "/")
    )


def configuration(db):
    marker = db.execute(
        "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='parallel_ledger'"
    ).fetchone()
    if not marker:
        raise ValueError("Initialize a separate parallel ledger first")
    row = db.execute("SELECT format, workers FROM parallel_ledger WHERE id=1").fetchone()
    if not row or row["format"] not in {FORMAT, CAPACITY_FORMAT, BUDGET_FORMAT}:
        raise ValueError("Unsupported parallel ledger format")
    if db.execute("SELECT 1 FROM sqlite_schema WHERE name='one_running_task'").fetchone():
        raise ValueError("Parallel ledger contains the serial index")
    workers = effective_workers(db, row["format"], row["workers"])
    budget = dispatch_budget.configuration(db) if row["format"] == BUDGET_FORMAT else None
    return {"workers": row["workers"], "effective_workers": workers, "budget": budget}


@contextmanager
def connect(path, *, write=False, create=False):
    if create:
        path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        try:
            os.close(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600))
        except FileExistsError:
            pass
    metadata = path.lstat()
    if not stat.S_ISREG(metadata.st_mode) or metadata.st_mode & 0o077:
        raise ValueError("Use a private regular file for the parallel ledger")
    mode = "rw" if write else "ro"
    with closing(sqlite3.connect(path.absolute().as_uri() + f"?mode={mode}", uri=True)) as db, db:
        db.row_factory = sqlite3.Row
        db.execute("PRAGMA foreign_keys=ON")
        db.execute("BEGIN IMMEDIATE" if write else "BEGIN")
        yield db


def initialize(path, plan):
    ledger.validate_plan(plan)
    entries = resources(plan)
    budget = dispatch_budget.plan_budget(plan)
    with connect(path, write=True, create=True) as db:
        tables = {row["name"] for row in db.execute("SELECT name FROM sqlite_schema WHERE type='table'")}
        if not tables:
            ledger.apply_schema(db, SCHEMA)
            format_id = FORMAT if budget is None else BUDGET_FORMAT
            db.execute("INSERT INTO parallel_ledger VALUES (1,?,?)", (format_id, plan["workers"]))
            ledger._init(db, plan)
            db.executemany("INSERT INTO parallel_resource VALUES (?,?,?)", entries)
            dispatch_budget.install(db, budget)
            if budget is not None:
                write_worker_limit(db, plan["workers"])
        else:
            configuration(db)
            ledger._init(db, plan)


def assignments(db, now):
    return [
        {**dict(row), "expired": row["lease_until"] <= now}
        for row in db.execute(
            """SELECT a.task_id,a.worker,a.fence,t.lease_until FROM parallel_assignment a
               JOIN task t ON t.id=a.task_id ORDER BY a.fence"""
        )
    ]


def task_scope(db, task):
    scope = {"paths": [], "components": []}
    for row in db.execute(
        "SELECT kind,name FROM parallel_resource WHERE task_id=? ORDER BY kind,name", (task,)
    ):
        scope[row["kind"] + "s"].append(row["name"])
    return scope


def last_checkpoint(db, task):
    row = db.execute(
        """SELECT kind,detail FROM event WHERE task_id=?
           AND kind IN ('checkpoint','defer','recover','fail') ORDER BY seq DESC LIMIT 1""", (task,)
    ).fetchone()
    if row:
        detail = json.loads(row["detail"])
        return detail.get("reference") or detail.get("checkpoint")
    return None


def effective_workers(db, format_id, ceiling):
    if format_id == FORMAT:
        return ceiling
    if not db.execute(
        "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='parallel_capacity'"
    ).fetchone():
        raise ValueError("Missing parallel capacity configuration")
    row = db.execute("SELECT workers FROM parallel_capacity WHERE id=1").fetchone()
    if not row or not 1 <= row["workers"] <= ceiling:
        raise ValueError("Missing or invalid parallel worker limit")
    return row["workers"]


def write_worker_limit(db, limit):
    db.execute(
        """CREATE TABLE IF NOT EXISTS parallel_capacity (
           id INTEGER PRIMARY KEY CHECK(id=1),
           workers INTEGER NOT NULL CHECK(workers BETWEEN 1 AND 3)
        )"""
    )
    db.execute(
        """INSERT INTO parallel_capacity VALUES (1,?)
           ON CONFLICT(id) DO UPDATE SET workers=excluded.workers""", (limit,),
    )


def limit_workers(path, limit):
    if type(limit) is not int or not 1 <= limit <= MAX_WORKERS:
        raise ValueError("Specify a worker count of 1–3")
    with connect(path, write=True) as db:
        config = configuration(db)
        current = config["effective_workers"]
        if limit > current:
            raise ValueError("The effective worker count can only be reduced")
        if limit < current:
            write_worker_limit(db, limit)
            db.execute(
                "UPDATE parallel_ledger SET format=? WHERE id=1 AND format=?", (CAPACITY_FORMAT, FORMAT)
            )
        return {"workers": config["workers"], "effective_workers": limit}


def available(db, now, limit, budget):
    if limit <= 0:
        return
    if budget is not None and budget["pause_reasons"]:
        return
    remaining = None if budget is None else budget["remaining"].copy()
    allowances = {} if budget is None else dispatch_budget.allowances(db)
    by_task = {}
    for row in db.execute("SELECT task_id,kind,name FROM parallel_resource ORDER BY task_id,kind,name"):
        by_task.setdefault(row["task_id"], []).append((row["kind"], row["name"]))
    held = [
        item
        for row in db.execute("SELECT task_id FROM parallel_assignment")
        for item in by_task[row["task_id"]]
    ]
    for candidate in db.execute(ledger.READY_TASKS, (now,)):
        scope = by_task[candidate["id"]]
        if any(conflicts(a, b) for a in scope for b in held):
            continue
        if remaining is not None:
            allowance = allowances[candidate["id"]]
            if any(amount > remaining[key] for key, amount in allowance.items()):
                continue
            for key, amount in allowance.items():
                remaining[key] -= amount
        yield candidate
        held.extend(scope)
        limit -= 1
        if limit == 0:
            return


def status(path, now=None):
    with connect(path) as db:
        now = int(time.time()) if now is None else now
        config = configuration(db)
        workers = config["workers"]
        effective = config["effective_workers"]
        budget = dispatch_budget.snapshot(db, now, config["budget"])
        held = assignments(db, now)
        return {
            **ledger._snapshot(db, include_events=False),
            "workers": workers,
            "effective_workers": effective,
            "budget": budget,
            "assignments": held,
            "next": [row["id"] for row in available(db, now, effective - len(held), budget)],
        }


def store_lease(path, value):
    descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    try:
        with os.fdopen(descriptor, "w", encoding="utf-8") as target:
            json.dump(value, target)
            target.write("\n")
            target.flush()
            os.fsync(target.fileno())
    except OSError:
        path.unlink()
        raise


def claim(path, worker, hypothesis, seconds, lease_file, now=None):
    if not valid_identifier(worker):
        raise ValueError("Use a canonical worker identifier")
    ledger.validate_claim(hypothesis, seconds)
    with connect(path, write=True) as db:
        now = int(time.time()) if now is None else now
        config = configuration(db)
        workers = config["effective_workers"]
        held = assignments(db, now)
        if any(item["worker"] == worker for item in held):
            raise ValueError("Worker already holds a task; reconcile it before claiming again")
        budget = dispatch_budget.snapshot(db, now, config["budget"])
        selected = next(available(db, now, workers - len(held), budget), None)
        if selected is None:
            return None
        prior = last_checkpoint(db, selected["id"])
        assigned = ledger._claim_task(db, selected, hypothesis, seconds, now)
        if prior:
            assigned.setdefault("resume_from", prior)
        fence = db.execute("SELECT MAX(seq) FROM event").fetchone()[0]
        db.execute("INSERT INTO parallel_assignment VALUES (?,?,?)", (assigned["id"], worker, fence))
        lease = assigned.pop("lease")
        if budget is not None:
            assigned["budget"] = dispatch_budget.reserve(db, assigned["id"], worker, fence, lease)
        scope = task_scope(db, assigned["id"])
        store_lease(lease_file, {"id": assigned["id"], "worker": worker, "fence": fence, "lease": lease})
        return {**assigned, **scope, "worker": worker,
                "fence": fence, "lease_until": now + seconds}


def read_lease(path):
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), encoding="utf-8") as source:
        metadata = os.fstat(source.fileno())
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_mode & 0o077 or metadata.st_size > 4096:
            raise ValueError("Use a private regular file for the lease")
        lease = json.load(source)
    if not isinstance(lease, dict) or lease.keys() != {"id", "worker", "fence", "lease"}:
        raise ValueError("Invalid lease receipt")
    if (
        not all(isinstance(lease[key], str) for key in ("id", "worker", "lease"))
        or type(lease["fence"]) is not int
        or lease["fence"] < 1
    ):
        raise ValueError("Invalid lease receipt")
    return lease


def settle(path, lease_file, action, reference, *, failure=None, renew_seconds=None, defer_seconds=None, now=None):
    receipt = read_lease(lease_file)
    task, worker, fence, lease = (receipt[key] for key in ("id", "worker", "fence", "lease"))
    with connect(path, write=True) as db:
        now = int(time.time()) if now is None else now
        configuration(db)
        if not db.execute(
            "SELECT 1 FROM parallel_assignment WHERE task_id=? AND worker=? AND fence=?",
            (task, worker, fence),
        ).fetchone():
            raise ValueError("The current reservation fence is required")
        if action == "checkpoint":
            result = ledger._checkpoint(
                db, task, lease, reference, now, renew_seconds=renew_seconds, defer_seconds=defer_seconds,
            )
            if defer_seconds is not None:
                db.execute("DELETE FROM parallel_assignment WHERE task_id=?", (task,))
            return {"id": task, "fence": fence, **result}
        if action not in {"done", "fail"} or action == "fail" and failure not in ledger.FAILURES:
            raise ValueError("Specify a valid task transition")
        result = ledger._transition(
            db, task, action, now, lease=lease,
            evidence=reference if action == "done" else None, failure=failure, note=reference,
        )
        db.execute("DELETE FROM parallel_assignment WHERE task_id=?", (task,))
        return {**result, "fence": fence}


def recover(path, task, note, now=None):
    with connect(path, write=True) as db:
        now = int(time.time()) if now is None else now
        configuration(db)
        result = ledger._transition(db, task, "recover", now, note=note)
        db.execute("DELETE FROM parallel_assignment WHERE task_id=?", (task,))
        return result


def reconcile(path, lease_file, observation, now=None):
    return _reconcile_receipt(path, read_lease(lease_file), observation, now)


def _reconcile_receipt(path, receipt, observation, now=None):
    with connect(path, write=True) as db:
        now = int(time.time()) if now is None else now
        config = configuration(db)
        if config["budget"] is None:
            raise ValueError("This ledger has no strict dispatch budget")
        recorded = dispatch_budget.reconcile(db, receipt, observation, now)
        return {"id": receipt["id"], "fence": receipt["fence"], "recorded": recorded,
                "budget": dispatch_budget.snapshot(db, now, config["budget"])}


def cli():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--db", type=Path, required=True)
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("init").add_argument("plan", type=Path)
    commands.add_parser("status")
    commands.add_parser("limit").add_argument("workers", type=int)
    for action in ("reconcile", "reconcile-codex"):
        reconciliation = commands.add_parser(action)
        reconciliation.add_argument("observation", type=Path)
        reconciliation.add_argument("--lease-file", type=Path, required=True)
    start = commands.add_parser("claim")
    start.add_argument("worker")
    start.add_argument("hypothesis")
    start.add_argument("--seconds", type=int, default=3600)
    start.add_argument("--lease-file", type=Path, required=True)
    for action in ("checkpoint", "done", "fail"):
        command = commands.add_parser(action)
        command.add_argument("reference")
        command.add_argument("--lease-file", type=Path, required=True)
        if action == "checkpoint":
            timing = command.add_mutually_exclusive_group()
            timing.add_argument("--renew-seconds", type=int)
            timing.add_argument("--defer-seconds", type=int)
        elif action == "fail":
            command.add_argument("--failure", choices=ledger.FAILURES, required=True)
    recovery = commands.add_parser("recover")
    recovery.add_argument("task")
    recovery.add_argument("note")
    args = parser.parse_args()
    os.umask(0o077)
    try:
        if args.action == "init":
            initialize(args.db, json.loads(args.plan.read_text(encoding="utf-8")))
            result = status(args.db)
        elif args.action == "status":
            result = status(args.db)
        elif args.action == "claim":
            result = claim(args.db, args.worker, args.hypothesis, args.seconds, args.lease_file)
        elif args.action == "limit":
            result = limit_workers(args.db, args.workers)
        elif args.action == "reconcile":
            observation = dispatch_budget.load_observation(args.observation)
            result = reconcile(args.db, args.lease_file, observation)
        elif args.action == "reconcile-codex":
            receipt = read_lease(args.lease_file)
            observation = codex_usage.observation(codex_usage.load(args.observation), receipt)
            result = _reconcile_receipt(args.db, receipt, observation)
        elif args.action == "recover":
            result = recover(args.db, args.task, args.note)
        else:
            result = settle(
                args.db, args.lease_file, args.action, args.reference,
                failure=getattr(args, "failure", None), renew_seconds=getattr(args, "renew_seconds", None),
                defer_seconds=getattr(args, "defer_seconds", None),
            )
        print(json.dumps(result, ensure_ascii=False, indent=2))
    except (KeyError, TypeError, ValueError, OSError, RecursionError, sqlite3.Error) as error:
        parser.error(str(error))


if __name__ == "__main__":
    cli()
