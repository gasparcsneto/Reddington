"""An expanded import keeps item settings, error ports and lineage."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save, step
from studio_phase208_item_import_smoke import source


def imported_template(base):
    exported = source("Item Template Route", template=True)
    exported["nodes"][1]["onError"] = "continueErrorOutput"
    exported["nodes"].extend([
        {"name": "Keep", "type": "n8n-nodes-base.set", "parameters": {
            "assignments": {"assignments": [{"name": "status", "type": "string", "value": "kept"}]},
        }},
        {"name": "Recover", "type": "n8n-nodes-base.set", "parameters": {
            "assignments": {"assignments": [{"name": "status", "type": "string", "value": "recovered"}]},
        }},
    ])
    exported["connections"]["Mark"] = {"main": [[{"node": "Keep"}], [{"node": "Recover"}]]}
    imported = call(base, "/api/integrations/n8n/convert", method="POST",
                    payload={"workflow": exported, "save": True})
    flow, saved = imported["workflow"], imported["saved"]
    assert flow["permission_mode"] == "plan" and flow["item_mode"], imported["report"]
    nodes = {node["id"]: node for node in flow["nodes"]}
    assert nodes["mark"]["execute_once"] and "always_output_data" not in nodes["mark"]
    assert nodes["mark-2"]["always_output_data"] and "execute_once" not in nodes["mark-2"]
    collector, = (node for node in nodes.values() if node["kind"] == "join")
    assert not collector.get("join_first_produced"), collector
    key = saved["workflow_id"]
    call(base, f"/api/workflows/{key}/permission-mode", method="PUT",
         payload={"permission_mode": "auto", "expected_revision": saved["revision"]})
    return key


def exercise(base):
    key = imported_template(base)
    normal = run_to_end(base, key, {"items": [{"n": "first"}, {"n": "last"}]})
    converted, = step(normal, "mark-2")["output"]["items"]
    assert converted["json"]["formula"] == "first", converted
    assert converted["paired"] == [{"node": "mark", "port": "main", "index": 0}], converted
    assert step(normal, "recover")["state"] == "skipped"
    assert normal["output"]["keep"]["items"][0]["json"]["status"] == "kept"

    empty = run_to_end(base, key, {"items": []})
    assert step(empty, "mark-2")["output"]["items"] == [{"json": {}, "paired": []}], empty

    rejected = run_to_end(base, key, {"items": [{"n": "x" * 40_000}, {"n": "unused"}]})
    assert rejected["state"] == "succeeded" and step(rejected, "keep")["state"] == "skipped"
    recovered, = rejected["output"]["recover"]["items"]
    assert recovered["json"]["error"] is True and recovered["json"]["status"] == "recovered"

    flow = {
        "id": "unsafe-item-transform", "name": "Unsupported item transform", "schema_version": 32,
        "item_mode": True,
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "respond", "kind": "transform",
             "transform": {"operation": "respond", "status_code": 200, "template": "ok"}},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "respond", "to_port": "main"}],
    }
    save(base, flow, status=400)


if __name__ == "__main__":
    with TemporaryDirectory() as folder:
        with launch(test_binary(), Path(folder) / "item-templates.sqlite") as base:
            exercise(base)
    print(json.dumps({"studio_phase210_item_template": "passed"}))
