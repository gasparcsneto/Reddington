"""Executable SQLite reference for admission through a local, authenticated webhook."""

from base64 import urlsafe_b64decode, urlsafe_b64encode
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from dataclasses import dataclass
from hashlib import sha256
from hmac import compare_digest
import json
import math
from pathlib import Path
import re
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier, Event, BoundedSemaphore
import unittest

from test_memory_retention_contract import writer
from test_profile_goals_contract import ALPHA, OPERATOR, connect

MAX_BODY = 60 * 1024
MAX_INPUT = 64 * 1024
MAX_OPEN = 128
MAX_IN_FLIGHT = 8
IDENTIFIER = re.compile(r"[A-Za-z0-9_-]{1,64}")
TOKEN_FORMAT = re.compile(r"[A-Za-z0-9_-]{43}")
SCHEMA = """
CREATE TABLE publication (
    workflow TEXT NOT NULL,
    revision INTEGER NOT NULL,
    pure INTEGER NOT NULL CHECK(pure IN (0,1)),
    PRIMARY KEY(workflow,revision)
);
CREATE TABLE webhook (
    id INTEGER PRIMARY KEY,
    endpoint TEXT NOT NULL UNIQUE,
    workflow TEXT NOT NULL,
    revision INTEGER NOT NULL,
    generation INTEGER NOT NULL CHECK(generation>=1),
    state TEXT NOT NULL CHECK(state IN ('paused','enabled','revoked')),
    verifier BLOB UNIQUE CHECK(length(verifier)=32),
    CHECK((state='revoked')=(verifier IS NULL)),
    FOREIGN KEY(workflow,revision) REFERENCES publication(workflow,revision)
);
CREATE TABLE run (
    id INTEGER PRIMARY KEY,
    workflow TEXT NOT NULL,
    revision INTEGER NOT NULL,
    input TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'queued' CHECK(state IN ('queued','running','done')),
    FOREIGN KEY(workflow,revision) REFERENCES publication(workflow,revision)
);
CREATE TABLE queued (
    run INTEGER PRIMARY KEY REFERENCES run(id),
    kind TEXT NOT NULL DEFAULT 'run.queued' CHECK(kind='run.queued')
);
CREATE TABLE receipt (
    webhook INTEGER NOT NULL REFERENCES webhook(id),
    key_digest BLOB NOT NULL CHECK(length(key_digest)=32),
    body_digest BLOB NOT NULL CHECK(length(body_digest)=32),
    run INTEGER NOT NULL UNIQUE REFERENCES run(id),
    PRIMARY KEY(webhook,key_digest)
);
CREATE TABLE audit (
    webhook INTEGER NOT NULL REFERENCES webhook(id),
    generation INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('create','enable','rotate','revoke','admit')),
    actor_ref TEXT,
    run INTEGER REFERENCES run(id),
    CHECK((kind='admit')=(run IS NOT NULL)),
    CHECK((kind='admit')=(actor_ref IS NULL))
);
"""


class Refusal(Exception):
    def __init__(self, status, code):
        super().__init__(code)
        self.status = status


def token_from_header(header):
    scheme, separator, token = header.partition(" ")
    if scheme.lower() != "bearer" or not separator or not TOKEN_FORMAT.fullmatch(token):
        raise Refusal(401, "webhook_unauthenticated")
    raw = urlsafe_b64decode(token + "=")
    if urlsafe_b64encode(raw).decode().rstrip("=") != token:
        raise Refusal(401, "webhook_unauthenticated")
    return token, sha256(raw).digest()


