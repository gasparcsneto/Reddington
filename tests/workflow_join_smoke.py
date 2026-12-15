"""Qualify publication, fan-in and pinned replay across API and worker reopens."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from time import monotonic, sleep, time_ns
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from workflow_schedule_api_smoke import wait_run

DURATION_MS = 1_500
INPUT = {"value": 1.0, "nested": {"origin": "run"}}


def edge(source, target, port="main"):
    return {"from": source, "from_port": "main", "to": target, "to_port": port}


def document(duration, order):
    return {
        "schema_version": 5, "id": "joined", "name": "Timed fan-in",
        "nodes": [{"id": "start", "kind": "manual"},
                  {"id": "left", "kind": "set", "fields": {"branch": "left"}},
                  {"id": "right", "kind": "wait", "wait_ms": duration},
                  {"id": "join", "kind": "join", "inputs": order},
                  {"id": "end", "kind": "set", "fields": {"done": True}}],
        "edges": [edge("start", "left"), edge("start", "right"),
                  edge("left", "join", "first"), edge("right", "join", "second"),
                  edge("join", "end")],
    }


def sleeping(base, operator, run_id):
    limit = monotonic() + 8
    while monotonic() < limit:
        run = call(base, f"/api/runs/{run_id}", token=operator)
        steps = {step["node_id"]: step for step in run["steps"]}
        if steps["right"]["state"] == "sleeping":
            assert steps["join"]["state"] == "waiting" and steps["join"]["attempt"] == 0
            return steps["right"]["wake_ms"]
        sleep(0.02)
    raise AssertionError("worker did not arm the timed branch")


def verify(base, operator, run_id, deadline):
    run = wait_run(base, operator, run_id)
    assert run["revision"] == 1 and run["state"] == "succeeded"
    assert run["output"] == {"end": {"done": True, "inputs": [
        {"port": "second", "state": "produced", "value": INPUT},
        {"port": "first", "state": "produced", "value": INPUT | {"branch": "left"}},
    ]}}
    assert type(run["output"]["end"]["inputs"][0]["value"]["value"]) is float
    stream = call(base, f"/api/runs/{run_id}/events", token=operator)
    assert [event["kind"] for event in stream if event["node_id"] == "join"] == [
        "step.join_ready", "step.claimed", "step.succeeded",
    ]
    elapsed = next(event for event in stream if event["kind"] == "step.wait_elapsed")
    armed = next(event for event in stream if event["kind"] == "step.wait_armed")
    ready = next(event for event in stream if event["kind"] == "step.join_ready")
    assert armed["wake_ms"] == elapsed["wake_ms"] == deadline
    assert deadline - armed["time_ms"] == DURATION_MS
    assert elapsed["sequence"] < ready["sequence"]
    return run


def main():
    with TemporaryDirectory(prefix="reddington-join-") as directory, patch.dict(os.environ):
        root = Path(directory)
        database, authority = root / "workflow.sqlite", root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        for configuration in ("REDDINGTON_ROUTINE_PROFILES", "REDDINGTON_WORKFLOW_SCHEDULER", "REDDINGTON_WORKFLOW_WEBHOOKS"):
            os.environ.pop(configuration, None)
        binary = test_binary()
        with launch(binary, database, worker_mode="external") as base:
            operator = signin(base, "operator", tokens["operator"])
            spec = document(DURATION_MS, ["second", "first"])
            invalid = document(DURATION_MS, ["second", "first"])
            invalid["edges"][2].pop("to_port")
            call(base, "/api/workflows", token=operator, method="POST", status=400, payload={"workflow": invalid})
            stored = call(base, "/api/workflows", token=operator, method="POST", status=201, payload={"workflow": spec})
            assert stored["revision"] == 1 and stored["workflow"] == spec
            accepted = call(base, "/api/runs", token=operator, method="POST", status=202,
                            payload={"workflow_id": "joined", "revision": 1, "input": INPUT})
            original = accepted["run_id"]
            with launch(binary, database, ("worker",)):
                deadline = sleeping(base, operator, original)
        while time_ns() // 1_000_000 < deadline:
            sleep(0.02)
        with launch(binary, database, worker_mode="external") as base:
            operator = signin(base, "operator", tokens["operator"])
            assert sleeping(base, operator, original) == deadline
            updated = call(base, "/api/workflows", token=operator, method="POST", status=201,
                           payload={"workflow": document(60_000, ["first", "second"]), "expected_revision": 1})
            assert updated["revision"] == 2
            with launch(binary, database, ("worker",)), launch(binary, database, ("worker",)):
                assert verify(base, operator, original, deadline)["replay_of"] is None
                replay = call(base, f"/api/runs/{original}/replay", token=operator, method="POST",
                              status=202)["run_id"]
                replay_deadline = sleeping(base, operator, replay)
                assert replay_deadline > deadline
                assert verify(base, operator, replay, replay_deadline)["replay_of"] == original
    print(json.dumps({"workflow_join": "passed", "nonzero_timer_after_worker_reopen": True,
                      "pinned_revision": 1, "published_head": 2, "workers_on_resume": 2}))


if __name__ == "__main__":
    main()
