"""Qualify a pinned child and a durable parent resume over localhost HTTP."""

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

INPUT = {"typed": 1.0, "marker": "parent"}


def document(workflow_id, name, node, version=5):
    return {
        "schema_version": version, "id": workflow_id, "name": name,
        "nodes": [{"id": "start", "kind": "manual"}, node],
        "edges": [{"from": "start", "from_port": "main", "to": node["id"], "to_port": "main"}],
    }


def child(value):
    return document("child", "Pure child", {"id": "leaf", "kind": "set", "fields": {"value": value}})


def parent(number):
    return document("parent", "Call pinned workflow",
                    {"id": "call", "kind": "call", "workflow_id": "child", "revision": number}, 7)


def waiting(base, operator, root):
    deadline = monotonic() + 8
    while monotonic() < deadline:
        run = call(base, f"/api/runs/{root}", token=operator)
        step = next(entry for entry in run["steps"] if entry["node_id"] == "call")
        if step["state"] == "awaiting_child":
            nested = call(base, f"/api/runs/{step['child_run']}", token=operator)
            assert nested["parent_run"] == root and nested["revision"] == 1
            if nested["state"] == "succeeded":
                return nested["id"]
        sleep(0.02)
    raise AssertionError("parent did not await a committed child")


def verify(base, operator, root):
    view = wait_run(base, operator, root)
    assert view["revision"] == 1 and view["state"] == "succeeded"
    leaf = view["output"]["call"]["outputs"]["leaf"]
    assert leaf == INPUT | {"value": 314}
    assert type(leaf["typed"]) is float
    stream = call(base, f"/api/runs/{root}/events", token=operator)
    events = [event for event in stream if event["node_id"] == "call"]
    assert [event["kind"] for event in events] == [
        "step.claimed", "step.child_admitted", "step.child_resumed", "step.succeeded",
    ]
    assert events[1]["related_run"] == events[2]["related_run"]
    return view, events[1]["related_run"]


def main():
    with TemporaryDirectory(prefix="reddington-subworkflow-") as directory, patch.dict(os.environ):
        root = Path(directory)
        database, authority = root / "workflow.sqlite", root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        for setting in ("REDDINGTON_ROUTINE_PROFILES", "REDDINGTON_WORKFLOW_SCHEDULER", "REDDINGTON_WORKFLOW_WEBHOOKS"):
            os.environ.pop(setting, None)
        binary = test_binary()
        with launch(binary, database, worker_mode="external") as base:
            operator = signin(base, "operator", tokens["operator"])
            call(base, "/api/workflows", token=operator, method="POST", status=400, payload={"workflow": parent(1)})
            published = call(base, "/api/workflows", token=operator, method="POST",
                             status=201, payload={"workflow": child(314)})
            assert published["revision"] == 1
            stored = call(base, "/api/workflows", token=operator, method="POST",
                          status=201, payload={"workflow": parent(1)})
            assert stored["revision"] == 1 and stored["workflow"] == parent(1)
            queued = call(base, "/api/runs", token=operator, method="POST", status=202,
                          payload={"workflow_id": "parent", "revision": 1, "input": INPUT})
            original = queued["run_id"]
            with closing(sqlite3.connect(database)) as fixture, fixture:
                fixture.execute("""
                    CREATE TRIGGER pause_child_result BEFORE INSERT ON events WHEN NEW.kind='step.child_resumed'
                    BEGIN SELECT RAISE(ABORT,'pause before parent result'); END
                """)
            with launch(binary, database, ("worker",), stderr=subprocess.DEVNULL):
                first_child = waiting(base, operator, original)
        with closing(sqlite3.connect(database)) as fixture, fixture:
            fixture.execute("DROP TRIGGER pause_child_result")
        with launch(binary, database, worker_mode="external") as base:
            operator = signin(base, "operator", tokens["operator"])
            assert waiting(base, operator, original) == first_child
            call(base, f"/api/runs/{first_child}/cancel", token=operator, method="POST", status=409)
            call(base, f"/api/runs/{first_child}/replay", token=operator, method="POST", status=409)
            call(base, "/api/workflows", token=operator, method="POST", status=201,
                 payload={"workflow": child(999), "expected_revision": 1})
            call(base, "/api/workflows", token=operator, method="POST", status=201,
                 payload={"workflow": parent(2), "expected_revision": 1})
            with launch(binary, database, ("worker",)), launch(binary, database, ("worker",)):
                view, restarted_child = verify(base, operator, original)
                assert restarted_child == first_child and view["replay_of"] is None
                replay = call(base, f"/api/runs/{original}/replay", token=operator,
                              method="POST", status=202)["run_id"]
                repeated, new_child = verify(base, operator, replay)
                assert repeated["replay_of"] == original and new_child != first_child
    print(json.dumps({"workflow_call": "passed", "preserved_child_after_worker_restart": True,
                      "parent_revision": 1, "child_revision": 1, "child_output": 314}))


if __name__ == "__main__":
    main()