def configure(db, login, live, endpoint, command, *, expected=None, pin=None, verifier=None):
    def check_authority():
        if login.role != "operator" or login not in live:
            raise Refusal(403, "operator_required")

    if not IDENTIFIER.fullmatch(endpoint):
        raise Refusal(400, "invalid_endpoint")
    with writer(db):
        check_authority()
        if command in ("create", "rotate"):
            if verifier is None or len(verifier) != 32:
                raise Refusal(400, "invalid_webhook_verifier")
            if db.execute("SELECT 1 FROM webhook WHERE verifier=?", (verifier,)).fetchone():
                raise Refusal(409, "webhook_credential_unavailable")
        current = db.execute("SELECT * FROM webhook WHERE endpoint=?", (endpoint,)).fetchone()
        if command == "create":
            if current:
                raise Refusal(409, "endpoint_exists")
            publication = db.execute("SELECT pure FROM publication WHERE workflow=? AND revision=?", pin).fetchone()
            if not publication or not publication["pure"]:
                raise Refusal(400, "pure_publication_required")
            webhook = db.execute(
                "INSERT INTO webhook(endpoint,workflow,revision,generation,state,verifier) VALUES(?,?,?,1,'paused',?)",
                (endpoint, *pin, verifier),
            ).lastrowid
            generation = 1
        else:
            if not current or current["generation"] != expected or current["state"] == "revoked":
                raise Refusal(409, "webhook_changed")
            state, credential = current["state"], current["verifier"]
            if command == "enable" and state == "paused":
                state = "enabled"
            elif command == "rotate":
                credential = verifier
            elif command == "revoke":
                state, credential = "revoked", None
            else:
                raise Refusal(409, "webhook_changed")
            webhook, generation = current["id"], expected + 1
            db.execute("UPDATE webhook SET generation=?,state=?,verifier=? WHERE id=?",
                       (generation, state, credential, webhook))
        db.execute("INSERT INTO audit(webhook,generation,kind,actor_ref) VALUES(?,?,?,?)",
                   (webhook, generation, command, login.actor_ref))
        check_authority()
        return generation


def authorize(db, endpoint, verifier):
    record = db.execute("""
        SELECT w.*,p.pure FROM webhook w JOIN publication p
          ON p.workflow=w.workflow AND p.revision=w.revision WHERE w.endpoint=?
    """, (endpoint,)).fetchone()
    if not record or not record["pure"] or record["state"] != "enabled" or not compare_digest(record["verifier"], verifier):
        raise Refusal(401, "webhook_unauthenticated")
    return record


def unique_object(pairs):
    value = dict(pairs)
    if len(value) != len(pairs):
        raise ValueError("duplicate name")
    return value


def validate_json(value, token, depth=0):
    if depth > 32:
        raise ValueError("nesting")
    if isinstance(value, dict):
        for key, child in value.items():
            validate_json(key, token, depth)
            validate_json(child, token, depth + 1)
    elif isinstance(value, list):
        for child in value:
            validate_json(child, token, depth + 1)
    elif isinstance(value, str):
        value.encode("utf-8")
        if token in value:
            raise ValueError("credential in event")
    elif isinstance(value, float) and not math.isfinite(value):
        raise ValueError("nonfinite number")
    elif type(value) is int and not -(1 << 63) <= value < (1 << 64):
        raise ValueError("integer out of range")


def collect(chunks, token, endpoint):
    body = bytearray()
    try:
        for chunk in chunks:
            if len(chunk) > MAX_BODY - len(body):
                raise Refusal(413, "webhook_body_limit")
            body.extend(chunk)
    except TimeoutError:
        raise Refusal(408, "webhook_body_timeout") from None
    fingerprint = sha256(body).digest()
    try:
        event = json.loads(body.decode("utf-8"), object_pairs_hook=unique_object)
        if not isinstance(event, dict):
            raise ValueError("expected object")
        validate_json(event, token)
        input_json = json.dumps({"trigger": {"kind": "webhook", "endpoint": endpoint}, "event": event},
                                ensure_ascii=False, separators=(",", ":"), allow_nan=False)
    except (ValueError, RecursionError):
        raise Refusal(400, "invalid_webhook_event") from None
    if len(input_json.encode("utf-8")) > MAX_INPUT:
        raise Refusal(413, "webhook_input_limit")
    return fingerprint, input_json


@dataclass(frozen=True)
class Admission:
    run_id: int
    revision: int
    reused: bool


