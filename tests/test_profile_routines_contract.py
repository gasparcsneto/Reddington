"""SQLite reference for profile-owned clocks and durable occurrence planning."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from dataclasses import dataclass
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

from test_memory_retention_contract import writer
from test_profile_goals_contract import ALPHA, ALPHA_RENEWED, BETA, OPERATOR, bounded_text, check_scope, connect


MAX_MS = 253_402_300_799_999
MAX_REVISION = (1 << 53) - 1
MIN_PERIOD = 60_000
MAX_PERIOD = 365 * 24 * 60 * 60_000
CATCH_UP_LIMIT = 24 * 60 * 60_000
MAX_BATCH = 32
PROFILES = frozenset({"alpha"})
POLICIES = {"skip", "coalesce_latest"}

SCHEMA = """
CREATE TABLE routine (
    id INTEGER PRIMARY KEY,
    profile TEXT NOT NULL,
    key TEXT NOT NULL,
    title TEXT NOT NULL,
    anchor_ms INTEGER NOT NULL,
    interval_ms INTEGER,
    grace_ms INTEGER NOT NULL,
    misfire TEXT NOT NULL CHECK(misfire IN ('skip','coalesce_latest')),
    revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision BETWEEN 1 AND 9007199254740991),
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    next_ms INTEGER CHECK(enabled OR next_ms IS NULL),
    processed_through_ms INTEGER,
    configured_ms INTEGER NOT NULL,
    UNIQUE(profile,key)
);
CREATE INDEX due_routine ON routine(profile,next_ms,key) WHERE enabled=1 AND next_ms IS NOT NULL;
CREATE TABLE routine_config_event (
    routine INTEGER NOT NULL REFERENCES routine(id),
    revision INTEGER NOT NULL,
    command TEXT NOT NULL CHECK(command IN ('create','replace','enable','pause')),
    actor_ref TEXT NOT NULL,
    recorded_ms INTEGER NOT NULL,
    PRIMARY KEY(routine,revision)
);
CREATE TABLE routine_decision (
    routine INTEGER NOT NULL REFERENCES routine(id),
    revision INTEGER NOT NULL,
    first_ms INTEGER NOT NULL,
    through_ms INTEGER NOT NULL,
    considered INTEGER NOT NULL,
    skipped INTEGER NOT NULL,
    disposition TEXT NOT NULL CHECK(disposition IN ('scheduled','catch_up','skipped')),
    recorded_ms INTEGER NOT NULL,
    PRIMARY KEY(routine,revision,first_ms)
);
CREATE TABLE routine_occurrence (
    routine INTEGER NOT NULL REFERENCES routine(id),
    scheduled_ms INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('scheduled','catch_up')),
    recorded_ms INTEGER NOT NULL,
    PRIMARY KEY(routine,scheduled_ms)
);
"""


@dataclass(frozen=True)
class Schedule:
    anchor_ms: int
    interval_ms: int | None = None
    grace_ms: int = MIN_PERIOD
    misfire: str = "skip"


COMMAND_FIELDS = {"replace": {"title", "schedule"}, "enable": set(), "pause": set()}


def integer(value, minimum, maximum):
    return type(value) is int and minimum <= value <= maximum


def clock(value):
    if not integer(value, 0, MAX_MS):
        raise ValueError("invalid_clock")
    return value


def validate(schedule):
    if (not isinstance(schedule, Schedule) or not integer(schedule.anchor_ms, 0, MAX_MS)
            or not integer(schedule.grace_ms, 0, MIN_PERIOD)
            or not isinstance(schedule.misfire, str) or schedule.misfire not in POLICIES
            or (schedule.interval_ms is not None
                and not integer(schedule.interval_ms, MIN_PERIOD, MAX_PERIOD))):
        raise ValueError("invalid_schedule")


def first_at_or_after(schedule, lower):
    if schedule.anchor_ms >= lower:
        return schedule.anchor_ms
    if schedule.interval_ms is None:
        return None
    steps = (lower - schedule.anchor_ms + schedule.interval_ms - 1) // schedule.interval_ms
    candidate = schedule.anchor_ms + steps * schedule.interval_ms
    return candidate if candidate <= MAX_MS else None


def definition(title, schedule):
    bounded_text(title, 160)
    validate(schedule)
    return title, schedule.anchor_ms, schedule.interval_ms, schedule.grace_ms, schedule.misfire


def find(db, profile, key):
    row = db.execute("SELECT * FROM routine WHERE profile=? AND key=?", (profile, key)).fetchone()
    if row is None:
        raise ValueError("routine_not_found")
    return row


def create(db, profile, key, login, live, title, schedule, now):
    with writer(db):
        check_scope(profile, key, login, live)
        now = clock(now)
        inserted = db.execute("""
            INSERT INTO routine(profile,key,title,anchor_ms,interval_ms,grace_ms,misfire,
                                enabled,revision,configured_ms)
            VALUES(?,?,?,?,?,?,?,0,1,?) ON CONFLICT(profile,key) DO NOTHING
        """, (profile, key, *definition(title, schedule), now))
        if inserted.rowcount != 1:
            raise ValueError("key_conflict")
        db.execute("INSERT INTO routine_config_event VALUES(?,1,'create',?,?)",
                   (inserted.lastrowid, login.actor_ref, now))


def configure(db, profile, key, login, live, command, expected, now, **fields):
    with writer(db):
        check_scope(profile, key, login, live)
        if (not isinstance(command, str) or command not in COMMAND_FIELDS
                or fields.keys() != COMMAND_FIELDS[command]
                or not integer(expected, 1, MAX_REVISION)):
            raise ValueError("invalid_command")
        row = find(db, profile, key)
        if row["revision"] != expected:
            raise ValueError("revision_conflict")
        if expected == MAX_REVISION:
            raise ValueError("revision_exhausted")
        if bool(row["enabled"]) != (command == "pause"):
            raise ValueError("invalid_transition")
        now = max(clock(now), row["configured_ms"])
        schedule = Schedule(row["anchor_ms"], row["interval_ms"], row["grace_ms"], row["misfire"])
        title = row["title"]
        if command == "replace":
            title, schedule = fields["title"], fields["schedule"]
        previous = row["processed_through_ms"]
        lower = max(now, previous + 1) if previous is not None else now
        enabled = command == "enable"
        next_ms = first_at_or_after(schedule, lower) if enabled else None
        updated = db.execute("""
            UPDATE routine SET title=?,anchor_ms=?,interval_ms=?,grace_ms=?,misfire=?,
                               revision=revision+1,configured_ms=?,enabled=?,next_ms=?
            WHERE id=? AND revision=?
        """, (*definition(title, schedule), now, enabled, next_ms, row["id"], expected))
        if updated.rowcount != 1:
            raise ValueError("revision_conflict")
        db.execute("INSERT INTO routine_config_event VALUES(?,?,?,?,?)",
                   (row["id"], expected + 1, command, login.actor_ref, now))
        return expected + 1


def consider(db, row, now):
    first, interval = row["next_ms"], row["interval_ms"]
    considered = 1 + (now - first) // interval if interval is not None else 1
    last = first + (considered - 1) * interval if interval is not None else first
    lateness = now - last
    if lateness <= row["grace_ms"]:
        disposition = "scheduled"
    elif row["misfire"] == "coalesce_latest" and lateness <= CATCH_UP_LIMIT:
        disposition = "catch_up"
    else:
        disposition = "skipped"
    skipped = considered
    if disposition != "skipped":
        db.execute("INSERT INTO routine_occurrence VALUES(?,?,?,?,?)",
                   (row["id"], last, row["revision"], disposition, now))
        skipped -= 1
    following = last + interval if interval is not None and last + interval <= MAX_MS else None
    db.execute("UPDATE routine SET next_ms=?,processed_through_ms=? WHERE id=?",
               (following, last, row["id"]))
    db.execute("INSERT INTO routine_decision VALUES(?,?,?,?,?,?,?,?)",
               (row["id"], row["revision"], first, last, considered, skipped, disposition, now))


def plan_due(db, profile, permitted, now, limit=MAX_BATCH):
    """Private scanner. Configured profile authority allows recording occurrences."""
    if profile not in permitted:
        raise PermissionError("planning_forbidden")
    if not integer(limit, 1, MAX_BATCH):
        raise ValueError("invalid_limit")
    with writer(db):
        now = clock(now)
        due = db.execute("""
            SELECT * FROM routine WHERE profile=? AND enabled=1 AND next_ms IS NOT NULL AND next_ms<=?
            ORDER BY next_ms,key LIMIT ?
        """, (profile, now, limit)).fetchall()
        for row in due:
            consider(db, row, now)
        return [row["key"] for row in due]


def snapshot(db, profile, key, login, live):
    db.execute("BEGIN")
    with db:
        check_scope(profile, key, login, live)
        row = find(db, profile, key)
        receipts = db.execute("""
            SELECT scheduled_ms,revision,kind,recorded_ms FROM routine_occurrence
            WHERE routine=? ORDER BY scheduled_ms
        """, (row["id"],)).fetchall()
        history = db.execute("""
            SELECT revision,first_ms,through_ms,considered,skipped,disposition,recorded_ms
            FROM routine_decision WHERE routine=? ORDER BY first_ms
        """, (row["id"],)).fetchall()
        return dict(row), [dict(receipt) for receipt in receipts], [dict(decision) for decision in history]


class ProfileRoutinesContractTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "routines.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA)
        self.live = {ALPHA, BETA, OPERATOR}

    def create(self, key="routine", schedule=Schedule(120_000, MIN_PERIOD), now=90_000):
        create(self.db, "alpha", key, ALPHA, self.live, "Private routine", schedule, now)

    def command(self, command, revision, *, key="routine", now=100_000, **fields):
        return configure(self.db, "alpha", key, ALPHA, self.live, command, revision, now, **fields)

    def read(self, key="routine"):
        return snapshot(self.db, "alpha", key, ALPHA, self.live)

    def plan(self, now, limit=MAX_BATCH):
        return plan_due(self.db, "alpha", PROFILES, now, limit)

    def test_configured_profile_scope_and_revisioned_pause_and_replace(self):
        self.create()
        create(self.db, "beta", "routine", BETA, self.live, "Beta routine", Schedule(120_000), 90_000)
        for caller in (BETA, OPERATOR):
            with self.subTest(caller=caller), self.assertRaisesRegex(PermissionError, "forbidden"):
                snapshot(self.db, "alpha", "routine", caller, self.live)
        self.assertEqual(self.plan(119_999), [])
        self.command("enable", 1)
        with self.assertRaisesRegex(ValueError, "revision_conflict"):
            self.command("pause", 1)
        with self.assertRaisesRegex(ValueError, "invalid_transition"):
            self.command("replace", 2, title="Alternate", schedule=Schedule(200_000))
        with self.assertRaisesRegex(PermissionError, "planning_forbidden"):
            plan_due(self.db, "beta", PROFILES, 120_000)
        self.live.remove(ALPHA)
        self.live.add(ALPHA_RENEWED)
        with self.assertRaisesRegex(PermissionError, "unauthenticated"):
            self.read()
        self.assertEqual(self.plan(120_000), ["routine"])
        row, receipts, _ = snapshot(self.db, "alpha", "routine", ALPHA_RENEWED, self.live)
        self.assertEqual((receipts[0]["scheduled_ms"], row["revision"], row["next_ms"]), (120_000, 2, 180_000))
        self.assertIsNone(snapshot(self.db, "beta", "routine", BETA, self.live)[0]["next_ms"])

    def test_interval_anchor_preserves_phase_without_drift(self):
        self.create(now=90_111)
        self.command("enable", 1, now=130_500)
        self.assertEqual(self.read()[0]["next_ms"], 180_000)
        self.assertEqual(self.plan(179_999), [])
        self.assertEqual(self.plan(181_035), ["routine"])
        self.assertEqual(self.read()[0]["next_ms"], 240_000)
        self.plan(240_001)
        row, receipts, _ = self.read()
        self.assertEqual([receipt["scheduled_ms"] for receipt in receipts], [180_000, 240_000])
        self.assertEqual(row["next_ms"], 300_000)

    def test_missed_policy_compacts_many_occurrences_in_one_decision(self):
        for key, policy in (("skip", "skip"), ("coalesce", "coalesce_latest")):
            self.create(key, Schedule(120_000, MIN_PERIOD, 1000, policy))
            self.command("enable", 1, key=key)
        last = 120_000 + MIN_PERIOD * 100_000
        self.plan(last + 1001)
        skip, skipped_receipts, skipped_history = self.read("skip")
        coalesce, receipts, history = self.read("coalesce")
        self.assertEqual(skipped_receipts, [])
        self.assertEqual(skipped_history[0]["considered"], 100_001)
        self.assertEqual(skipped_history[0]["skipped"], 100_001)
        self.assertEqual((receipts[0]["kind"], receipts[0]["scheduled_ms"]), ("catch_up", last))
        self.assertEqual(history[0]["skipped"], 100_000)
        self.assertEqual(skip["next_ms"], last + MIN_PERIOD)
        self.assertEqual(coalesce["next_ms"], last + MIN_PERIOD)
        self.assertEqual(self.plan(last + 1001), [])

    def test_grace_and_catch_up_boundaries_for_one_shot_schedules(self):
        for key, grace, due, now, expected in (
            ("grace", 100, 120_000, 120_100, "scheduled"),
            ("cap", 100, 120_001, 120_001 + CATCH_UP_LIMIT, "catch_up"),
            ("older", 100, 120_002, 120_002 + CATCH_UP_LIMIT + 1, "skipped"),
        ):
            with self.subTest(key=key):
                self.create(key, Schedule(due, None, grace, "coalesce_latest"))
                self.command("enable", 1, key=key)
                self.assertEqual(self.plan(now), [key])
                row, receipts, history = self.read(key)
                self.assertEqual(history[0]["disposition"], expected)
                self.assertEqual(len(receipts), int(expected != "skipped"))
                self.assertIsNone(row["next_ms"])
                self.assertEqual(self.plan(now), [])

    def test_pause_replace_and_clock_regression_do_not_reissue_slots(self):
        self.create()
        self.command("enable", 1)
        self.plan(120_000)
        self.command("pause", 2, now=120_010)
        self.assertEqual(self.plan(600_000), [])
        self.command("replace", 3, title="Edited", schedule=Schedule(120_000, MIN_PERIOD), now=119_000)
        self.command("enable", 4, now=120_000)
        self.assertEqual(self.read()[0]["next_ms"], 180_000)
        self.assertEqual(self.plan(118_000), [])
        self.plan(180_000)
        self.command("pause", 5, now=180_000)
        self.command("enable", 6, now=418_000)
        row, receipts, history = self.read()
        self.assertEqual(row["next_ms"], 420_000)
        self.assertEqual([receipt["scheduled_ms"] for receipt in receipts], [120_000, 180_000])
        self.assertEqual([decision["revision"] for decision in history], [2, 5])

    def test_two_scanners_and_restart_deduplicate_occurrence_and_decision(self):
        self.create()
        self.command("enable", 1)
        gate = Barrier(2, timeout=5)

        def attempt():
            with closing(connect(self.path)) as db:
                gate.wait()
                return plan_due(db, "alpha", PROFILES, 120_000)

        with ThreadPoolExecutor(max_workers=2) as pool:
            first, second = pool.submit(attempt), pool.submit(attempt)
            results = [first.result(timeout=10), second.result(timeout=10)]
        self.assertEqual(results.count(["routine"]), 1)
        self.assertEqual(results.count([]), 1)
        self.db.close()
        with closing(connect(self.path)) as reopened:
            self.assertEqual(plan_due(reopened, "alpha", PROFILES, 120_000), [])
            self.assertEqual(plan_due(reopened, "alpha", PROFILES, 180_000), ["routine"])
            state, receipts, decisions = snapshot(reopened, "alpha", "routine", ALPHA, self.live)
        self.assertEqual([item["scheduled_ms"] for item in receipts], [120_000, 180_000])
        self.assertEqual(len(decisions), 2)
        self.assertEqual(state["next_ms"], 240_000)

    def test_audit_failure_rolls_back_the_batch_receipts_and_cursors(self):
        for key in ("a", "b"):
            self.create(key)
            self.command("enable", 1, key=key)
        self.db.execute("""
            CREATE TRIGGER fail_audit BEFORE INSERT ON routine_decision
            WHEN (SELECT key FROM routine WHERE id=NEW.routine)='b'
            BEGIN SELECT RAISE(ABORT,'fixture'); END;
        """)
        with self.assertRaisesRegex(sqlite3.IntegrityError, "fixture"):
            self.plan(120_000)
        self.db.close()
        with closing(connect(self.path)) as reopened:
            for key in ("a", "b"):
                row, receipts, decisions = snapshot(reopened, "alpha", key, ALPHA, self.live)
                self.assertEqual((row["next_ms"], receipts, decisions), (120_000, [], []))
            reopened.execute("DROP TRIGGER fail_audit")
            self.assertEqual(plan_due(reopened, "alpha", PROFILES, 120_000), ["a", "b"])

    def test_batch_is_bounded_and_orders_equal_slots_by_key(self):
        for index in range(MAX_BATCH + 1):
            key = f"r{index:02}"
            self.create(key)
            self.command("enable", 1, key=key)
        with self.assertRaisesRegex(ValueError, "invalid_limit"):
            self.plan(120_000, MAX_BATCH + 1)
        first = self.plan(120_000)
        self.assertEqual(first, [f"r{index:02}" for index in range(MAX_BATCH)])
        self.assertEqual(self.plan(120_000), ["r32"])
        self.assertEqual(self.plan(120_000), [])

    def test_rejects_malformed_schedule_and_never_wraps_last_timestamp(self):
        for invalid in (Schedule(-1), Schedule(120_000, True), Schedule(120_000, MIN_PERIOD - 1),
                        Schedule(120_000, grace_ms=MIN_PERIOD + 1), Schedule(MAX_MS + 1),
                        Schedule(120_000, misfire="future"), Schedule(120_000, misfire=[])):
            with self.subTest(invalid=invalid), self.assertRaisesRegex(ValueError, "invalid_schedule"):
                self.create(schedule=invalid)
        self.create(schedule=Schedule(MAX_MS, MIN_PERIOD), now=MAX_MS)
        self.command("enable", 1, now=MAX_MS)
        self.assertEqual(self.plan(MAX_MS), ["routine"])
        row, receipts, _ = self.read()
        self.assertEqual(receipts[0]["scheduled_ms"], MAX_MS)
        self.assertIsNone(row["next_ms"])
        with self.assertRaisesRegex(ValueError, "invalid_clock"):
            self.plan(MAX_MS + 1)

    def test_past_one_shot_enable_and_fixed_fields_in_receipts(self):
        self.create("past", Schedule(90_000))
        self.command("enable", 1, key="past", now=90_001)
        self.assertIsNone(self.read("past")[0]["next_ms"])
        self.create("exact", Schedule(120_000))
        self.command("enable", 1, key="exact", now=120_000)
        self.assertEqual(self.plan(120_000), ["exact"])
        _, receipts, decisions = self.read("exact")
        self.assertEqual(set(receipts[0]), {"scheduled_ms", "revision", "kind", "recorded_ms"})
        self.assertEqual(set(decisions[0]), {"revision", "first_ms", "through_ms", "considered", "skipped",
                                           "disposition", "recorded_ms"})
        self.assertNotIn("Private routine", repr((receipts, decisions)))
