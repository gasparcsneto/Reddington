"""Health that says why it is degraded, analytics that count each call, and a checkpoint node
that stores what a run carries."""
import json
import sqlite3
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from stand_in_model import serving
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, step, wait_run

RETRY = {"max_retries": 0, "backoff_ms": 10}
KEY = "Bearer abcdefghijklmnopqrstuvwxyz012345"


def health_says_why(binary, tmp):
    database = Path(tmp) / "health.sqlite"
    # The server takes requests and no worker runs steps.
    with launch(binary, database, worker_mode="external") as base:
        idle = call(base, "/api/system/health")
        assert idle["status"] == "ok" and idle["issues"] == [], idle
        call(base, "/api/workflows", method="POST", status=201, payload={"expected_revision": None, "workflow": chain(
            "p72-waits", [{"id": "mark", "kind": "set", "fields": {"marked": True}}])})
        run_id = call(base, "/api/runs", method="POST", status=202, payload={"workflow_id": "p72-waits", "input": {}})["run_id"]
        waiting = call(base, "/api/system/health")
        # Work is waiting and nothing can take it: the status used to stay "ok".
        assert waiting["status"] == "degraded", waiting
        assert any("no worker is alive" in issue and "waiting to run" in issue for issue in waiting["issues"]), waiting["issues"]
        with launch(binary, database, command=("worker",), worker_mode="external"):
            assert wait_run(base, run_id)["state"] == "succeeded"
            deadline = time.time() + 10
            while time.time() < deadline:
                again = call(base, "/api/system/health")
                if again["status"] == "ok":
                    break
                time.sleep(0.2)
            assert again["status"] == "ok" and again["issues"] == [], again


def analytics_count_each_call(base, model):
    for name in ("p72-a", "p72-b"):
        call(base, "/api/model-providers", method="POST", status=201, payload={
            "id": name, "name": name, "kind": "openai_compatible", "classification": "standard",
            "locality": "local", "model_id": "stand-in", "base_url": model, "enabled": True})
    health = call(base, "/api/system/health")
    assert health["providers"]["callable"] >= 2 and health["providers"]["callable"] <= health["providers"]["total"], health["providers"]
    arena = {"id": "arena", "kind": "compare", "retry": RETRY, "compare": {
        "prompt": "Answer briefly.", "strategy": "fastest",
        "candidates": [{"id": "first", "provider_id": "p72-a"}, {"id": "second", "provider_id": "p72-b"}]}}
    call(base, "/api/workflows", method="POST", status=201,
         payload={"expected_revision": None, "workflow": chain("p72-compare", [arena])})
    for _ in range(3):
        assert run_to_end(base, "p72-compare", {"prompt": "hello"})["state"] == "succeeded"
    # A branch that is not taken: its node does not run.
    branch = chain("p72-branch", [
        {"id": "big", "kind": "condition", "predicate": {"op": "gt", "path": ["total"], "value": 10}},
        {"id": "yes", "kind": "set", "fields": {"big": True}},
        {"id": "no", "kind": "wait", "wait_ms": 1},
    ])
    branch["edges"] = [
        {"from": "start", "from_port": "main", "to": "big", "to_port": "main"},
        {"from": "big", "from_port": "true", "to": "yes", "to_port": "main"},
        {"from": "big", "from_port": "false", "to": "no", "to_port": "main"},
    ]
    call(base, "/api/workflows", method="POST", status=201, payload={"expected_revision": None, "workflow": branch})
    for _ in range(2):
        run = run_to_end(base, "p72-branch", {"total": 50})
        assert run["state"] == "succeeded" and step(run, "no")["state"] == "skipped", run
    summary = call(base, "/api/analytics/summary")
    providers = {item["provider_id"]: item for item in summary["providers"]}
    # Three comparisons of two candidates are three calls each. One used to count once and the
    # winner three times, with the time all candidates took together.
    assert providers["p72-a"]["invocations"] == 3 and providers["p72-b"]["invocations"] == 3, providers
    assert providers["p72-a"]["arena_wins"] + providers["p72-b"]["arena_wins"] == 3, providers
    kinds = {item["kind"]: item for item in summary["node_kinds"]}
    assert kinds["compare"]["invocations"] == 3, kinds
    # The wait node was skipped in both runs: it was never invoked.
    assert "wait" not in kinds, kinds
    assert kinds["condition"]["invocations"] == 2 and kinds["set"]["invocations"] == 2, kinds


