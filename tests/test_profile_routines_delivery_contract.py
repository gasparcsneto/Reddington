"""Reference for conditional, same-profile routine delivery in a single SQLite database."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

from test_memory_retention_contract import writer
from test_profile_goals_contract import ALPHA, ALPHA_RENEWED, BETA, OPERATOR, check_scope, connect
from test_profile_routines_contract import (
    MAX_BATCH, MAX_REVISION, PROFILES, SCHEMA as ROUTINES, Schedule, clock, configure, create,
    find, integer, plan_due,
)


SCHEMA = """
CREATE UNIQUE INDEX routine_delivery_scope ON routine(profile,id);
CREATE TABLE routine_delivery_grant (
    routine INTEGER NOT NULL REFERENCES routine(id),
    generation INTEGER NOT NULL CHECK(generation BETWEEN 1 AND 9007199254740991),
    destination TEXT NOT NULL CHECK(destination='profile_inbox'),
    policy TEXT NOT NULL CHECK(policy IN ('on_time','all_occurrences')),
    authorized_by TEXT NOT NULL,
    authorized_ms INTEGER NOT NULL,
    revoked_by TEXT,
    revoked_ms INTEGER,
    PRIMARY KEY(routine,generation),
    CHECK((revoked_by IS NULL) = (revoked_ms IS NULL))
);
CREATE UNIQUE INDEX routine_one_live_grant
    ON routine_delivery_grant(routine) WHERE revoked_ms IS NULL;
CREATE TABLE routine_delivery_ticket (
    profile TEXT NOT NULL,
    routine INTEGER NOT NULL,
    scheduled_ms INTEGER NOT NULL,
    generation INTEGER,
    state TEXT NOT NULL CHECK(state IN ('pending','silent','delivered','revoked','schedule_changed')),
    decided_ms INTEGER,
    PRIMARY KEY(routine,scheduled_ms),
    FOREIGN KEY(profile,routine) REFERENCES routine(profile,id),
    FOREIGN KEY(routine,scheduled_ms) REFERENCES routine_occurrence(routine,scheduled_ms),
    FOREIGN KEY(routine,generation) REFERENCES routine_delivery_grant(routine,generation),
    CHECK((state='silent') = (generation IS NULL)),
    CHECK((state='pending') = (decided_ms IS NULL))
);
CREATE INDEX routine_pending_deliveries
    ON routine_delivery_ticket(profile,scheduled_ms,routine) WHERE state='pending';
CREATE TABLE profile_routine_inbox (
    id INTEGER PRIMARY KEY,
    profile TEXT NOT NULL,
    routine INTEGER NOT NULL,
    scheduled_ms INTEGER NOT NULL,
    published_ms INTEGER NOT NULL,
    UNIQUE(routine,scheduled_ms),
    FOREIGN KEY(profile,routine) REFERENCES routine(profile,id),
    FOREIGN KEY(routine,scheduled_ms) REFERENCES routine_delivery_ticket(routine,scheduled_ms)
);
CREATE INDEX routine_inbox_page ON profile_routine_inbox(profile,id);
CREATE TRIGGER capture_routine_delivery AFTER INSERT ON routine_occurrence
BEGIN
    INSERT INTO routine_delivery_ticket(profile,routine,scheduled_ms,generation,state,decided_ms)
    SELECT r.profile,NEW.routine,NEW.scheduled_ms,g.generation,
           CASE WHEN g.generation IS NULL THEN 'silent' ELSE 'pending' END,
           CASE WHEN g.generation IS NULL THEN NEW.recorded_ms ELSE NULL END
    FROM routine r LEFT JOIN routine_delivery_grant g
      ON g.routine=r.id AND g.revoked_ms IS NULL AND NEW.scheduled_ms>=g.authorized_ms
      AND (g.policy='all_occurrences' OR NEW.kind='scheduled')
    WHERE r.id=NEW.routine;
