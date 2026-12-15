"""Independent SQLite reference for authorized UTC admission of pure workflows."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
from pathlib import Path
import re
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

from test_memory_retention_contract import writer
from test_profile_goals_contract import ALPHA, OPERATOR, connect
from test_profile_routines_contract import (
    CATCH_UP_LIMIT, MAX_BATCH, MAX_MS, MAX_REVISION, Schedule, clock, first_at_or_after,
    integer, validate,
)


MAX_OPEN_RUNS = 128

SCHEMA = """
CREATE TABLE workflow_publication (
    workflow TEXT NOT NULL,
    revision INTEGER NOT NULL,
    kinds TEXT NOT NULL,
    graph_valid INTEGER NOT NULL CHECK(graph_valid IN (0,1)),
    revoked_ms INTEGER,
    PRIMARY KEY(workflow,revision)
);
CREATE TABLE workflow_schedule (
    id INTEGER PRIMARY KEY,
    key TEXT NOT NULL UNIQUE,
    workflow TEXT NOT NULL,
    publication INTEGER NOT NULL,
    anchor_ms INTEGER NOT NULL,
    interval_ms INTEGER,
    grace_ms INTEGER NOT NULL,
    misfire TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 9007199254740991),
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    next_ms INTEGER CHECK(enabled OR next_ms IS NULL),
    processed_through_ms INTEGER,
    configured_ms INTEGER NOT NULL,
    FOREIGN KEY(workflow,publication) REFERENCES workflow_publication(workflow,revision)
);
CREATE INDEX due_workflow_schedule ON workflow_schedule(next_ms,key)
    WHERE enabled=1 AND next_ms IS NOT NULL;
