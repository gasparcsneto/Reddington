"""Executable SQLite model for operator-confirmed retention of workflow details."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager
from dataclasses import asdict, dataclass, replace
from hashlib import sha256
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

from test_memory_retention_contract import writer
from test_profile_goals_contract import connect

SCAN = 128
LIMIT = 16
SCHEMA = """
CREATE TABLE revisions(
    workflow TEXT NOT NULL, revision INTEGER NOT NULL, ir INTEGER NOT NULL,
    PRIMARY KEY(workflow,revision)
);
CREATE TABLE runs(
    id INTEGER PRIMARY KEY, workflow TEXT NOT NULL, revision INTEGER NOT NULL, state TEXT NOT NULL,
    input TEXT NOT NULL, finished_ms INTEGER, idempotency_key TEXT, expired_ms INTEGER,
    replay_of INTEGER REFERENCES runs(id),
    FOREIGN KEY(workflow,revision) REFERENCES revisions
);
CREATE INDEX retention_scan ON runs(workflow,finished_ms,id) WHERE expired_ms IS NULL;
CREATE INDEX replay_sources ON runs(replay_of) WHERE replay_of IS NOT NULL;
CREATE TABLE steps(
    run INTEGER NOT NULL REFERENCES runs, node TEXT NOT NULL, output TEXT NOT NULL,
    PRIMARY KEY(run,node)
);
CREATE TABLE events(
    sequence INTEGER PRIMARY KEY, run INTEGER NOT NULL REFERENCES runs,
    related INTEGER REFERENCES runs, kind TEXT NOT NULL, detail TEXT
);
CREATE INDEX event_links ON events(related) WHERE related IS NOT NULL;
CREATE INDEX events_by_run ON events(run,sequence);
CREATE TABLE policy(
    workflow TEXT PRIMARY KEY, version INTEGER NOT NULL, age_ms INTEGER
);
CREATE TABLE receipt(
    digest TEXT PRIMARY KEY, workflow TEXT NOT NULL, runs TEXT NOT NULL, timestamp INTEGER NOT NULL
);
CREATE TABLE batch(
    run INTEGER NOT NULL, node TEXT NOT NULL, cursor INTEGER NOT NULL, PRIMARY KEY(run,node),
    FOREIGN KEY(run,node) REFERENCES steps
);
CREATE TABLE batch_slice(
    run INTEGER NOT NULL, node TEXT NOT NULL, value TEXT NOT NULL,
    FOREIGN KEY(run,node) REFERENCES batch
);
"""

STEP_AUXILIARIES = ("batch_slice", "batch", "timer", "join_input")
RUN_PROTECTIONS = ("effects", "schedule", "webhook_receipt", "webhook_audit", "call_group", "call_member")
STEP_PROTECTIONS = ("mcp_step",)

TERMINAL = "('succeeded','dead_letter','cancelled')"
PROTECTED = " OR ".join((
    "r.idempotency_key IS NOT NULL",
    "r.replay_of IS NOT NULL",
    "v.ir NOT IN (1,3,4,5,6,7)",
    "EXISTS (SELECT 1 FROM runs child WHERE child.replay_of=r.id)",
    "EXISTS (SELECT 1 FROM events e WHERE e.related=r.id AND e.run<>r.id)",
    "EXISTS (SELECT 1 FROM events e WHERE e.run=r.id AND e.related IS NOT NULL)",
    *(f"EXISTS (SELECT 1 FROM {name} link WHERE link.run=r.id)"
      for name in (*RUN_PROTECTIONS, *STEP_PROTECTIONS)),
))
CANDIDATE = (
    "SELECT r.id,r.revision,r.state,r.finished_ms,(" + PROTECTED + ") AS protected "
    "FROM runs r JOIN revisions v ON v.workflow=r.workflow AND v.revision=r.revision "
    "WHERE r.workflow=? AND r.expired_ms IS NULL "
    f"AND r.state IN {TERMINAL} AND r.finished_ms<?"
)


def install(db):
    db.executescript(SCHEMA)
    for name in (*STEP_AUXILIARIES[2:], *STEP_PROTECTIONS):
        db.execute(f"""CREATE TABLE {name}(
            run INTEGER NOT NULL,node TEXT NOT NULL,
            FOREIGN KEY(run,node) REFERENCES steps
        )""")
    for name in RUN_PROTECTIONS:
        db.execute(f"CREATE TABLE {name}(run INTEGER PRIMARY KEY REFERENCES runs)")
    with db:
        db.executemany("INSERT INTO revisions VALUES(?,?,?)", [
            ("sample", 1, 6), ("sample", 2, 2), ("other", 1, 5),
        ])


@dataclass(frozen=True)
class Cursor:
    workflow: str
    policy: int
    cutoff: int
    position: tuple[int, int]


@dataclass(frozen=True)
class Entry:
    id: int
    revision: int
    state: str
    finished_ms: int


@dataclass(frozen=True)
class Plan:
    workflow: str
    policy: int
    cutoff: int
    candidates: tuple[Entry, ...]

    def digest(self):
        data = json.dumps(asdict(self), sort_keys=True, separators=(",", ":"))
        return sha256(("reddington.retention-plan-v1:" + data).encode()).hexdigest()


class Gone(Exception):
    pass


class Stale(Exception):
    pass


@contextmanager
def reader(db):
    db.execute("BEGIN")
    with db:
        yield


def permit(access):
    if access != "operator":
        raise PermissionError("retention requires operator access")


def configure(db, workflow, age_ms, *, access="operator"):
    permit(access)
    if age_ms is not None and (type(age_ms) is not int or age_ms <= 0):
        raise ValueError("an enabled policy requires a positive age")
    with writer(db):
        if not db.execute("SELECT 1 FROM revisions WHERE workflow=?", (workflow,)).fetchone():
            raise LookupError(workflow)
        db.execute("""
            INSERT INTO policy VALUES(?,1,?) ON CONFLICT(workflow)
            DO UPDATE SET version=version+1,age_ms=excluded.age_ms
        """, (workflow, age_ms))


def policy(db, workflow):
    entry = db.execute("SELECT version,age_ms FROM policy WHERE workflow=?", (workflow,)).fetchone()
    if not entry or entry["age_ms"] is None:
        raise Stale("retention disabled")
    return entry["version"], entry["age_ms"]


def entry(row):
    return Entry(*(row[field] for field in ("id", "revision", "state", "finished_ms")))


def preview(db, workflow, now, *, after=None, access="operator"):
    permit(access)
    with reader(db):
        version, age_ms = policy(db, workflow)
        cutoff = now - age_ms
        position = (-1, 0)
        if after:
            if (after.workflow, after.policy) != (workflow, version) or after.cutoff > cutoff:
                raise Stale("cursor policy or cutoff differs")
            cutoff, position = after.cutoff, after.position
        query = CANDIDATE + " AND (r.finished_ms,r.id)>(?,?) ORDER BY r.finished_ms,r.id LIMIT ?"
        candidates, examined, protections = [], 0, 0
        for row in db.execute(query, (workflow, cutoff, *position, SCAN)):
            position = (row["finished_ms"], row["id"])
            examined += 1
            if row["protected"]:
                protections += 1
                continue
            candidates.append(entry(row))
            if len(candidates) == LIMIT:
                break
        more = Cursor(workflow, version, cutoff, position) if examined == SCAN or len(candidates) == LIMIT else None
        return Plan(workflow, version, cutoff, tuple(candidates)), more, protections


def apply(db, plan, confirmation, now, *, access="operator"):
    permit(access)
    ids = tuple(item.id for item in plan.candidates)
    if not 0 < len(ids) <= LIMIT or len(set(ids)) != len(ids) or confirmation != plan.digest():
        raise Stale("confirm the exact plan")
    with writer(db):
        previous = db.execute("SELECT runs FROM receipt WHERE digest=?", (confirmation,)).fetchone()
        if previous:
            return tuple(json.loads(previous["runs"])), True
        version, age_ms = policy(db, plan.workflow)
        if version != plan.policy or now - age_ms < plan.cutoff:
            raise Stale("retention policy or clock changed")
        for item in plan.candidates:
            row = db.execute(CANDIDATE + " AND r.id=?", (plan.workflow, plan.cutoff, item.id)).fetchone()
            if not row or row["protected"] or entry(row) != item:
                raise Stale("eligibility changed")
        db.execute("INSERT INTO events(run,kind) VALUES(?,'retention.applied')", (ids[-1],))
        marker = db.execute("SELECT last_insert_rowid()").fetchone()[0]
        for identifier in ids:
            for name in (*STEP_AUXILIARIES, "steps"):
                db.execute(f"DELETE FROM {name} WHERE run=?", (identifier,))
            db.execute("DELETE FROM events WHERE run=? AND sequence<>?", (identifier, marker))
            db.execute("UPDATE runs SET input='{}', expired_ms=? WHERE id=?", (now, identifier))
        db.execute("INSERT INTO receipt VALUES(?,?,?,?)", (confirmation, plan.workflow, json.dumps(ids), now))
    return ids, False


def view(db, identifier):
    row = db.execute("SELECT * FROM runs WHERE id=?", (identifier,)).fetchone()
    if row is None:
        raise LookupError(identifier)
    if row["expired_ms"] is not None:
        raise Gone(identifier)
    return row


def admission(db, kind, identifier):
    with writer(db):
        source = view(db, identifier)
        if kind == "replay":
            return run(db, source["workflow"], revision=source["revision"], replay_of=identifier)
        db.execute("INSERT INTO effects VALUES(?)", (identifier,))


def run(db, workflow="sample", *, state="succeeded", finish=10, key=None, revision=1, replay_of=None):
    identifier = db.execute("""
        INSERT INTO runs(workflow,revision,state,input,finished_ms,idempotency_key,replay_of)
        VALUES(?,?,?,'{"sensitive":true}',?,?,?)
    """, (workflow, revision, state, finish, key, replay_of)).lastrowid
    db.execute("INSERT INTO steps VALUES(?,'node','secret output')", (identifier,))
    db.execute("INSERT INTO events(run,kind,detail) VALUES(?,'step.finished','secret detail')", (identifier,))
    return identifier


class WorkflowRunRetentionTests(unittest.TestCase):
    def setUp(self):
        scratch = TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.path = Path(scratch.name) / "runs.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        install(self.db)

    def populate(self, *args, **options):
        with writer(self.db):
            return run(self.db, *args, **options)

    def prepare(self):
        configure(self.db, "sample", 5)
        return preview(self.db, "sample", 20)[0]

    def confirm(self, plan):
        return apply(self.db, plan, plan.digest(), 20)

    def test_operator_opt_in_and_strict_cutoff(self):
        eligible = self.populate(finish=14)
        boundary = self.populate(finish=15)
        other = self.populate("other", finish=1)
        active = self.populate(state="running", finish=None)
        with self.assertRaises(Stale):
            preview(self.db, "sample", 20)
        with self.assertRaises(PermissionError):
            configure(self.db, "sample", 5, access="profile")
        plan = self.prepare()
        with self.assertRaises(PermissionError):
            preview(self.db, "sample", 20, access="profile")
        with self.assertRaises(PermissionError):
            apply(self.db, plan, plan.digest(), 20, access="profile")
        self.assertEqual(plan.candidates, (Entry(eligible, 1, "succeeded", 14),))
        self.assertEqual(self.confirm(plan), ((eligible,), False))
        for identifier in (boundary, active, other):
            self.assertEqual(view(self.db, identifier)["input"], '{"sensitive":true}')

    def test_separate_link_protections_and_supported_pure_ir(self):
        with writer(self.db):
            for name in RUN_PROTECTIONS:
                self.db.execute(f"INSERT INTO {name} VALUES(?)", (run(self.db),))
            for name in STEP_PROTECTIONS:
                self.db.execute(f"INSERT INTO {name} VALUES(?,'node')", (run(self.db),))
            run(self.db, revision=2)
            run(self.db, key="first")
            run(self.db, replay_of=run(self.db))
            linked = run(self.db)
            self.db.execute("INSERT INTO events(run,related,kind) VALUES(?,?,'related')",
                            (run(self.db), linked))
        eligible = self.populate(state="dead_letter")
        plan = self.prepare()
        self.assertEqual(plan.candidates, (Entry(eligible, 1, "dead_letter", 10),))
        self.confirm(plan)
        self.assertEqual(self.db.execute("PRAGMA foreign_key_check").fetchall(), [])

    def test_cursor_advances_across_only_protected_rows_and_bounds_batch(self):
        with writer(self.db):
            for index in range(SCAN):
                run(self.db, key=f"protected-{index}")
            eligible = [run(self.db) for _ in range(LIMIT + 1)]
        configure(self.db, "sample", 5)
        first, after, protected = preview(self.db, "sample", 20)
        self.assertEqual((len(first.candidates), protected), (0, SCAN))
        self.assertIsNotNone(after)
        second, remaining, protected = preview(self.db, "sample", 40, after=after)
        self.assertEqual((second.cutoff, protected), (15, 0))
        self.assertEqual([item.id for item in second.candidates], eligible[:LIMIT])
        third, after, _ = preview(self.db, "sample", 40, after=remaining)
        self.assertEqual([item.id for item in third.candidates], eligible[LIMIT:])
        self.assertIsNone(after)

    def test_stale_policy_mutated_plan_and_new_dependents(self):
        first, second = self.populate(), self.populate()
        plan = self.prepare()
        with self.assertRaises(Stale):
            apply(self.db, replace(plan, candidates=plan.candidates[:1]), plan.digest(), 20)
        with self.assertRaises(Stale):
            apply(self.db, plan, plan.digest(), 19)
        configure(self.db, "sample", 5)
        with self.assertRaises(Stale):
            self.confirm(plan)
        plan = preview(self.db, "sample", 20)[0]
        admission(self.db, "effect", second)
        with self.assertRaises(Stale):
            self.confirm(plan)
        self.assertIsNone(view(self.db, first)["expired_ms"])
        self.assertEqual(self.db.execute("SELECT count(*) FROM receipt").fetchone()[0], 0)

    def test_compaction_preserves_run_identity_event_cursor_and_publication(self):
        identifier = self.populate(state="cancelled")
        with writer(self.db):
            self.db.execute("INSERT INTO batch VALUES(?,'node',8)", (identifier,))
            self.db.execute("INSERT INTO batch_slice VALUES(?,'node','secret')", (identifier,))
            self.db.execute("INSERT INTO timer VALUES(?,'node')", (identifier,))
            self.db.execute("INSERT INTO join_input VALUES(?,'node')", (identifier,))
        high_water = self.db.execute("SELECT max(sequence) FROM events").fetchone()[0]
        plan = self.prepare()
        self.assertEqual(self.confirm(plan), ((identifier,), False))
        with self.assertRaises(Gone):
            view(self.db, identifier)
        with self.assertRaises(Gone):
            admission(self.db, "effect", identifier)
        self.assertEqual(self.db.execute("SELECT input,state FROM runs").fetchone()[:], ("{}", "cancelled"))
        for name in (*STEP_AUXILIARIES, "steps"):
            self.assertEqual(self.db.execute(f"SELECT count(*) FROM {name}").fetchone()[0], 0)
        first = self.db.execute("SELECT sequence,kind,detail FROM events").fetchone()
        self.assertEqual(first[:], (high_water + 1, "retention.applied", None))
        new_id = self.populate(finish=19)
        self.assertGreater(new_id, identifier)
        new_sequence = self.db.execute("SELECT max(sequence) FROM events").fetchone()[0]
        self.assertGreater(new_sequence, first["sequence"])
        self.assertEqual(view(self.db, new_id)["revision"], 1)

    def test_rollback_and_reopened_idempotent_receipt(self):
        identifier = self.populate()
        plan = self.prepare()
        self.db.executescript("""
            CREATE TRIGGER failed_receipt BEFORE INSERT ON receipt
            BEGIN SELECT RAISE(ABORT,'controlled failure'); END;
        """)
        with self.assertRaises(sqlite3.IntegrityError):
            self.confirm(plan)
        self.assertEqual(view(self.db, identifier)["input"], '{"sensitive":true}')
        self.assertEqual(self.db.execute("SELECT kind FROM events").fetchone()[0], "step.finished")
        self.db.execute("DROP TRIGGER failed_receipt")
        with closing(connect(self.path)) as reopened:
            self.assertEqual(apply(reopened, plan, plan.digest(), 20), ((identifier,), False))
        with closing(connect(self.path)) as reopened:
            self.assertEqual(apply(reopened, plan, plan.digest(), 21), ((identifier,), True))
            self.assertEqual(reopened.execute("PRAGMA foreign_key_check").fetchall(), [])

    def test_two_confirmations_compact_once(self):
        identifier = self.populate()
        plan = self.prepare()
        barrier = Barrier(2)

        def contender():
            with closing(connect(self.path)) as db:
                barrier.wait(timeout=5)
                return apply(db, plan, plan.digest(), 20)

        with ThreadPoolExecutor(2) as pool:
            outcomes = [pool.submit(contender) for _ in range(2)]
            self.assertEqual(sorted(task.result() for task in outcomes), [((identifier,), False), ((identifier,), True)])
        self.assertEqual(self.db.execute("SELECT count(*) FROM receipt").fetchone()[0], 1)

    def test_replay_and_retention_cannot_both_succeed(self):
        identifier = self.populate()
        plan = self.prepare()
        barrier = Barrier(2)

        def contender(operation):
            with closing(connect(self.path)) as db:
                barrier.wait(timeout=5)
                try:
                    if operation == "replay":
                        admission(db, operation, identifier)
                    else:
                        apply(db, plan, plan.digest(), 20)
                    return operation, "committed"
                except (Gone, Stale):
                    return operation, "refused"

        with ThreadPoolExecutor(2) as pool:
            outcomes = [pool.submit(contender, operation) for operation in ("replay", "retention")]
            results = sorted(task.result() for task in outcomes)
        self.assertNotEqual(results[0][1], results[1][1])
        self.assertEqual(self.db.execute("PRAGMA foreign_key_check").fetchall(), [])


if __name__ == "__main__":
    unittest.main()
