"""Deactivated nodes: kept in the workflow, skipped by a run, and what the
converter and the preflight make of them."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, max_schema, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step


def fields(node_id, off=False, **extra):
    node = {"id": node_id, "kind": "set", "fields": {node_id: True}, **extra}
    if off:
        node["disabled"] = True
    return node


def check_skipped(base):
    # A deactivated node hands on what it received: neither of these runs, and
    # the request of the second would fail if it were sent.
    dead = {"id": "call", "kind": "http", "disabled": True,
            "http": {"method": "GET", "url": "http://127.0.0.1:1/never-called"}}
    save(base, chain("p77-skip", [fields("first"), fields("off", off=True), dead, fields("last")], schema=31))
    run = run_to_end(base, "p77-skip", {"n": 1})
    assert run["state"] == "succeeded", run
    received = step(run, "first")["output"]
    assert received["first"] is True and received["n"] == 1
    assert step(run, "off")["output"] == received and step(run, "call")["output"] == received, run["steps"]
    last = step(run, "last")["output"]
    assert last["last"] is True and "off" not in last and "status" not in last, last
    timeline = {item["node_id"]: item for item in call(base, f"/api/runs/{run['id']}/timeline")["steps"]}
    assert timeline["off"]["deactivated"] is True and timeline["call"]["deactivated"] is True, timeline
    assert "deactivated" not in timeline["first"] and "deactivated" not in timeline["last"], timeline
    events = call(base, f"/api/runs/{run['id']}/events")
    kinds = {(event.get("node_id"), event["kind"]) for event in events}
    assert ("off", "step.deactivated") in kinds and ("call", "step.deactivated") in kinds, kinds
    assert ("call", "step.claimed") not in kinds, kinds

    # Switched back on in a later revision, the node runs.
    current = call(base, "/api/workflows/p77-skip")
    revision = current.get("revision") or current.get("workflow", {}).get("revision")
    again = chain("p77-skip", [fields("first"), fields("off"), fields("last")], schema=31)
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": again, "expected_revision": revision})
    assert step(run_to_end(base, "p77-skip", {"n": 1}), "last")["output"]["off"] is True


def check_before_plans_pins_and_approvals(base):
    # Deactivated comes first: the node is not planned, its pinned output is
    # not used and nobody is asked to approve it.
    planned = fields("planned", off=True, permission_mode="plan")
    pinned = fields("pinned", off=True, pin_enabled=True, pinned_output={"mock": 1})
    asked = {"id": "asked", "kind": "http", "disabled": True, "permission_mode": "manual",
             "http": {"method": "POST", "url": "http://127.0.0.1:1/never-called"}}
    save(base, chain("p77-first", [planned, pinned, asked, fields("end")], schema=31))
    run = run_to_end(base, "p77-first", {"n": 2})
    assert run["state"] == "succeeded", run
    for node_id in ("planned", "pinned", "asked"):
        output = step(run, node_id)["output"]
        assert output == step(run, "start")["output"], (node_id, output)
    assert step(run, "end")["output"]["end"] is True
    # The node after a deactivated one is still planned when it asks to be.
    save(base, chain("p77-plan", [fields("off", off=True), fields("shown", permission_mode="plan")], schema=31))
    run = run_to_end(base, "p77-plan", {"n": 3})
    assert "planned" not in step(run, "off")["output"] and step(run, "shown")["output"]["planned"] is True, run["steps"]


def check_ends_and_branches(base):
    # Deactivated at the end of a branch, and after a condition.
    check = {"id": "check", "kind": "condition", "predicate": {"op": "exists", "path": ["n"]}}
    workflow = chain("p77-branch", [check], schema=31)
    workflow["nodes"] += [fields("yes", off=True), fields("after"), fields("no")]
    workflow["edges"] += [
        {"from": "check", "from_port": "true", "to": "yes", "to_port": "main"},
        {"from": "yes", "from_port": "main", "to": "after", "to_port": "main"},
        {"from": "check", "from_port": "false", "to": "no", "to_port": "main"},
    ]
    save(base, workflow)
    run = run_to_end(base, "p77-branch", {"n": 4})
    assert run["state"] == "succeeded", run
    assert "yes" not in step(run, "after")["output"] and step(run, "after")["output"]["after"] is True
    assert step(run, "no")["state"] == "skipped", step(run, "no")
    save(base, chain("p77-leaf", [fields("only", off=True)], schema=31))
    run = run_to_end(base, "p77-leaf", {"kept": "as sent"})
    assert run["state"] == "succeeded" and step(run, "only")["output"]["kept"] == "as sent", run


def check_refusals(base):
    older = save(base, chain("p77-older", [fields("off", off=True)], schema=30), status=400)
    assert "schema_version 31" in older["message"], older
    root = chain("p77-root", [fields("a")], schema=31)
    root["nodes"][0]["disabled"] = True
    assert "cannot be deactivated" in save(base, root, status=400)["message"]
    check = {"id": "check", "kind": "condition", "disabled": True, "predicate": {"op": "exists", "path": ["n"]}}
    choice = chain("p77-choice", [check], schema=31)
    choice["nodes"] += [fields("yes"), fields("no")]
    choice["edges"] += [{"from": "check", "from_port": "true", "to": "yes", "to_port": "main"},
                        {"from": "check", "from_port": "false", "to": "no", "to_port": "main"}]
    assert "cannot be deactivated" in save(base, choice, status=400)["message"]
    # Nothing changes for a document that deactivates nothing.
    save(base, chain("p77-plain", [fields("a")], schema=26))
    assert step(run_to_end(base, "p77-plain", {}), "a")["output"]["a"] is True


def check_preflight(base):
    ask = {"id": "ask", "kind": "llm", "disabled": True,
           "model": {"provider_id": "no-such-provider", "prompt": "hi", "output_field": "reply"}}
    workflow = chain("p77-check", [ask], schema=31)
    report = call(base, "/api/workflows/preflight", method="POST", payload={"workspace_id": "default", "graph": workflow})
    assert not any(item["code"] == "missing_provider" for item in report["checks"]), report
    workflow["nodes"][1].pop("disabled")
    report = call(base, "/api/workflows/preflight", method="POST", payload={"workspace_id": "default", "graph": workflow})
    assert any(item["code"] == "missing_provider" and item["node_id"] == "ask" for item in report["checks"]), report


def check_converter(base):
    export = {"name": "From n8n", "nodes": [
        {"name": "Start", "type": "n8n-nodes-base.manualTrigger", "typeVersion": 1, "position": [0, 0], "parameters": {}},
        {"name": "Mark", "type": "n8n-nodes-base.set", "typeVersion": 3.4, "position": [200, 0], "disabled": True,
         "parameters": {"assignments": {"assignments": [{"name": "marked", "value": "yes", "type": "string"}]}}},
        {"name": "Done", "type": "n8n-nodes-base.set", "typeVersion": 3.4, "position": [400, 0],
         "parameters": {"assignments": {"assignments": [{"name": "done", "value": "yes", "type": "string"}]}}},
    ], "connections": {"Start": {"main": [[{"node": "Mark", "type": "main", "index": 0}]]},
                       "Mark": {"main": [[{"node": "Done", "type": "main", "index": 0}]]}}}
    converted = call(base, "/api/integrations/n8n/convert", method="POST",
                     payload={"workflow": export, "workflow_id": "p77-n8n", "save": True})
    assert converted["report"]["valid"] is True and converted["workflow"]["schema_version"] == 31, converted["report"]
    mark = next(node for node in converted["workflow"]["nodes"] if node["id"] == "mark")
    assert mark["disabled"] is True, mark
    # A converted workflow is saved in plan mode; given full access, it runs and skips the node.
    live = {**converted["workflow"], "id": "p77-n8n-live", "permission_mode": "full_access"}
    save(base, live)
    run = run_to_end(base, "p77-n8n-live", {})
    assert run["state"] == "succeeded", run
    done = step(run, "done")["output"]
    assert done["done"] == "yes" and "marked" not in done, done


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        with launch(binary, Path(tmp) / "phase77.sqlite") as base:
            check_skipped(base)
            check_before_plans_pins_and_approvals(base)
            check_ends_and_branches(base)
            check_refusals(base)
            check_preflight(base)
            check_converter(base)
            health = call(base, "/api/system/health")
            assert health["schema_version"] == max_schema() == 31, health["schema_version"]
    print("phase 77 node state smoke passed")


if __name__ == "__main__":
    main()