END;
"""


def authorize(db, profile, key, login, live, expected, destination, policy, now):
    with writer(db):
        check_scope(profile, key, login, live)
        if (destination != "profile_inbox" or policy not in ("on_time", "all_occurrences")
                or not integer(expected, 0, MAX_REVISION)):
            raise ValueError("invalid_delivery_grant")
        routine = find(db, profile, key)["id"]
        latest = db.execute(
            "SELECT generation,revoked_ms FROM routine_delivery_grant WHERE routine=? ORDER BY generation DESC LIMIT 1",
            (routine,),
        ).fetchone()
        actual = latest["generation"] if latest else 0
        if actual != expected:
            raise ValueError("generation_conflict")
        if actual == MAX_REVISION or (latest and latest["revoked_ms"] is None):
            raise ValueError("grant_unavailable")
        now = clock(now)
        if latest:
            now = max(now, latest["revoked_ms"])
        db.execute(
            "INSERT INTO routine_delivery_grant VALUES(?,?,?,?,?,?,NULL,NULL)",
            (routine, actual + 1, destination, policy, login.actor_ref, now),
        )
        return actual + 1


def revoke(db, profile, key, login, live, generation, now):
    with writer(db):
        check_scope(profile, key, login, live)
        if not integer(generation, 1, MAX_REVISION):
            raise ValueError("invalid_delivery_grant")
        routine = find(db, profile, key)["id"]
        updated = db.execute("""
            UPDATE routine_delivery_grant SET revoked_by=?,revoked_ms=MAX(authorized_ms,?)
            WHERE routine=? AND generation=? AND revoked_ms IS NULL
        """, (login.actor_ref, clock(now), routine, generation))
        if updated.rowcount != 1:
            raise ValueError("generation_conflict")


def deliver(db, profile, permitted, now, limit=MAX_BATCH):
    if not isinstance(profile, str) or profile not in permitted:
        raise PermissionError("delivery_forbidden")
    if not integer(limit, 1, MAX_BATCH):
        raise ValueError("invalid_limit")
    with writer(db):
        now = clock(now)
        batch = db.execute("""
            SELECT d.routine,d.scheduled_ms,g.revoked_ms,r.enabled,
                   r.revision AS current_revision,o.revision AS occurrence_revision,o.recorded_ms
            FROM routine_delivery_ticket d
            JOIN routine r ON r.id=d.routine
            JOIN routine_occurrence o USING(routine,scheduled_ms)
            JOIN routine_delivery_grant g ON g.routine=d.routine AND g.generation=d.generation
            WHERE d.profile=? AND d.state='pending'
            ORDER BY d.scheduled_ms,d.routine LIMIT ?
        """, (profile, limit)).fetchall()
        for item in batch:
            identity = (item["routine"], item["scheduled_ms"])
            recorded = max(now, item["recorded_ms"])
            if item["revoked_ms"] is not None:
                recorded = max(recorded, item["revoked_ms"])
                state = "revoked"
            elif not item["enabled"] or item["current_revision"] != item["occurrence_revision"]:
                state = "schedule_changed"
            else:
                db.execute("INSERT INTO profile_routine_inbox(profile,routine,scheduled_ms,published_ms) VALUES(?,?,?,?)",
                           (profile, *identity, recorded))
                state = "delivered"
            db.execute("UPDATE routine_delivery_ticket SET state=?,decided_ms=? WHERE routine=? AND scheduled_ms=?",
                       (state, recorded, *identity))
        return len(batch)


def inbox(db, profile, login, live, *, after=0, limit=MAX_BATCH):
    db.execute("BEGIN")
    with db:
        check_scope(profile, "inbox", login, live)
        if not integer(after, 0, MAX_REVISION) or not integer(limit, 1, MAX_BATCH):
            raise ValueError("invalid_inbox_page")
        fetched = db.execute("""
            SELECT i.id,r.key AS routine_key,i.scheduled_ms,o.kind,i.published_ms
            FROM profile_routine_inbox i
            JOIN routine r ON r.id=i.routine
            JOIN routine_occurrence o ON o.routine=i.routine AND o.scheduled_ms=i.scheduled_ms
            WHERE i.profile=? AND i.id>? ORDER BY i.id LIMIT ?
        """, (profile, after, limit + 1)).fetchall()
        items = [dict(item) for item in fetched[:limit]]
        return items, items[-1]["id"] if len(fetched) > limit else None


class ProfileRoutineDeliveryContractTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name) / "local.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(ROUTINES)
        self.live = {ALPHA, BETA, OPERATOR}

    def install(self):
        self.db.executescript(SCHEMA)

    def routine(self, key="review", *, profile="alpha", login=ALPHA, anchor=120_000, catch_up=False):
        schedule = Schedule(anchor, 60_000, 1000, "coalesce_latest" if catch_up else "skip")
        create(self.db, profile, key, login, self.live, "Private title", schedule, 90_000)
        configure(self.db, profile, key, login, self.live, "enable", 1, 100_000)

    def authorize(self, key="review", expected=0, policy="on_time", now=110_000):
        return authorize(self.db, "alpha", key, ALPHA, self.live, expected, "profile_inbox", policy, now)

    def plan(self, now):
        return plan_due(self.db, "alpha", PROFILES, now)

    def deliver(self, now=120_200, limit=MAX_BATCH):
        return deliver(self.db, "alpha", PROFILES, now, limit)

    def tickets(self, key="review"):
        rows = self.db.execute("""
            SELECT d.scheduled_ms,d.generation,d.state FROM routine_delivery_ticket d
            JOIN routine r ON r.id=d.routine WHERE r.key=? AND r.profile='alpha'
            ORDER BY d.scheduled_ms
        """, (key,)).fetchall()
        return [tuple(row) for row in rows]

    def read(self, **paging):
        return inbox(self.db, "alpha", ALPHA, self.live, **paging)

    def test_preexisting_and_silent_occurrences_do_not_gain_delivery_after_opt_in(self):
        self.routine()
        self.plan(120_000)
        self.install()
        self.plan(180_000)
        self.assertEqual(self.tickets(), [(180_000, None, "silent")])
        self.assertEqual(self.authorize(now=180_010), 1)
        self.assertEqual(self.deliver(180_010), 0)
        self.plan(240_000)
        self.assertEqual(self.deliver(240_010), 1)
        entries, _ = self.read()
        self.assertEqual([entry["scheduled_ms"] for entry in entries], [240_000])
        self.assertEqual(self.tickets(), [(180_000, None, "silent"), (240_000, 1, "delivered")])

    def test_opt_in_does_not_publish_an_old_time_first_planned_after_authorization(self):
        self.install()
        self.routine(catch_up=True)
        self.authorize(policy="all_occurrences", now=122_000)
        self.plan(122_000)
        self.assertEqual(self.tickets(), [(120_000, None, "silent")])
        self.assertEqual(self.deliver(122_001), 0)
        self.plan(180_000)
        self.assertEqual(self.deliver(180_001), 1)
        self.assertEqual(self.read()[0][0]["scheduled_ms"], 180_000)

    def test_policy_suppresses_catch_up_unless_explicitly_allowed(self):
        self.install()
        for key, policy in (("restricted", "on_time"), ("permitted", "all_occurrences")):
            self.routine(key, catch_up=True)
            self.authorize(key, policy=policy)
        self.plan(121_001)
        self.assertEqual(self.deliver(121_010), 1)
        self.assertEqual(self.tickets("restricted"), [(120_000, None, "silent")])
        self.assertEqual(self.tickets("permitted"), [(120_000, 1, "delivered")])
        items, _ = self.read()
        self.assertEqual([(row["routine_key"], row["kind"]) for row in items], [("permitted", "catch_up")])

    def test_profile_authority_and_local_destination_are_required(self):
        self.install()
        self.routine()
        self.routine(profile="beta", login=BETA)
        for denied in (BETA, OPERATOR):
            with self.subTest(denied=denied), self.assertRaisesRegex(PermissionError, "forbidden"):
                authorize(self.db, "alpha", "review", denied, self.live, 0, "profile_inbox", "on_time", 110_000)
        for destination in ("beta", "network", {}, None):
            with self.subTest(destination=destination), self.assertRaisesRegex(ValueError, "invalid_delivery_grant"):
                authorize(self.db, "alpha", "review", ALPHA, self.live, 0, destination, "on_time", 110_000)
        with self.assertRaisesRegex(PermissionError, "delivery_forbidden"):
            deliver(self.db, "beta", PROFILES, 120_000)
        self.authorize()
        self.plan(120_000)
        self.deliver()
        self.assertEqual(inbox(self.db, "beta", BETA, self.live), ([], None))
        with self.assertRaisesRegex(PermissionError, "forbidden"):
            inbox(self.db, "alpha", BETA, self.live)
        self.live.remove(ALPHA)
        with self.assertRaisesRegex(PermissionError, "unauthenticated"):
            inbox(self.db, "alpha", ALPHA, self.live)
        self.live.add(ALPHA_RENEWED)
        self.assertEqual(len(inbox(self.db, "alpha", ALPHA_RENEWED, self.live)[0]), 1)

    def test_revocation_and_regrant_cannot_reenable_a_pinned_ticket(self):
        self.install()
        self.routine()
        self.authorize()
        self.plan(120_000)
        with self.assertRaisesRegex(ValueError, "generation_conflict"):
            revoke(self.db, "alpha", "review", ALPHA, self.live, 2, 120_001)
        with self.assertRaisesRegex(ValueError, "grant_unavailable"):
            self.authorize(expected=1)
        revoke(self.db, "alpha", "review", ALPHA, self.live, 1, 120_010)
        with self.assertRaisesRegex(ValueError, "generation_conflict"):
            self.authorize(expected=0)
        self.assertEqual(self.authorize(expected=1), 2)
        self.assertEqual(self.deliver(120_020), 1)
        self.assertEqual(self.tickets(), [(120_000, 1, "revoked")])
        self.assertEqual(self.read(), ([], None))
        self.plan(180_000)
        self.deliver(180_010)
        revoke(self.db, "alpha", "review", ALPHA, self.live, 2, 180_020)
        self.assertEqual(self.tickets()[-1], (180_000, 2, "delivered"))
        self.assertEqual(self.read()[0][0]["scheduled_ms"], 180_000)

    def test_pause_and_reenable_closes_old_revision_without_replay(self):
        self.install()
        self.routine()
        self.authorize()
        self.plan(120_000)
        configure(self.db, "alpha", "review", ALPHA, self.live, "pause", 2, 120_020)
        configure(self.db, "alpha", "review", ALPHA, self.live, "enable", 3, 120_021)
        self.assertEqual(self.deliver(120_030), 1)
        self.assertEqual(self.tickets(), [(120_000, 1, "schedule_changed")])
        self.assertEqual(self.read(), ([], None))
        self.plan(180_000)
        self.deliver(180_010)
        self.assertEqual(self.read()[0][0]["scheduled_ms"], 180_000)

    def test_competing_deliverers_create_one_inbox_row(self):
        self.install()
        self.routine()
        self.authorize()
        self.plan(120_000)
        gate = Barrier(2, timeout=5)

        def attempt():
            with closing(connect(self.path)) as db:
                gate.wait()
                return deliver(db, "alpha", PROFILES, 120_020)

        with ThreadPoolExecutor(max_workers=2) as threads:
            first, second = threads.submit(attempt), threads.submit(attempt)
            self.assertEqual(sorted((first.result(timeout=10), second.result(timeout=10))), [0, 1])
        self.assertEqual(len(self.read()[0]), 1)
        self.assertEqual(self.tickets(), [(120_000, 1, "delivered")])

    def test_failure_rolls_back_ticket_and_entire_inbox_batch_then_recovers(self):
        self.install()
        for key in ("one", "two"):
            self.routine(key)
            self.authorize(key)
        self.plan(120_000)
        self.db.execute("""
            CREATE TRIGGER fail_delivery BEFORE UPDATE ON routine_delivery_ticket
            WHEN NEW.state='delivered' AND (SELECT key FROM routine WHERE id=NEW.routine)='two'
            BEGIN SELECT RAISE(ABORT,'fixture'); END;
        """)
        with self.assertRaisesRegex(sqlite3.IntegrityError, "fixture"):
            self.deliver()
        self.assertEqual(self.read(), ([], None))
        for key in ("one", "two"):
            self.assertEqual(self.tickets(key), [(120_000, 1, "pending")])
        self.db.close()
        with closing(connect(self.path)) as reopened:
            reopened.execute("DROP TRIGGER fail_delivery")
            self.assertEqual(deliver(reopened, "alpha", PROFILES, 120_500), 2)
        with closing(connect(self.path)) as reopened:
            self.assertEqual(deliver(reopened, "alpha", PROFILES, 121_000), 0)
            self.assertEqual(len(inbox(reopened, "alpha", ALPHA, self.live)[0]), 2)

    def test_ticket_and_occurrence_commit_together(self):
        self.install()
        self.routine()
        self.authorize()
        self.db.execute("""
            CREATE TRIGGER fail_ticket BEFORE INSERT ON routine_delivery_ticket
            BEGIN SELECT RAISE(ABORT,'fixture'); END;
        """)
        with self.assertRaisesRegex(sqlite3.IntegrityError, "fixture"):
            self.plan(120_000)
        self.assertEqual(find(self.db, "alpha", "review")["next_ms"], 120_000)
        self.assertEqual(self.db.execute("SELECT COUNT(*) FROM routine_occurrence").fetchone()[0], 0)
        self.assertEqual(self.db.execute("SELECT COUNT(*) FROM routine_decision").fetchone()[0], 0)
        self.db.execute("DROP TRIGGER fail_ticket")
        self.plan(120_000)
        self.assertEqual(self.tickets(), [(120_000, 1, "pending")])

    def test_batch_order_and_pagination_preserve_only_fixed_fields(self):
        self.install()
        for index in range(MAX_BATCH + 1):
            key = f"r{index:02}"
            self.routine(key, anchor=120_000 + index)
            self.authorize(key)
        self.plan(120_100)
        self.plan(120_100)
        with self.assertRaisesRegex(ValueError, "invalid_limit"):
            self.deliver(limit=MAX_BATCH + 1)
        self.assertEqual(self.deliver(), MAX_BATCH)
        self.assertEqual(self.deliver(), 1)
        page, after = self.read(limit=MAX_BATCH)
        tail, end = self.read(after=after)
        self.assertEqual([entry["routine_key"] for entry in page + tail],
                         [f"r{index:02}" for index in range(MAX_BATCH + 1)])
        self.assertIsNone(end)
        self.assertEqual(set(tail[0]), {"id", "routine_key", "scheduled_ms", "kind", "published_ms"})
        self.assertNotIn("Private title", str(page + tail))
        self.assertNotIn(ALPHA.actor_ref, str(page + tail))

    def test_a_revocation_and_delivery_race_has_a_single_ordered_outcome(self):
        self.install()
        self.routine()
        self.authorize()
        self.plan(120_000)
        gate = Barrier(2, timeout=5)

        def revoke_grant():
            with closing(connect(self.path)) as db:
                gate.wait()
                revoke(db, "alpha", "review", ALPHA, self.live, 1, 120_010)

        def publish():
            with closing(connect(self.path)) as db:
                gate.wait()
                return deliver(db, "alpha", PROFILES, 120_010)

        with ThreadPoolExecutor(max_workers=2) as threads:
            revocation, delivery = threads.submit(revoke_grant), threads.submit(publish)
            revocation.result(timeout=10)
            self.assertEqual(delivery.result(timeout=10), 1)
        state = self.tickets()[0][2]
        items, _ = self.read()
        self.assertEqual(len(items), 1 if state == "delivered" else 0)
        self.assertIn(state, {"delivered", "revoked"})
        self.assertEqual(self.deliver(), 0)