class Ingress:
    def __init__(self, enabled=False, slots=MAX_IN_FLIGHT):
        self.enabled = enabled
        self.slots = BoundedSemaphore(slots)

    def deliver(self, db, endpoint, header, key, chunks, *, loopback=True,
                query=False, media="application/json", length=None):
        if not self.enabled or not loopback:
            raise Refusal(404, "webhook_unavailable")
        if query or not IDENTIFIER.fullmatch(endpoint):
            raise Refusal(400, "invalid_endpoint")
        if media != "application/json":
            raise Refusal(415, "webhook_media_type")
        if length is not None and length > MAX_BODY:
            raise Refusal(413, "webhook_body_limit")
        token, verifier = token_from_header(header)
        if not IDENTIFIER.fullmatch(key) or token in key:
            raise Refusal(400, "invalid_idempotency_key")
        if not self.slots.acquire(blocking=False):
            raise Refusal(429, "webhook_capacity")
        try:
            admitted = authorize(db, endpoint, verifier)
            body_digest, event = collect(chunks, token, endpoint)
            key_digest = sha256(b"reddington-webhook-key-v1\x00" + key.encode()).digest()
            with writer(db):
                record = authorize(db, endpoint, verifier)
                webhook, revision = record["id"], record["revision"]
                if record["generation"] != admitted["generation"]:
                    raise Refusal(401, "webhook_unauthenticated")
                receipt = db.execute("SELECT run,body_digest FROM receipt WHERE webhook=? AND key_digest=?",
                                     (webhook, key_digest)).fetchone()
                if receipt:
                    if not compare_digest(receipt["body_digest"], body_digest):
                        raise Refusal(409, "webhook_idempotency_conflict")
                    return Admission(receipt["run"], revision, True)
                if db.execute("SELECT COUNT(*) FROM run WHERE state IN ('queued','running')").fetchone()[0] >= MAX_OPEN:
                    raise Refusal(429, "workflow_capacity")
                run = db.execute("INSERT INTO run(workflow,revision,input) VALUES(?,?,?)",
                                 (record["workflow"], revision, event)).lastrowid
                db.execute("INSERT INTO queued(run) VALUES(?)", (run,))
                db.execute("INSERT INTO receipt VALUES(?,?,?,?)", (webhook, key_digest, body_digest, run))
                db.execute("INSERT INTO audit(webhook,generation,kind,run) VALUES(?,?,'admit',?)",
                           (webhook, record["generation"], run))
                return Admission(run, revision, False)
        finally:
            self.slots.release()


def fixture_header(label):
    raw = sha256(label.encode()).digest()
    return "Bearer " + urlsafe_b64encode(raw).decode().rstrip("=")


