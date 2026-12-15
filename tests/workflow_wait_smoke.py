"""Exercise timed waits across HTTP, stopped workers and a reopened database."""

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
INPUT = {"number": 1.0, "payload": {"source": "checkpoint"}}


def utc_ms():
    return time_ns() // 1_000_000


def until_sleeping(base, operator, run_id):
    limit = monotonic() + 8
    while monotonic() < limit:
        run = call(base, f"/api/runs/{run_id}", token=operator)
        steps = {step["node_id"]: step for step in run["steps"]}
        if steps["timer"]["state"] == "sleeping":
            assert (run["state"], steps["next"]["state"]) == ("running", "waiting")
            assert (steps["timer"]["attempt"], steps["timer"]["timer_state"]) == (1, "pending")
            return steps["timer"]["wake_ms"]
        sleep(0.02)
    raise AssertionError("independent worker did not arm the wait")


def events(base, operator, run_id):
    return call(base, f"/api/runs/{run_id}/events", token=operator)


def verify(base, operator, run_id, deadline):
    run = wait_run(base, operator, run_id)
    assert run["revision"] == 1 and run["state"] == "succeeded"
    assert run["output"] == {"next": INPUT | {"complete": True}}
    assert type(run["output"]["next"]["number"]) is float
    stream = events(base, operator, run_id)
    timing = {event["kind"]: event for event in stream if "wake_ms" in event}
    assert set(timing) == {"step.wait_armed", "step.wait_elapsed"}
    assert [event["kind"] for event in stream if event["node_id"] == "timer"] == [
        "step.claimed", "step.wait_armed", "step.wait_elapsed", "step.succeeded",
    ]
    assert timing["step.wait_armed"]["wake_ms"] == timing["step.wait_elapsed"]["wake_ms"] == deadline
    assert timing["step.wait_armed"]["time_ms"] + DURATION_MS == deadline
    assert timing["step.wait_elapsed"]["time_ms"] >= deadline
    assert timing["step.wait_elapsed"]["worker"] is None
    return run


def main():
    with TemporaryDirectory(prefix="reddington-wait-") as directory, patch.dict(os.environ):
        root = Path(directory)
        database, authority = root / "workflow.sqlite", root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        for key in ("REDDINGTON_ROUTINE_PROFILES", "REDDINGTON_WORKFLOW_SCHEDULER", "REDDINGTON_WORKFLOW_WEBHOOKS"):
            os.environ.pop(key, None)
        document = {
            "schema_version": 4, "id": "timed", "name": "Timed workflow",
            "nodes": [{"id": "start", "kind": "manual"},
                      {"id": "timer", "kind": "wait", "wait_ms": DURATION_MS},
                      {"id": "next", "kind": "set", "fields": {"complete": True}}],
            "edges": [{"from": "start", "from_port": "main", "to": "timer"},
                      {"from": "timer", "from_port": "main", "to": "next"}],
        }
        binary = test_binary()
        with launch(binary, database, worker_mode="external") as base:
            operator = signin(base, "operator", tokens["operator"])
            posted = call(base, "/api/workflows", token=operator, method="POST", status=201,
                          payload={"workflow": document})
            assert posted["workflow"] == document
            original = call(base, "/api/runs", token=operator, method="POST", status=202,
                            payload={"workflow_id": "timed", "revision": 1, "input": INPUT})["run_id"]
            with launch(binary, database, ("worker",), include_pid=True) as (_, first_pid):
                deadline = until_sleeping(base, operator, original)
            assert not any(event["kind"] == "step.wait_elapsed" for event in events(base, operator, original))
        while utc_ms() < deadline:
            sleep(0.02)
        with launch(binary, database, worker_mode="external") as base:
            operator = signin(base, "operator", tokens["operator"])
            assert until_sleeping(base, operator, original) == deadline
            restarted_at = monotonic()
            with launch(binary, database, ("worker",), include_pid=True) as (_, second_pid):
                assert second_pid != first_pid
                verify(base, operator, original, deadline)
                restart_to_observation_ms = round((monotonic() - restarted_at) * 1000)
                replay = call(base, f"/api/runs/{original}/replay", token=operator, method="POST",
                              status=202)["run_id"]
                replay_deadline = until_sleeping(base, operator, replay)
                assert replay_deadline > deadline
                assert verify(base, operator, replay, replay_deadline)["replay_of"] == original
                cancelled = call(base, f"/api/runs/{original}/replay", token=operator, method="POST",
                                 status=202)["run_id"]
                cancel_deadline = until_sleeping(base, operator, cancelled)
                call(base, f"/api/runs/{cancelled}/cancel", token=operator, method="POST")
                while utc_ms() <= cancel_deadline:
                    sleep(0.02)
                run = call(base, f"/api/runs/{cancelled}", token=operator)
                assert run["state"] == "cancelled" and not run["output"]
                assert next(step for step in run["steps"] if step["node_id"] == "timer")["timer_state"] == "cancelled"
                assert not any(event["kind"] == "step.wait_elapsed" for event in events(base, operator, cancelled))
    print(json.dumps({"workflow_wait": "passed", "duration_ms": DURATION_MS,
                      "one_restart_to_http_observation_ms": restart_to_observation_ms}))


if __name__ == "__main__":
    main()