def publishing_keeps_to_its_workspace(base):
    ghost = chain("p72-ghost", [{"id": "mark", "kind": "set", "fields": {"marked": True}}])
    # A workspace that does not exist: nothing is stored. The workflow used to be saved in the
    # default workspace while the request answered "not found".
    call(base, "/api/workflows?workspace_id=nowhere", method="POST", status=404,
         payload={"expected_revision": None, "workflow": ghost})
    assert "p72-ghost" not in [item["id"] for item in call(base, "/api/workflows")]
    call(base, "/api/workflows/p72-ghost", status=404)
    # A later revision saved from another workspace leaves the audit history with the workflow.
    call(base, "/api/workspaces", method="POST", status=201, payload={"id": "p72-side", "name": "Side"})
    call(base, "/api/workflows", method="POST", status=201, payload={"expected_revision": None, "workflow": ghost})
    ghost["name"] = "Renamed"
    call(base, "/api/workflows?workspace_id=p72-side", method="POST", status=201,
         payload={"expected_revision": 1, "workflow": ghost})
    assert "p72-ghost" in [item["id"] for item in call(base, "/api/workflows")]
    assert "p72-ghost" not in [item["id"] for item in call(base, "/api/workflows?workspace_id=p72-side")]
    here = [event for event in call(base, "/api/audit")["events"] if event.get("entity_id") == "p72-ghost"]
    there = [event for event in call(base, "/api/audit?workspace_id=p72-side")["events"] if event.get("entity_id") == "p72-ghost"]
    assert len(here) >= 2 and not there, (len(here), len(there))


def held_labels(database):
    """How many checkpoints there are, how many the node made, and whether one made by a person is still there."""
    with sqlite3.connect(f"file:{database}?mode=ro", uri=True) as connection:
        return connection.execute(
            "SELECT COUNT(*), SUM(label='every run'), SUM(label='kept 100') FROM session_checkpoints").fetchone()


def checkpoint_keeps_what_a_run_carries(base, database):
    save = {"id": "save", "kind": "checkpoint", "retry": RETRY, "checkpoint": {"label": "every run", "action": "save"}}
    call(base, "/api/workflows", method="POST", status=201,
         payload={"expected_revision": None, "workflow": chain("p72-ckpt", [save])})
    long_prompt = "é" * 3_000 + " then send " + KEY + "\r\n" + "x" * 3_000
    run = run_to_end(base, "p72-ckpt", {"prompt": long_prompt, "note": f"use {KEY}"})
    # A prompt longer than a summary holds, with a line break and a key in it, used to fail the step.
    assert run["state"] == "succeeded" and step(run, "save")["output"]["checkpoint_saved"] is True, run
    first = step(run, "save")["output"]["checkpoint_id"]
    stored = call(base, f"/api/checkpoints/{first}")
    assert len(stored["chat_summary"].encode()) <= 4_096 and stored["chat_summary"].startswith("ééé"), stored["chat_summary"][:40]
    assert "abcdefghijklmnopqrstuvwxyz012345" not in json.dumps(stored), "a key is in the checkpoint"

    # Fill what the instance allows.
    held = len(call(base, "/api/checkpoints"))
    while held < 512:
        call(base, "/api/checkpoints", method="POST", status=201, payload={
            "label": f"kept {held}", "permission_mode": "manual", "state": {"n": held}})
        held += 1
    call(base, "/api/checkpoints", method="POST", status=429, payload={
        "label": "one too many", "permission_mode": "manual", "state": {}})
    # At the limit the node replaces the oldest checkpoint it made itself. Every run used to fail from here on.
    full = run_to_end(base, "p72-ckpt", {"prompt": "again"})
    output = step(full, "save")["output"]
    assert full["state"] == "succeeded" and output["checkpoint_replaced"] == first, output
    call(base, f"/api/checkpoints/{first}", status=404)
    assert held_labels(database) == (512, 1, 1), held_labels(database)
    # A node with nothing of its own to replace takes nobody else's checkpoint.
    other = {"id": "other", "kind": "checkpoint", "retry": RETRY, "checkpoint": {"label": "newcomer", "action": "save"}}
    call(base, "/api/workflows", method="POST", status=201,
         payload={"expected_revision": None, "workflow": chain("p72-ckpt-new", [other])})
    assert run_to_end(base, "p72-ckpt-new", {"prompt": "no room"})["state"] == "dead_letter"
    assert held_labels(database) == (512, 1, 1), held_labels(database)
    # The run keeps the input it was given, as given. No checkpoint holds the key.
    with sqlite3.connect(f"file:{database}?mode=ro", uri=True) as connection:
        rows = connection.execute("SELECT state, variables, chat_summary FROM session_checkpoints").fetchall()
    assert "abcdefghijklmnopqrstuvwxyz012345" not in json.dumps(rows), "a key is in a stored checkpoint"


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        health_says_why(binary, tmp)
        database = Path(tmp) / "counts.sqlite"
        with serving() as model, launch(binary, database) as base:
            analytics_count_each_call(base, model)
            publishing_keeps_to_its_workspace(base)
            checkpoint_keeps_what_a_run_carries(base, database)
    print(json.dumps({"studio_phase72_health_and_counts": "passed"}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
