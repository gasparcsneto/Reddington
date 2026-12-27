"""A run that stops after one node: the node and what leads to it run, the
rest hands on without running (no side effects), and what the run, the
timeline, a replay and the CLI say about it."""

import json
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save, step, wait_run


def alert(node_id, title):
    return {"id": node_id, "kind": "notify",
            "notify": {"channel": "in_app", "title": title, "message": "order {{order}}", "severity": "info"}}


def edge(source, target, port="main", to_port="main"):
    return {"from": source, "from_port": port, "to": target, "to_port": to_port}


def workflow(workflow_id):
    """start -> first -> told -> check -> yes / no -> both -> last, and start -> side."""
    return {
        "schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "first", "kind": "set", "fields": {"stage": "first"}},
            alert("told", "reached told"),
            {"id": "check", "kind": "condition", "predicate": {"op": "exists", "path": ["order"]}},
            alert("yes", "reached yes"),
            {"id": "no", "kind": "set", "fields": {"stage": "no"}},
            {"id": "both", "kind": "join", "inputs": ["left", "right"]},
            alert("last", "reached last"),
            alert("side", "reached side"),
        ],
        "edges": [edge("start", "first"), edge("first", "told"), edge("told", "check"),
                  edge("check", "yes", "true"), edge("check", "no", "false"),
                  edge("yes", "both", to_port="left"), edge("no", "both", to_port="right"),
                  edge("both", "last"), edge("start", "side")],
    }


def start(base, workflow_id, payload, stop_after=None, status=202, **more):
    body = {"workflow_id": workflow_id, "input": payload, **more}
    if stop_after is not None:
        body["stop_after"] = stop_after
    return call(base, "/api/runs", method="POST", status=status, payload=body)


def titles(base):
    listed = call(base, "/api/notifications?workspace_id=default")
    return sorted(item["title"] for item in listed["notifications"])


def not_run(run):
    return sorted(item["node_id"] for item in run["steps"] if item.get("not_run"))


def check_stops_after_the_node(base):
    save(base, workflow("p82-flow"))
    assert titles(base) == []

    # Up to the first node: nothing after it or beside it runs, so no alert is written.
    run = wait_run(base, start(base, "p82-flow", {"order": 7}, "first")["run_id"])
    assert run["state"] == "succeeded" and run["stop_after"] == "first", run
    assert step(run, "first")["output"]["stage"] == "first" and "not_run" not in step(run, "first")
    assert not_run(run) == ["last", "side", "told", "yes"], run["steps"]
    # A condition and a join have nothing single to hand on: they still decide.
    assert step(run, "check")["state"] == "succeeded" and step(run, "no")["state"] == "skipped", run["steps"]
    assert titles(base) == [], titles(base)
    # What the run produced is the node's own output.
    assert list(run["output"]) == ["first"] and run["output"]["first"]["stage"] == "first", run["output"]

    kinds = [(event["kind"], event["node_id"]) for event in call(base, f"/api/runs/{run['id']}/events")]
    assert ("run.stop_after", "first") in kinds and ("step.not_run", "told") in kinds, kinds
    assert not any(kind == "step.claimed" and node in ("told", "yes", "last", "side") for kind, node in kinds), kinds
    assert not any(kind == "step.not_run" and node in ("start", "first") for kind, node in kinds), kinds

    timeline = call(base, f"/api/runs/{run['id']}/timeline")
    flagged = sorted(item["node_id"] for item in timeline["steps"] if item.get("not_run"))
    assert flagged == ["last", "side", "told", "yes"], timeline["steps"]
    telemetry = call(base, f"/api/runs/{run['id']}/telemetry")
    status = {node["node_id"]: node["status"] for node in telemetry["nodes"]}
    assert status["first"] == "ok" and status["told"] == "skipped" and status["last"] == "skipped", status

    # Up to a node further on: the alerts on the way are written, the others are not.
    run = wait_run(base, start(base, "p82-flow", {"order": 7}, "yes")["run_id"])
    assert run["state"] == "succeeded" and not_run(run) == ["last", "side"], run["steps"]
    assert titles(base) == ["reached told", "reached yes"], titles(base)

    # Up to the last node of one branch still leaves the other branch alone.
    run = wait_run(base, start(base, "p82-flow", {"order": 7}, "last")["run_id"])
    assert not_run(run) == ["side"], run["steps"]
    assert titles(base).count("reached last") == 1 and "reached side" not in titles(base), titles(base)

    # Without stop_after everything runs, as before, and says nothing about it.
    run = run_to_end(base, "p82-flow", {"order": 7})
    assert run["state"] == "succeeded" and "stop_after" not in run and not_run(run) == [], run
    assert "reached side" in titles(base)
    assert set(run["output"]) == {"last", "side"}, run["output"]
    return run