class WebhookContractTests(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.path = Path(temporary.name) / "contract.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA)
        with self.db:
            self.db.executemany("INSERT INTO publication VALUES(?,?,?)", [("review", 1, 1), ("review", 2, 1), ("review", 3, 0)])
        self.header = fixture_header("fixture endpoint credential")
        self.ingress = Ingress(enabled=True)
        self.configure("daily", "create", pin=("review", 1), verifier=token_from_header(self.header)[1])
        self.configure("daily", "enable", expected=1)

    def configure(self, endpoint, command, db=None, **arguments):
        return configure(db or self.db, OPERATOR, {OPERATOR}, endpoint, command, **arguments)

    def deliver(self, key="entry", body=(b'{"sample":1}',), *, db=None, endpoint="daily", header=None, ingress=None, **kwargs):
        return (ingress or self.ingress).deliver(db or self.db, endpoint, header or self.header, key, body, **kwargs)

    def refused(self, status, expected_code, run, *args, **kwargs):
        with self.assertRaisesRegex(Refusal, f"^{expected_code}$") as error:
            run(*args, **kwargs)
        self.assertEqual(error.exception.status, status)

    def assert_counts(self, runs, receipts, events, admitted):
        tables = ("run", "receipt", "queued", "audit WHERE kind='admit'")
        self.assertEqual(tuple(self.db.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0] for table in tables),
                         (runs, receipts, events, admitted))

    def test_operator_provisioning_and_pin_restrictions(self):
        verifier = token_from_header(fixture_header("another"))[1]
        for login, live in ((ALPHA, {ALPHA}), (OPERATOR, set())):
            self.refused(403, "operator_required", configure, self.db, login, live, "second", "create",
                         pin=("review", 2), verifier=verifier)
        self.refused(400, "pure_publication_required", self.configure, "second", "create", pin=("review", 3), verifier=verifier)
        self.refused(409, "webhook_credential_unavailable", self.configure, "second", "create",
                     pin=("review", 2), verifier=token_from_header(self.header)[1])
        self.configure("second", "create", pin=("review", 2), verifier=verifier)
        self.refused(401, "webhook_unauthenticated", self.deliver, endpoint="second", header=fixture_header("another"))
        first = self.deliver()
        self.assertEqual(first.revision, 1)
        run = self.db.execute("SELECT * FROM run WHERE id=?", (first.run_id,)).fetchone()
        self.assertEqual(json.loads(run["input"]), {"trigger": {"kind": "webhook", "endpoint": "daily"}, "event": {"sample": 1}})
        self.refused(401, "webhook_unauthenticated", self.deliver, endpoint="absent")

    def test_boundary_and_header_validation_precede_body_iteration(self):
        def forbidden_read():
            self.fail("body was read before admission guards")
            yield

        cases = [
            (404, "webhook_unavailable", {"ingress": Ingress()}),
            (404, "webhook_unavailable", {"loopback": False}),
            (400, "invalid_endpoint", {"query": True}),
            (415, "webhook_media_type", {"media": "text/plain"}),
            (413, "webhook_body_limit", {"length": MAX_BODY + 1}),
            (401, "webhook_unauthenticated", {"header": "Bearer invalid"}),
            (401, "webhook_unauthenticated", {"header": fixture_header("incorrect")}),
            (400, "invalid_idempotency_key", {"key": "bad key"}),
        ]
        for status, code, options in cases:
            with self.subTest(code=code):
                self.refused(status, code, self.deliver, body=forbidden_read(), **options)
        self.assert_counts(0, 0, 0, 0)

    def test_bounded_stream_timeout_and_distinct_invalid_documents(self):
        def expired():
            yield b'{'
            raise TimeoutError

        self.refused(413, "webhook_body_limit", self.deliver, body=(b'{' + b' ' * (MAX_BODY - 1), b'}'))
        self.refused(408, "webhook_body_timeout", self.deliver, body=expired())
        for raw in (b'[]', b'{"same":1,"same":2}', b'{"nested":{"x":1,"x":2}}', b'{"x":1e999}',
                    b'{"x":"\\ud800"}', b'{"x":"\xff"}', b'{"x":18446744073709551616}',
                    b'{"x":' + b'[' * 33 + b'0' + b']' * 33 + b'}'):
            self.refused(400, "invalid_webhook_event", self.deliver, body=(raw,))
        self.assert_counts(0, 0, 0, 0)
        maximum = b'{}' + b' ' * (MAX_BODY - 2)
        self.assertFalse(self.deliver(body=(maximum[:10], maximum[10:])).reused)

    def test_reopen_after_response_loss_and_conflict_from_exact_body(self):
        first = self.deliver()
        # Reopening the process path never requires the original caller to have received the first receipt.
        with closing(connect(self.path)) as reopened:
            other = self.deliver(db=reopened, ingress=Ingress(enabled=True), body=(b'{"sample":', b'1}'))
            self.assertEqual(other, Admission(first.run_id, 1, True))
            self.refused(409, "webhook_idempotency_conflict", self.deliver, db=reopened, body=(b'{"sample": 1}',))
        self.assert_counts(1, 1, 1, 1)

    def test_rotation_recovers_receipt_and_revocation_keeps_admitted_run(self):
        first = self.deliver()
        header = fixture_header("fixture replacement credential")
        verifier = token_from_header(header)[1]
        self.refused(409, "webhook_changed", self.configure, "daily", "rotate", expected=1, verifier=verifier)
        self.configure("daily", "rotate", expected=2, verifier=verifier)
        self.refused(401, "webhook_unauthenticated", self.deliver)
        self.assertEqual(self.deliver(header=header), Admission(first.run_id, 1, True))
        self.configure("daily", "revoke", expected=3)
        self.refused(401, "webhook_unauthenticated", self.deliver, header=header)
        self.refused(409, "webhook_changed", self.configure, "daily", "enable", expected=4)
        self.assertIsNone(self.db.execute("SELECT verifier FROM webhook").fetchone()[0])
        self.assert_counts(1, 1, 1, 1)

    def test_endpoint_namespaces_are_independent(self):
        other = fixture_header("fixture second endpoint credential")
        self.configure("second", "create", pin=("review", 2), verifier=token_from_header(other)[1])
        self.configure("second", "enable", expected=1)
        self.refused(401, "webhook_unauthenticated", self.deliver, endpoint="second")
        first, second = self.deliver(), self.deliver(endpoint="second", header=other, body=(b'{}',))
        self.assertNotEqual(first.run_id, second.run_id)
        self.assertEqual(second.revision, 2)
        self.assert_counts(2, 2, 2, 2)

    def test_full_shared_queue_does_not_burn_key_and_allows_receipt_lookup(self):
        first = self.deliver()
        with self.db:
            self.db.executemany("INSERT INTO run(workflow,revision,input) VALUES('review',2,?)", [("{}",)] * (MAX_OPEN - 1))
        self.assertEqual(self.deliver(), Admission(first.run_id, 1, True))
        self.refused(429, "workflow_capacity", self.deliver, "retry")
        self.assert_counts(MAX_OPEN, 1, 1, 1)
        with self.db:
            self.db.execute("UPDATE run SET state='done' WHERE id=?", (first.run_id,))
        self.assertFalse(self.deliver("retry").reused)
        self.assert_counts(MAX_OPEN + 1, 2, 2, 2)

    def test_simultaneous_identical_deliveries_share_one_receipt(self):
        ready = Barrier(2, timeout=5)

        def runner():
            def chunks():
                ready.wait()
                yield b'{"sample":1}'

            with closing(connect(self.path)) as db:
                return self.deliver(db=db, body=chunks())

        with ThreadPoolExecutor(2) as pool:
            a, b = pool.submit(runner), pool.submit(runner)
            results = [a.result(timeout=8), b.result(timeout=8)]
        self.assertEqual({result.run_id for result in results}, {1})
        self.assertEqual({result.reused for result in results}, {False, True})
        self.assert_counts(1, 1, 1, 1)

    def test_revocation_fences_in_flight_body_and_concurrency_precedes_reading(self):
        ingress = Ingress(enabled=True, slots=1)
        body_entered, body_released = Event(), Event()

        def runner():
            def chunks():
                body_entered.set()
                self.assertTrue(body_released.wait(5))
                yield b'{}'

            with closing(connect(self.path)) as db:
                self.refused(401, "webhook_unauthenticated", self.deliver, body=chunks(), db=db, ingress=ingress)

        def forbidden_read():
            self.fail("capacity refusal read the body")
            yield

        with ThreadPoolExecutor(1) as pool:
            pending = pool.submit(runner)
            try:
                self.assertTrue(body_entered.wait(5))
                self.refused(429, "webhook_capacity", self.deliver, "second", forbidden_read(), ingress=ingress)
                self.configure("daily", "revoke", expected=2)
            finally:
                body_released.set()
            pending.result(timeout=8)
        self.assert_counts(0, 0, 0, 0)

    def test_audit_failure_reverts_entire_admission(self):
        self.db.executescript("""
            CREATE TRIGGER fail_audit BEFORE INSERT ON audit WHEN NEW.kind='admit'
            BEGIN SELECT RAISE(ABORT, 'fixture'); END;
        """)
        with self.assertRaises(sqlite3.IntegrityError):
            self.deliver()
        self.assert_counts(0, 0, 0, 0)
        self.db.execute("DROP TRIGGER fail_audit")
        self.assertFalse(self.deliver().reused)
        self.assert_counts(1, 1, 1, 1)

    def test_sanitized_audit_and_credential_rejected_from_validated_event(self):
        token = self.header.split()[1]
        self.refused(400, "invalid_webhook_event", self.deliver, body=(json.dumps({"nested": [token]}).encode(),))
        self.refused(400, "invalid_idempotency_key", self.deliver, token)
        self.deliver("fixture-private-idempotency", (b'{"sample":"fixture-private-payload"}',))
        verifier = self.db.execute("SELECT verifier FROM webhook").fetchone()[0]
        self.assertEqual(verifier, token_from_header(self.header)[1])
        self.assertNotIn(token, "\n".join(self.db.iterdump()))
        audit = [dict(row) for row in self.db.execute("SELECT * FROM audit")]
        self.assertEqual(audit[-1], {"webhook": 1, "generation": 2, "kind": "admit", "actor_ref": None, "run": 1})
        for private in (self.header, verifier.hex(), "fixture-private-idempotency", "fixture-private-payload"):
            self.assertNotIn(private, str(audit))
