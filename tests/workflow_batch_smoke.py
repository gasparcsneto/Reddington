"""Qualify a committed batch cursor across a real worker and server restart."""

from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
from time import monotonic, sleep
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from workflow_schedule_api_smoke import wait_run

ITEMS = [1, 1.0, False, None, {"payload": "items"}, [], 6, 7, 8, 9, 10]


def document(size):
    return {
        "schema_version": 6, "id": "batched", "name": "Bounded batches",
        "nodes": [{"id": "start", "kind": "manual"},
                  {"id": "batch", "kind": "batch", "item_path": ["items"], "batch_size": size},
                  {"id": "end", "kind": "set", "fields": {"done": True}}],
        "edges": [{"from": "start", "from_port": "main", "to": "batch", "to_port": "main"},
                  {"from": "batch", "from_port": "main", "to": "end", "to_port": "main"}],
    }


def cursor_checkpoint(base, operator, run_id):
    limit = monotonic() + 8
    while monotonic() < limit:
        run = call(base, f"/api/runs/{run_id}", token=operator)
        steps = {step["node_id"]: step for step in run["steps"]}
        current = steps["batch"].get("batch")
        if current:
            assert current == {"cursor": 5, "total": 11, "state": "working"}
            assert steps["batch"]["state"] == "ready" and steps["batch"]["attempt"] == 0
            assert steps["end"]["state"] == "waiting"
            return
        sleep(0.02)
    raise AssertionError("worker did not commit the first batch")


def verify(base, operator, run_id):
    run = wait_run(base, operator, run_id)
    assert run["state"] == "succeeded" and run["revision"] == 1
    output = run["output"]["end"]
    assert output == {"batches": [ITEMS[:5], ITEMS[5:10], ITEMS[10:]], "done": True, "item_count": 11}
    assert type(output["batches"][0][0]) is int and type(output["batches"][0][1]) is float
    events = call(base, f"/api/runs/{run_id}/events", token=operator)
    assert [(event["batch_first"], event["batch_next"]) for event in events if event["kind"] == "step.batch_checkpoint"] == [
        (0, 5), (5, 10), (10, 11),
    ]
    assert len([event for event in events if event["kind"] == "step.succeeded" and event["node_id"] == "batch"]) == 1
    return run


def main():
    with TemporaryDirectory(prefix="reddington-batch-") as directory, patch.dict(os.environ):
        root = Path(directory)
        database, authority = root / "workflow.sqlite", root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        for setting in ("REDDINGTON_ROUTINE_PROFILES", "REDDINGTON_WORKFLOW_SCHEDULER", "REDDINGTON_WORKFLOW_WEBHOOKS"):
            os.environ.pop(setting, None)
        binary = test_binary()
        with launch(binary, database, worker_mode="external") as base:
            operator = signin(base, "operator", tokens["operator"])
            call(base, "/api/workflows", token=operator, method="POST", status=400,
                 payload={"workflow": document(65)})
            stored = call(base, "/api/workflows", token=operator, method="POST", status=201,
                          payload={"workflow": document(5)})
            assert stored["revision"] == 1 and stored["workflow"] == document(5)
            accepted = call(base, "/api/runs", token=operator, method="POST", status=202,
                            payload={"workflow_id": "batched", "revision": 1, "input": {"items": ITEMS}})
            run_id = accepted["run_id"]
            # Freeze the fixture at a committed cursor boundary so the restart
            # does not depend on the speed of the real worker.
            with closing(sqlite3.connect(database)) as control, control:
                control.execute("""
                    CREATE TRIGGER pause_at_first_batch BEFORE UPDATE OF state ON steps
                    WHEN OLD.node_id='batch' AND NEW.state='leased' AND EXISTS (
                        SELECT 1 FROM workflow_batches b
                        WHERE b.run_id=OLD.run_id AND b.node_id=OLD.node_id AND b.cursor=5
                    )
                    BEGIN SELECT RAISE(ABORT,'injected pause after cursor checkpoint'); END
                """)
            with launch(binary, database, ("worker",), stderr=subprocess.DEVNULL):
                cursor_checkpoint(base, operator, run_id)

        with closing(sqlite3.connect(database)) as control, control:
            control.execute("DROP TRIGGER pause_at_first_batch")
        with launch(binary, database, worker_mode="external") as base:
            operator = signin(base, "operator", tokens["operator"])
            cursor_checkpoint(base, operator, run_id)
            version = call(base, "/api/workflows", token=operator, method="POST", status=201,
                           payload={"workflow": document(2), "expected_revision": 1})
            assert version["revision"] == 2
            with launch(binary, database, ("worker",)):
                assert verify(base, operator, run_id)["replay_of"] is None
                cloned = call(base, f"/api/runs/{run_id}/replay", token=operator, method="POST", status=202)["run_id"]
                assert verify(base, operator, cloned)["replay_of"] == run_id
    print(json.dumps({"workflow_batch": "passed", "items": 11, "completed_ranges": [[0, 5], [5, 10], [10, 11]],
                      "worker_restart_after_checkpoint": True, "pinned_revision": 1, "published_head": 2}))


if __name__ == "__main__":
    main()