def check_replay_and_refusals(base):
    before = len(titles(base))
    source = wait_run(base, start(base, "p82-flow", {"order": 9}, "first")["run_id"])
    replay = call(base, f"/api/runs/{source['id']}/replay", method="POST", status=202, payload={})
    replayed = wait_run(base, replay["run_id"])
    # A replay runs what its source ran, and no more.
    assert replayed["stop_after"] == "first" and replayed["replay_of"] == source["id"], replayed
    assert not_run(replayed) == ["last", "side", "told", "yes"] and len(titles(base)) == before, titles(base)

    refused = start(base, "p82-flow", {"order": 1}, "absent", status=400)
    assert "`absent`, which is not a node of this workflow" in refused["message"], refused
    start(base, "p82-flow", {"order": 1}, "", status=400)
    # One idempotency key is one request: the same key with another stop is refused.
    first = start(base, "p82-flow", {"order": 2}, "first", idempotency_key="p82-key")
    again = start(base, "p82-flow", {"order": 2}, "first", status=200, idempotency_key="p82-key")
    assert again["run_id"] == first["run_id"] and again["reused"] is True, again
    start(base, "p82-flow", {"order": 2}, "told", status=409, idempotency_key="p82-key")
    start(base, "p82-flow", {"order": 2}, None, status=409, idempotency_key="p82-key")
    wait_run(base, first["run_id"])


def check_deactivated_and_plan(base):
    flow = workflow("p82-mixed")
    flow["schema_version"] = 31
    next(node for node in flow["nodes"] if node["id"] == "first")["disabled"] = True
    next(node for node in flow["nodes"] if node["id"] == "told")["permission_mode"] = "plan"
    save(base, flow)
    before = len(titles(base))
    run = wait_run(base, start(base, "p82-mixed", {"order": 3}, "told")["run_id"])
    assert run["state"] == "succeeded", run
    # Inside the scope a node keeps its own rules: deactivated is handed on, plan mode is planned.
    kinds = [(event["kind"], event["node_id"]) for event in call(base, f"/api/runs/{run['id']}/events")]
    assert ("step.deactivated", "first") in kinds and ("step.planned", "told") in kinds, kinds
    assert not_run(run) == ["last", "side", "yes"] and len(titles(base)) == before, (run["steps"], titles(base))


def failing(workflow_id, with_fetch=True):
    """start -> fetch (fails) -> after, and start -> side; `after` and `side` write an alert."""
    fetch = {"id": "fetch", "kind": "http",
             "http": {"method": "GET", "url": "http://127.0.0.1:1/p82", "timeout_ms": 1500, "allow_private_hosts": True}}
    middle = fetch if with_fetch else {"id": "fetched", "kind": "set", "fields": {"stage": "fetched"}}
    return {"schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
            "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}}, middle,
                      alert("after", "reached after"), alert("side", "failing side")],
            "edges": [edge("start", middle["id"]), edge(middle["id"], "after"), edge("start", "side")]}


def check_dead_letter_replay(base):
    save(base, failing("p82-fails"))
    before = titles(base)
    failed = wait_run(base, start(base, "p82-fails", {"order": 4}, "fetch")["run_id"])
    assert failed["state"] == "dead_letter" and failed["stop_after"] == "fetch", failed
    listing = call(base, "/api/dlq?status=open&workspace_id=default")
    entry = next(item for item in listing["entries"] if item["run_id"] == failed["id"])
    # Replaying the failed run runs no more than it was asked for: `side` stays not run.
    for from_failed_node in (False, True):
        replay = call(base, f"/api/dlq/{entry['id']}/replay", method="POST",
                      payload={"from_failed_node": from_failed_node})
        again = wait_run(base, replay["run_id"])
        assert again["stop_after"] == "fetch" and "side" in not_run(again), again
    assert titles(base) == before, titles(base)
    # The replay uses the workflow as it is now: without the node, it is refused with the reason.
    call(base, "/api/workflows", method="POST", status=201,
         payload={"workflow": failing("p82-fails", with_fetch=False), "expected_revision": 1})
    refused = call(base, f"/api/dlq/{entry['id']}/replay", method="POST", status=409,
                   payload={"from_failed_node": False})
    assert "stopped after `fetch`, which the workflow no longer has" in refused["message"], refused
    assert titles(base) == before, titles(base)


def check_cli(binary, db):
    def cli(*arguments, code=0):
        done = subprocess.run([str(binary), "run", *arguments], capture_output=True, text=True, timeout=60,
                              env={**os.environ, "REDDINGTON_DB": str(db)})
        assert done.returncode == code, (arguments, done.returncode, done.stdout, done.stderr)
        return done

    done = cli("--workflow", "p82-flow", "--input", '{"order": 5}', "--stop-after", "first")
    view = json.loads(done.stdout)
    assert view["state"] == "succeeded" and view["stop_after"] == "first", view
    assert sorted(item["node_id"] for item in view["steps"] if item.get("not_run")) == ["last", "side", "told", "yes"]
    assert "not a node of this workflow" in cli("--workflow", "p82-flow", "--stop-after", "absent", code=64).stderr
    assert "--stop-after takes the id of a node" in cli("--workflow", "p82-flow", "--stop-after", "a b", code=64).stderr
    cli("--workflow", "p82-flow", "--stop-after", "first", "--stop-after", "told", code=64)


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        db = Path(tmp) / "phase82.sqlite"
        with launch(binary, db) as base:
            check_stops_after_the_node(base)
            check_replay_and_refusals(base)
            check_deactivated_and_plan(base)
            check_dead_letter_replay(base)
        check_cli(binary, db)
    print("phase 82 run up to node smoke passed")


if __name__ == "__main__":
    main()
