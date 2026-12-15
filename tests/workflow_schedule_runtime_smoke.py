"""Exercise the opt-in scheduler, shared queue, and independent worker on loopback."""

from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
from time import monotonic, sleep, time_ns
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary

OPT_IN = "REDDINGTON_WORKFLOW_SCHEDULER"
ERROR_LOG = "workflow scheduling could not complete a local pass"
SCHEDULE = "daily"


def workflow(value):
    return {
        "schema_version": 1, "id": "scheduled", "name": "Scheduled pure workflow",
        "nodes": [{"id": "start", "kind": "manual"},
                  {"id": "result", "kind": "set", "fields": {"value": value}}],
        "edges": [{"from": "start", "to": "result"}],
    }


def seed(database, due):
    # Schedule management endpoints follow in the next increment.
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("PRAGMA foreign_keys=ON")
        schedule = db.execute("""
            INSERT INTO workflow_schedules(schedule_key,workflow_id,publication,anchor_ms,
                interval_ms,grace_ms,misfire,revision,enabled,next_ms,configured_ms)
            VALUES (?,'scheduled',1,?,NULL,60000,'skip',2,1,?,?) RETURNING id
        """, (SCHEDULE, due, due, due - 10)).fetchone()[0]
        for revision, command in ((1, "create"), (2, "enable")):
            db.execute("INSERT INTO workflow_schedule_config_events VALUES(?,?,?,'fixture-operator',?)",
                       (schedule, revision, command, due - 10))
        db.execute("""
            CREATE TRIGGER fail_scheduled_event BEFORE INSERT ON events
            WHEN NEW.kind='run.queued'
              AND (SELECT json_extract(input,'$.trigger.kind') FROM runs WHERE id=NEW.run_id)='schedule'
            BEGIN SELECT RAISE(ABORT,'private fixture failure'); END;
        """)


def persisted(database):
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("BEGIN")
        cursor = db.execute(
            "SELECT next_ms,processed_through_ms FROM workflow_schedules WHERE schedule_key=?", (SCHEDULE,)
        ).fetchone()
        admitted = db.execute("""
            SELECT a.run,a.scheduled_ms,r.revision,r.state
              FROM workflow_schedule_admissions a JOIN runs r ON r.id=a.run ORDER BY a.scheduled_ms
        """).fetchall()
        decisions = db.execute("SELECT disposition FROM workflow_schedule_decisions").fetchall()
        return cursor, admitted, decisions


def wait_for(probe, message, timeout=10):
    deadline = monotonic() + timeout
    while True:
        result = probe()
        if result:
            return result
        assert monotonic() < deadline, message
        sleep(0.03)


def denied_start(binary, file, value, expected, omit_auth=False):
    environment = os.environ | {OPT_IN: value, "REDDINGTON_ADDR": "127.0.0.1:0", "REDDINGTON_DB": str(file)}
    if omit_auth:
        del environment["REDDINGTON_AUTH_FILE"]
    outcome = subprocess.run(
        [str(binary)], env=environment, capture_output=True, text=True, timeout=8,
    )
    assert outcome.returncode != 0 and expected in outcome.stderr
    if value != "local":
        assert value not in outcome.stderr


def main():
    with TemporaryDirectory(prefix="reddington-workflow-scheduling-") as directory, patch.dict(os.environ):
        root = Path(directory)
        authority = root / "auth.json"
        database = root / "workflows.sqlite"
        stderr_path = root / "scheduler.log"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        os.environ.pop(OPT_IN, None)
        os.environ.pop("REDDINGTON_ROUTINE_PROFILES", None)
        binary = test_binary()
        with launch(binary, database, worker_mode="external") as base:
            operator = signin(base, "operator", tokens["operator"])
            assert call(base, "/api/workflows", token=operator, method="POST", status=201,
                        payload={"workflow": workflow(11)})["revision"] == 1
            assert call(base, "/api/workflows", token=operator, method="POST", status=201,
                        payload={"workflow": workflow(22), "expected_revision": 1})["revision"] == 2
            call(base, "/api/workflows", token=operator, method="POST", status=201, payload={"workflow": {
                "schema_version": 1, "id": "manual-only", "name": "Queue capacity fixture",
                "nodes": [{"id": "start", "kind": "manual"}], "edges": [],
            }})
        due = time_ns() // 1_000_000 - 5_000
        seed(database, due)
        empty = ((due, None), [], [])
        with launch(binary, database, worker_mode="external", stderr=subprocess.DEVNULL) as base:
            operator = signin(base, "operator", tokens["operator"])
            assert call(base, "/api/status", token=operator)["queued"] == 0
            sleep(1.05)
            assert persisted(database) == empty
            limit = call(base, "/api/status", token=operator)["capacity"]
            manual = [call(base, "/api/runs", token=operator, method="POST", status=202,
                           payload={"workflow_id": "manual-only", "input": {"fixture": index}})["run_id"]
                      for index in range(limit)]

        denied_start(binary, database, "unexpected-private-mode",
                     "REDDINGTON_WORKFLOW_SCHEDULER must be off or local")
        denied_start(binary, database, "local", "workflow scheduling requires operator authentication",
                     omit_auth=True)
        os.environ[OPT_IN] = "local"
        with stderr_path.open("w") as stderr, launch(binary, database, worker_mode="external", stderr=stderr) as base:
            operator = signin(base, "operator", tokens["operator"])
            assert call(base, "/api/status", token=operator)["queued"] == limit
            sleep(1.05)
            assert persisted(database) == empty and ERROR_LOG not in stderr_path.read_text()
            call(base, f"/api/runs/{manual[0]}/cancel", token=operator, method="POST")
            wait_for(lambda: ERROR_LOG in stderr_path.read_text(), "scheduled write did not reach the fault fixture")
            assert persisted(database) == empty
            assert call(base, "/api/status", token=operator)["queued"] == limit - 1
        assert "private fixture failure" not in stderr_path.read_text()
        with closing(sqlite3.connect(database)) as db:
            db.execute("DROP TRIGGER fail_scheduled_event")

        with launch(binary, database, worker_mode="external") as base:
            operator = signin(base, "operator", tokens["operator"])
            items = wait_for(lambda: persisted(database)[1], "restarted scheduler did not admit the due workflow")
            assert len(items) == 1
            run_id, scheduled_ms, revision, state = items[0]
            assert (scheduled_ms, revision, state) == (due, 1, "queued")
            queued = call(base, f"/api/runs/{run_id}", token=operator)
            assert queued["input"] == {"trigger": {"kind": "schedule", "schedule_key": SCHEDULE,
                                                   "scheduled_ms": due}}
            with launch(binary, database, ("worker",)) as worker:
                def finished():
                    run = call(base, f"/api/runs/{run_id}", token=operator)
                    return run if run["state"] == "succeeded" else None

                run = wait_for(finished, "the independent worker did not complete the scheduled execution")
                assert run["revision"] == 1 and run["output"]["result"]["value"] == 11
                events = call(base, f"/api/runs/{run_id}/events", token=operator)
                assert {item["worker"] for item in events if item["worker"]} == {worker}
        with launch(binary, database, worker_mode="external"):
            assert persisted(database) == ((None, due), [(run_id, due, 1, "succeeded")], [("scheduled",)])
    print(json.dumps({"workflow_schedule_runtime": "passed", "checks": [
        "disabled_by_default", "rejects_invalid_or_unauthenticated_opt_in", "shared_manual_capacity",
        "real_write_failure_rollback", "sanitized_error", "restart_and_unique_admission",
        "pinned_revision_executed_by_independent_worker",
    ]}))


if __name__ == "__main__":
    main()
