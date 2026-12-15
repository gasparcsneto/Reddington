"""Verify the real local routine consumer, including failure and process recovery."""

from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from time import monotonic, sleep, time_ns
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from profile_routines_supervisor_smoke import OPT_IN, ROOT
from server_harness import launch, test_binary

FAILURE = "routine supervisor could not complete a local pass"


def enroll(base, profile, token, key, anchor):
    collection = ROOT.format(profile=profile)
    call(base, collection, token=token, method="POST", status=201, payload={
        "key": key, "definition": {"title": "Private fixture", "schedule": {"anchor_ms": anchor}},
    })
    call(base, f"{collection}/{key}/commands", token=token, method="POST", payload={
        "expected_revision": 1, "change": {"command": "enable"},
    })


def seed_delivery(database, due):
    # Grants and already-recorded pendencies are fixtures until the delivery API is available.
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("PRAGMA foreign_keys=ON")
        identifiers = {
            (profile, key): id
            for id, profile, key in db.execute("SELECT id,profile,routine_key FROM profile_routines")
        }
        for profile, key in (("alpha", "ready"), ("alpha", "revoked"), ("beta", "isolated")):
            routine = identifiers[profile, key]
            revoked = key == "revoked"
            db.execute("""
                INSERT INTO profile_routine_delivery_grants
                  (routine,generation,policy,authorized_by,authorized_ms,revoked_by,revoked_ms,revocation_reason)
                VALUES (?,1,'on_time','fixture-member',?,?,?,?)
            """, (routine, due - 2_000, "fixture-member" if revoked else None,
                  due if revoked else None, "member" if revoked else None))
            if key == "ready":
                continue
            old = due - 1_000
            db.execute("""
                INSERT INTO profile_routine_occurrences(routine,scheduled_ms,revision,kind,recorded_ms)
                VALUES (?,?,2,'scheduled',?)
            """, (routine, old, old))
            db.execute("""
                INSERT INTO profile_routine_decisions
                  (routine,revision,first_ms,through_ms,considered,skipped,disposition,recorded_ms)
                VALUES (?,2,?,?,1,0,'scheduled',?)
            """, (routine, old, old, old))
            db.execute("""
                UPDATE profile_routines SET anchor_ms=?,next_ms=NULL,processed_through_ms=? WHERE id=?
            """, (old, old, routine))
            db.execute("""
                INSERT INTO profile_routine_delivery_tickets(profile,routine,scheduled_ms,generation,state)
                VALUES (?,?,?,1,'pending')
            """, (profile, routine, old))
        db.execute("""
            UPDATE profile_routines SET anchor_ms=?,next_ms=? WHERE profile='alpha' AND routine_key IN ('ready','silent')
        """, (due, due))
        db.execute("""
            CREATE TRIGGER fail_publication BEFORE INSERT ON profile_routine_inbox
            WHEN (SELECT routine_key FROM profile_routines WHERE id=NEW.routine)='ready'
            BEGIN SELECT RAISE(ABORT,'private fixture failure'); END;
        """)


def snapshot(database):
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("BEGIN")
        tickets = dict(
            ((profile, key), state)
            for profile, key, state in db.execute("""
                SELECT t.profile,r.routine_key,t.state FROM profile_routine_delivery_tickets t
                JOIN profile_routines r ON r.id=t.routine
            """)
        )
        inbox = db.execute("""
            SELECT i.profile,r.routine_key,i.scheduled_ms
            FROM profile_routine_inbox i JOIN profile_routines r ON r.id=i.routine ORDER BY i.id
        """).fetchall()
        return tickets, inbox


def wait_until(probe, message):
    deadline = monotonic() + 8
    while not probe():
        assert monotonic() < deadline, message
        sleep(0.025)


def main():
    with TemporaryDirectory(prefix="reddington-routine-delivery-") as directory, patch.dict(os.environ):
        root = Path(directory)
        authority = root / "auth.json"
        database = root / "routines.sqlite"
        failure_log = root / "supervisor.log"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        os.environ.pop(OPT_IN, None)
        binary = test_binary()
        with launch(binary, database, worker_mode="external") as base:
            anchor = time_ns() // 1_000_000 + 120_000
            alpha = signin(base, "alpha", tokens["alpha"])
            beta = signin(base, "beta", tokens["beta"])
            for key in ("ready", "revoked", "silent"):
                enroll(base, "alpha", alpha, key, anchor)
            enroll(base, "beta", beta, "isolated", anchor)
        due = time_ns() // 1_000_000 - 5_000
        seed_delivery(database, due)
        with launch(binary, database, worker_mode="external"):
            assert snapshot(database) == ({("alpha", "revoked"): "pending", ("beta", "isolated"): "pending"}, [])

        os.environ[OPT_IN] = "alpha"
        with failure_log.open("w") as stderr, launch(binary, database, worker_mode="external", stderr=stderr):
            wait_until(lambda: FAILURE in failure_log.read_text(), "the real supervisor did not attempt delivery")
            before, inbox = snapshot(database)
            assert before == {
                ("alpha", "ready"): "pending", ("alpha", "silent"): "silent",
                ("alpha", "revoked"): "pending", ("beta", "isolated"): "pending",
            }
            assert inbox == []
        report = failure_log.read_text()
        assert "private fixture failure" not in report and "fixture-member" not in report
        with closing(sqlite3.connect(database)) as db, db:
            db.execute("DROP TRIGGER fail_publication")

        with launch(binary, database, worker_mode="external") as base:
            wait_until(lambda: len(snapshot(database)[1]) == 1, "the restarted supervisor did not publish")
            recovered = snapshot(database)
            assert recovered == ({
                ("alpha", "ready"): "delivered", ("alpha", "silent"): "silent",
                ("alpha", "revoked"): "revoked", ("beta", "isolated"): "pending",
            }, [("alpha", "ready", due)])
            alpha = signin(base, "alpha", tokens["alpha"])
            result = call(base, ROOT.format(profile="alpha") + "/ready", token=alpha)
            assert result["occurrences"]["items"][0]["scheduled_ms"] == due

        os.environ[OPT_IN] = "beta"
        with launch(binary, database, worker_mode="external"):
            wait_until(lambda: len(snapshot(database)[1]) == 2, "the newly allowed profile was not served")
            final = snapshot(database)
            assert final[0] == recovered[0] | {("beta", "isolated"): "delivered"}
            assert final[1] == recovered[1] + [("beta", "isolated", due - 1_000)]
        with launch(binary, database, worker_mode="external"):
            assert snapshot(database) == final
        with closing(sqlite3.connect(database)) as db:
            for table in ("workflows", "runs", "agent_turns", "model_turns", "agent_delegations", "effects"):
                assert db.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0] == 0
    print(json.dumps({"routine_delivery_runtime": "passed", "checks": [
        "disabled_by_default", "same_profile_inbox", "scope_changes_on_restart",
        "revoked_and_silent_cases", "real_process_failure_and_recovery", "sanitized_failure",
        "persistent_deduplication", "no_dispatch",
    ]}))


if __name__ == "__main__":
    main()