CREATE TABLE workflow_schedule_config_event (
    schedule INTEGER NOT NULL REFERENCES workflow_schedule(id),
    revision INTEGER NOT NULL,
    command TEXT NOT NULL CHECK(command IN ('create','enable','pause','replace')),
    actor_ref TEXT NOT NULL,
    recorded_ms INTEGER NOT NULL,
    PRIMARY KEY(schedule,revision)
);
CREATE TABLE workflow_run (
    id INTEGER PRIMARY KEY,
    workflow TEXT NOT NULL,
    publication INTEGER NOT NULL,
    manual_key TEXT,
    input TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('queued','running','done')),
    UNIQUE(workflow,manual_key),
    FOREIGN KEY(workflow,publication) REFERENCES workflow_publication(workflow,revision)
);
CREATE TABLE workflow_run_event (
    run INTEGER PRIMARY KEY REFERENCES workflow_run(id),
    kind TEXT NOT NULL CHECK(kind='queued'),
    recorded_ms INTEGER NOT NULL
);
CREATE TABLE workflow_schedule_admission (
    schedule INTEGER NOT NULL,
    scheduled_ms INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    run INTEGER NOT NULL UNIQUE REFERENCES workflow_run(id),
    PRIMARY KEY(schedule,scheduled_ms),
    FOREIGN KEY(schedule,revision) REFERENCES workflow_schedule_config_event(schedule,revision)
);
CREATE TABLE workflow_schedule_decision (
    schedule INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    first_ms INTEGER NOT NULL,
    through_ms INTEGER NOT NULL,
    considered INTEGER NOT NULL CHECK(considered>=1),
    skipped INTEGER NOT NULL,
    disposition TEXT NOT NULL CHECK(disposition IN ('scheduled','catch_up','skipped','revoked')),
    recorded_ms INTEGER NOT NULL,
    PRIMARY KEY(schedule,first_ms),
    FOREIGN KEY(schedule,revision) REFERENCES workflow_schedule_config_event(schedule,revision),
    CHECK(skipped=considered-(disposition IN ('scheduled','catch_up')))
);
"""


def operator(login, live):
    if login not in live:
        raise PermissionError("unauthenticated")
    if login.role != "operator":
        raise PermissionError("forbidden")


def key_is_valid(key):
    if not isinstance(key, str) or not re.fullmatch(r"[A-Za-z0-9_-]{1,64}", key):
        raise ValueError("invalid_key")


def publication(db, workflow, revision):
    key_is_valid(workflow)
    if not integer(revision, 1, MAX_REVISION):
        raise ValueError("invalid_publication")
    row = db.execute(
        "SELECT * FROM workflow_publication WHERE workflow=? AND revision=?", (workflow, revision)
    ).fetchone()
    if row is None:
        raise ValueError("publication_not_found")
    return row


def check_pin(db, workflow, revision):
    row = publication(db, workflow, revision)
    kinds = json.loads(row["kinds"])
    # The existing graph validator is represented by a fixture verdict.
    if (not row["graph_valid"] or kinds.count("manual") != 1
            or not set(kinds) <= {"manual", "set"}):
        raise ValueError("publication_not_pure")
    if row["revoked_ms"] is not None:
        raise ValueError("publication_revoked")


def revoke_publication(db, workflow, revision, login, live, now):
    with writer(db):
        operator(login, live)
        check_pin(db, workflow, revision)
        db.execute("UPDATE workflow_publication SET revoked_ms=? WHERE workflow=? AND revision=?",
                   (clock(now), workflow, revision))


def schedule_values(schedule):
    validate(schedule)
    return schedule.anchor_ms, schedule.interval_ms, schedule.grace_ms, schedule.misfire


def create_schedule(db, key, workflow, revision, schedule, login, live, now):
    with writer(db):
        operator(login, live)
        key_is_valid(key)
        check_pin(db, workflow, revision)
        now = clock(now)
        cursor = db.execute("""
            INSERT INTO workflow_schedule
              (key,workflow,publication,anchor_ms,interval_ms,grace_ms,misfire,revision,enabled,configured_ms)
            VALUES(?,?,?,?,?,?,?,1,0,?) ON CONFLICT(key) DO NOTHING
        """, (key, workflow, revision, *schedule_values(schedule), now))
        if cursor.rowcount != 1:
            raise ValueError("schedule_key_conflict")
        db.execute("INSERT INTO workflow_schedule_config_event VALUES(?,1,'create',?,?)",
                   (cursor.lastrowid, login.actor_ref, now))


def schedule_row(db, key):
    key_is_valid(key)
    row = db.execute("SELECT * FROM workflow_schedule WHERE key=?", (key,)).fetchone()
    if row is None:
        raise ValueError("schedule_not_found")
    return row


def configure(db, key, command, expected, login, live, now, *, replacement=None):
    with writer(db):
        operator(login, live)
        if (command not in ("enable", "pause", "replace")
                or not integer(expected, 1, MAX_REVISION)
                or ((command == "replace") != (replacement is not None))):
            raise ValueError("invalid_schedule_command")
        row = schedule_row(db, key)
        if row["revision"] != expected or expected == MAX_REVISION:
            raise ValueError("schedule_revision_conflict")
        if bool(row["enabled"]) != (command == "pause"):
            raise ValueError("invalid_schedule_transition")
        now = max(clock(now), row["configured_ms"])
        workflow, pin = row["workflow"], row["publication"]
        schedule = Schedule(row["anchor_ms"], row["interval_ms"], row["grace_ms"], row["misfire"])
        if replacement is not None:
            workflow, pin, schedule = replacement
        if command != "pause":
            check_pin(db, workflow, pin)
        last = row["processed_through_ms"]
        bound = max(now, last + 1) if last is not None else now
        enabled = command == "enable"
        next_ms = first_at_or_after(schedule, bound) if enabled else None
        db.execute("""
            UPDATE workflow_schedule SET workflow=?,publication=?,anchor_ms=?,interval_ms=?,grace_ms=?,
                misfire=?,enabled=?,next_ms=?,revision=revision+1,configured_ms=? WHERE id=? AND revision=?
        """, (workflow, pin, *schedule_values(schedule), enabled, next_ms, now, row["id"], expected))
        db.execute("INSERT INTO workflow_schedule_config_event VALUES(?,?,?,?,?)",
                   (row["id"], expected + 1, command, login.actor_ref, now))
        return expected + 1


def admit(db, row, scheduled_ms, now):
    payload = {"trigger": {"kind": "schedule", "schedule_key": row["key"], "scheduled_ms": scheduled_ms}}
    run = db.execute("""
        INSERT INTO workflow_run(workflow,publication,manual_key,input,created_ms,state)
        VALUES(?,?,NULL,?,?,'queued')
    """, (row["workflow"], row["publication"], json.dumps(payload), now)).lastrowid
    db.execute("INSERT INTO workflow_run_event VALUES(?,'queued',?)", (run, now))
    db.execute("INSERT INTO workflow_schedule_admission VALUES(?,?,?,?)",
               (row["id"], scheduled_ms, row["revision"], run))


def process_due(db, row, now, open_runs):
    first, interval = row["next_ms"], row["interval_ms"]
    count = 1 + (now - first) // interval if interval is not None else 1
    last = first + (count - 1) * interval if interval is not None else first
    lateness = now - last
    if row["revoked_ms"] is not None:
        disposition = "revoked"
    elif lateness <= row["grace_ms"]:
        disposition = "scheduled"
    elif row["misfire"] == "coalesce_latest" and lateness <= CATCH_UP_LIMIT:
        disposition = "catch_up"
    else:
        disposition = "skipped"
    admitted = disposition in ("scheduled", "catch_up")
    if admitted and open_runs >= MAX_OPEN_RUNS:
        return "capacity"
    if admitted:
        check_pin(db, row["workflow"], row["publication"])
        admit(db, row, last, now)
    following = None
    if disposition != "revoked" and interval is not None and last + interval <= MAX_MS:
        following = last + interval
    db.execute("UPDATE workflow_schedule SET next_ms=?,processed_through_ms=? WHERE id=?",
               (following, last, row["id"]))
    db.execute("INSERT INTO workflow_schedule_decision VALUES(?,?,?,?,?,?,?,?)",
               (row["id"], row["revision"], first, last, count, count - int(admitted), disposition, now))
    return disposition


def plan_workflows(db, scheduler_enabled, now, limit=MAX_BATCH):
    if scheduler_enabled is not True:
        raise PermissionError("scheduler_disabled")
    if not integer(limit, 1, MAX_BATCH):
        raise ValueError("invalid_limit")
    with writer(db):
        now = clock(now)
        due = db.execute("""
            SELECT s.*,p.revoked_ms FROM workflow_schedule s
            JOIN workflow_publication p ON p.workflow=s.workflow AND p.revision=s.publication
            WHERE s.enabled=1 AND s.next_ms IS NOT NULL AND s.next_ms<=?
            ORDER BY s.next_ms,s.key LIMIT ?
        """, (now, limit)).fetchall()
        open_runs = db.execute("SELECT COUNT(*) FROM workflow_run WHERE state IN ('queued','running')").fetchone()[0]
        results = {}
        for row in due:
            outcome = process_due(db, row, now, open_runs)
            results[row["key"]] = outcome
            open_runs += int(outcome in ("scheduled", "catch_up"))
        return results


def managed_snapshot(db, target, now):
    db.backup(target)
    with writer(target):
        target.execute("""
            UPDATE workflow_schedule SET enabled=0,next_ms=NULL,configured_ms=MAX(configured_ms,?)
            WHERE enabled=1
        """, (clock(now),))


class WorkflowScheduleContractTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name) / "local.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA)
        self.live = {ALPHA, OPERATOR}
        self.publish(1)

    def publish(self, revision, kinds=("manual", "set"), valid=True, workflow="sample"):
        with self.db:
            self.db.execute(
                "INSERT INTO workflow_publication VALUES(?,?,?,?,NULL)",
                (workflow, revision, json.dumps(kinds), valid),
            )

    def schedule(self, key="daily", *, pin=1, schedule=Schedule(120_000, 60_000, 1_000)):
        create_schedule(self.db, key, "sample", pin, schedule, OPERATOR, self.live, 90_000)

    def command(self, action, expected, now=100_000, key="daily", **fields):
        return configure(self.db, key, action, expected, OPERATOR, self.live, now, **fields)

    def enable(self, key="daily"):
        self.command("enable", 1, key=key)

    def tick(self, now, limit=MAX_BATCH):
        return plan_workflows(self.db, True, now, limit)

    def admitted(self, key="daily"):
        return [dict(row) for row in self.db.execute("""
            SELECT a.scheduled_ms,a.revision,r.publication,r.input,r.id FROM workflow_schedule_admission a
            JOIN workflow_schedule s ON s.id=a.schedule JOIN workflow_run r ON r.id=a.run
            WHERE s.key=? ORDER BY a.scheduled_ms
        """, (key,))]

    def test_requires_live_operator_verified_pure_revision_and_server_opt_in(self):
        for actor, live, error in ((ALPHA, self.live, "forbidden"), (OPERATOR, {ALPHA}, "unauthenticated"),
                                   (None, self.live, "unauthenticated")):
            with self.subTest(actor=actor), self.assertRaisesRegex(PermissionError, error):
                create_schedule(self.db, "daily", "sample", 1, Schedule(120_000), actor, live, 90_000)
        self.publish(2, kinds=("manual", "mcp_pure"))
        self.publish(3, valid=False)
        for pin in (2, 3):
            with self.assertRaisesRegex(ValueError, "publication_not_pure"):
                self.schedule(pin=pin)
        self.schedule()
        self.enable()
        with self.assertRaisesRegex(PermissionError, "scheduler_disabled"):
            plan_workflows(self.db, False, 120_000)
        self.assertEqual(self.admitted(), [])
        self.assertEqual(self.tick(120_000), {"daily": "scheduled"})

    def test_publication_is_pinned_and_replacement_is_reviewed_while_paused(self):
        self.schedule()
        self.publish(2)
        self.enable()
        with self.assertRaisesRegex(ValueError, "invalid_schedule_transition"):
            self.command("replace", 2, replacement=("sample", 2, Schedule(120_000, 60_000)))
        self.tick(120_000)
        self.assertEqual(self.admitted()[0]["publication"], 1)
        self.command("pause", 2, now=130_000)
        self.command("replace", 3, now=130_001, replacement=("sample", 2, Schedule(120_000, 60_000)))
        self.command("enable", 4, now=130_002)
        self.tick(180_000)
        self.assertEqual([(run["publication"], run["revision"]) for run in self.admitted()], [(1, 2), (2, 5)])

    def test_paused_intervals_and_regressed_clock_do_not_reissue_runs(self):
        self.schedule()
        self.enable()
        self.tick(120_000)
        with self.assertRaisesRegex(ValueError, "schedule_revision_conflict"):
            self.command("pause", 1, now=125_000)
        self.command("pause", 2, now=125_000)
        self.assertEqual(self.tick(420_000), {})
        self.command("enable", 3, now=420_001)
        self.assertEqual(schedule_row(self.db, "daily")["next_ms"], 480_000)
        self.assertEqual(self.tick(120_000), {})
        self.tick(480_000)
        self.assertEqual([run["scheduled_ms"] for run in self.admitted()], [120_000, 480_000])

    def test_revocation_closes_future_admission_without_rewriting_already_queued_runs(self):
        self.schedule()
        self.enable()
        self.tick(120_000)
        revoke_publication(self.db, "sample", 1, OPERATOR, self.live, 120_001)
        self.assertEqual(self.tick(180_000), {"daily": "revoked"})
        self.assertIsNone(schedule_row(self.db, "daily")["next_ms"])
        self.assertEqual(len(self.admitted()), 1)
        self.assertEqual(self.db.execute("SELECT state FROM workflow_run").fetchone()[0], "queued")
        self.command("pause", 2, now=180_010)
        with self.assertRaisesRegex(ValueError, "publication_revoked"):
            self.command("enable", 3, now=180_011)

    def test_concurrent_ticks_and_restart_admit_a_slot_once(self):
        self.schedule()
        self.enable()
        gate = Barrier(2, timeout=5)

        def attempt():
            with closing(connect(self.path)) as db:
                gate.wait()
                return plan_workflows(db, True, 120_000)

        with ThreadPoolExecutor(max_workers=2) as pool:
            first, second = pool.submit(attempt), pool.submit(attempt)
            outcomes = [first.result(timeout=10), second.result(timeout=10)]
        self.assertCountEqual(outcomes, [{}, {"daily": "scheduled"}])
        with closing(connect(self.path)) as reopened:
            self.assertEqual(plan_workflows(reopened, True, 120_000), {})
            self.assertEqual(reopened.execute("SELECT COUNT(*) FROM workflow_run_event").fetchone()[0], 1)
        self.assertEqual(len(self.admitted()), 1)

    def test_queue_event_failure_rolls_back_cursor_provenance_and_whole_batch(self):
        for key in ("a", "b"):
            self.schedule(key)
            self.enable(key)
        self.db.execute("""
            CREATE TRIGGER fail_event BEFORE INSERT ON workflow_run_event
            WHEN (SELECT input FROM workflow_run WHERE id=NEW.run) LIKE '%"schedule_key": "b"%'
            BEGIN SELECT RAISE(ABORT,'fixture'); END;
        """)
        with self.assertRaisesRegex(sqlite3.IntegrityError, "fixture"):
            self.tick(120_000)
        for table in ("workflow_run", "workflow_run_event", "workflow_schedule_admission", "workflow_schedule_decision"):
            self.assertEqual(self.db.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0], 0)
        for key in ("a", "b"):
            self.assertEqual(schedule_row(self.db, key)["next_ms"], 120_000)
        self.db.execute("DROP TRIGGER fail_event")
        self.assertEqual(self.tick(120_000), {"a": "scheduled", "b": "scheduled"})

    def test_large_late_window_coalesces_only_under_the_declared_policy(self):
        self.schedule("skip")
        self.schedule("coalesce", schedule=Schedule(120_000, 60_000, 1_000, "coalesce_latest"))
        for key in ("skip", "coalesce"):
            self.enable(key)
        last = 120_000 + 60_000 * 100_000
        self.assertEqual(self.tick(last + 1_001), {"coalesce": "catch_up", "skip": "skipped"})
        self.assertEqual(self.admitted("skip"), [])
        self.assertEqual(self.admitted("coalesce")[0]["scheduled_ms"], last)
        self.assertCountEqual([tuple(row) for row in self.db.execute(
            "SELECT considered,skipped FROM workflow_schedule_decision"
        )], [(100_001, 100_000), (100_001, 100_001)])

    def test_full_queue_preserves_cursor_then_admits_or_ages_using_current_clock(self):
        self.schedule("retry")
        self.schedule("age")
        self.enable("retry")
        self.enable("age")
        with self.db:
            self.db.executemany("""
                INSERT INTO workflow_run(workflow,publication,manual_key,input,created_ms,state)
                VALUES('sample',1,?,'{}',100,'queued')
            """, ((f"fixture-{idx}",) for idx in range(MAX_OPEN_RUNS)))
        self.assertEqual(self.tick(120_000), {"age": "capacity", "retry": "capacity"})
        self.assertEqual(schedule_row(self.db, "age")["next_ms"], 120_000)
        self.assertEqual(self.db.execute("SELECT COUNT(*) FROM workflow_schedule_decision").fetchone()[0], 0)
        with self.db:
            self.db.execute("UPDATE workflow_run SET state='done' WHERE id=1")
        self.assertEqual(self.tick(120_200), {"age": "scheduled", "retry": "capacity"})
        self.assertEqual(len(self.admitted("age")), 1)
        self.assertEqual(self.tick(121_001), {"retry": "skipped"})
        self.assertEqual(self.admitted("retry"), [])
        self.assertEqual(schedule_row(self.db, "retry")["next_ms"], 180_000)

    def test_local_provenance_does_not_reuse_a_manual_idempotency_key(self):
        self.schedule()
        self.enable()
        with self.db:
            self.db.execute("""
                INSERT INTO workflow_run(workflow,publication,manual_key,input,created_ms,state)
                VALUES('sample',1,'schedule_daily_120000','{"client":"manual"}',120000,'queued')
            """)
        self.tick(120_000)
        scheduled, = self.admitted()
        self.assertEqual(json.loads(scheduled["input"]), {
            "trigger": {"kind": "schedule", "schedule_key": "daily", "scheduled_ms": 120_000}
        })
        self.assertNotEqual(scheduled["id"], 1)
        self.assertIsNone(self.db.execute("SELECT manual_key FROM workflow_run WHERE id=?",
                                         (scheduled["id"],)).fetchone()[0])

    def test_bound_order_and_single_occurrence_are_explicit(self):
        for idx in range(MAX_BATCH + 1):
            key = f"k{idx:02}"
            self.schedule(key, schedule=Schedule(120_000))
            self.enable(key)
        with self.assertRaisesRegex(ValueError, "invalid_limit"):
            self.tick(120_000, MAX_BATCH + 1)
        self.assertEqual(list(self.tick(120_000)), [f"k{i:02}" for i in range(MAX_BATCH)])
        self.assertEqual(self.tick(120_000), {"k32": "scheduled"})
        self.assertEqual(self.tick(MAX_MS), {})

    def test_managed_snapshot_preserves_history_but_requires_resume(self):
        self.schedule()
        self.enable()
        self.tick(120_000)
        with closing(connect(self.path.parent / "backup.sqlite")) as restored:
            managed_snapshot(self.db, restored, 180_050)
            self.assertEqual(plan_workflows(restored, True, 300_000), {})
            saved = schedule_row(restored, "daily")
            self.assertEqual((saved["revision"], saved["enabled"], saved["processed_through_ms"]), (2, 0, 120_000))
            self.assertEqual(restored.execute("SELECT COUNT(*) FROM workflow_schedule_admission").fetchone()[0], 1)
            configure(restored, "daily", "enable", 2, OPERATOR, self.live, 180_051)
            self.assertEqual(plan_workflows(restored, True, 240_000), {"daily": "scheduled"})
            self.assertEqual(restored.execute("SELECT COUNT(*) FROM workflow_schedule_admission").fetchone()[0], 2)
        self.assertEqual(schedule_row(self.db, "daily")["next_ms"], 180_000)
