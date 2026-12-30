"""Error outputs preserve the failed stage's payload after a Set is expanded."""

import json
import os
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save, step


def convert(base, name, literal):
    def node(key, fields, **extra):
        return {"name": key, "type": "n8n-nodes-base.set", **extra, "parameters": {
            "assignments": {"assignments": [
                {"name": field, "type": "string", "value": value} for field, value in fields
            ]}
        }}

    result = call(base, "/api/integrations/n8n/convert", method="POST", payload={
        "save": True, "workflow": {
            "name": name,
            "nodes": [
                {"name": "Start", "type": "n8n-nodes-base.manualTrigger", "parameters": {}},
                node("Mark", [("literal", literal), ("copied", "={{ $json.big }}")],
                     onError="continueErrorOutput"),
                node("Ordinary", [("outcome", "ordinary")]),
                node("Recover", [("outcome", "recovered")]),
            ],
            "connections": {
                "Start": {"main": [[{"node": "Mark", "index": 0}]]},
                "Mark": {"main": [[{"node": "Ordinary", "index": 0}], [{"node": "Recover", "index": 0}]]},
            },
        },
    })
    flow, saved = result["workflow"], result["saved"]
    bridge, = (item for item in flow["nodes"] if item.get("join_first_produced"))
    members = {edge["from"] for edge in flow["edges"] if edge["to"] == bridge["id"]}
    assert result["report"]["valid"] and members == {"mark", "mark-2"}, result["report"]
    for member in members:
        assert next(node for node in flow["nodes"] if node["id"] == member)["on_error"] == "route_error"
    key = saved["workflow_id"]
    call(base, f"/api/workflows/{key}/permission-mode", method="PUT",
         payload={"permission_mode": "auto", "expected_revision": saved["revision"]})
    return key, bridge["id"]


def verify_recovery(run, failed, bridge):
    assert run["state"] == "succeeded", run["state"]
    selected = step(run, failed)
    assert selected["failure"] and selected["output"]["routed_port"] == "error", selected["failure"]
    assert step(run, "ordinary")["state"] == "skipped"
    recovered = run["output"]["recover"]
    assert recovered["outcome"] == "recovered" and recovered["error"] is True
    assert recovered["routed_port"] == "error"
    assert step(run, bridge)["output"] == selected["output"]


def browser(base):
    def edge(source, dest, port="main"):
        return {"from": source, "from_port": "main", "to": dest, "to_port": port}

    save(base, {
        "id": "join-first-browser", "name": "Join first browser", "schema_version": 31,
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"},
             "position": {"x": 100, "y": 225}},
            {"id": "a", "kind": "set", "fields": {"picked": "a"}, "position": {"x": 330, "y": 105}},
            {"id": "b", "kind": "set", "fields": {"picked": "b"}, "position": {"x": 330, "y": 345}},
            {"id": "join", "kind": "join", "inputs": ["a", "b"], "position": {"x": 560, "y": 225}},
        ],
        "edges": [edge("start", "a"), edge("start", "b"), edge("a", "join", "a"), edge("b", "join", "b")],
    })
    script = Path(__file__).parent / "e2e" / "phase209_join_output.cjs"
    subprocess.run(["node", str(script)], check=True, timeout=100,
                   env={**os.environ, "REDDINGTON_PHASE209_BASE": base})
    result = run_to_end(base, "join-first-browser", {})
    assert result["output"]["join"]["picked"] == "a", result


if __name__ == "__main__":
    with TemporaryDirectory() as folder:
        with launch(test_binary(), Path(folder) / "error-routes.sqlite") as base:
            if "--browser" in sys.argv:
                browser(base)
                print(json.dumps({"studio_phase209_expanded_errors_browser": "passed"}))
                sys.exit()
            early, early_bridge = convert(base, "First Stage Failure", "x" * 31_000)
            first = run_to_end(base, early, {"big": "p" * 40_000})
            verify_recovery(first, "mark", early_bridge)
            assert step(first, "mark-2")["state"] == "skipped"

            late, late_bridge = convert(base, "Second Stage Failure", "small")
            second = run_to_end(base, late, {"big": "p" * 40_000})
            verify_recovery(second, "mark-2", late_bridge)
            assert step(second, "mark")["failure"] is None

            successful = run_to_end(base, late, {"big": "small"})
            assert successful["output"]["ordinary"]["outcome"] == "ordinary"
            assert step(successful, late_bridge)["state"] == "skipped"
            assert step(successful, "recover")["state"] == "skipped"
    print(json.dumps({"studio_phase209_expanded_errors": "passed"}))
