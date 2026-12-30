"""Preserve compatible item flags while keeping imported plans out of execution."""

import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save


def source(name, *, template=False):
    fields = [{"name": "marked", "type": "string", "value": "yes"}]
    if template:
        fields.append({"name": "formula", "type": "string", "value": "={{ $json.n }}"})
    return {
        "name": name,
        "nodes": [
            {"name": "Start", "type": "n8n-nodes-base.manualTrigger", "parameters": {}},
            {"name": "Mark", "type": "n8n-nodes-base.set",
             "parameters": {"assignments": {"assignments": fields}},
             "executeOnce": True, "alwaysOutputData": True},
        ],
        "connections": {"Start": {"main": [[{"node": "Mark", "type": "main", "index": 0}]]}},
    }


def imported(base, name, *, template=False):
    return call(base, "/api/integrations/n8n/convert", method="POST",
                payload={"workflow": source(name, template=template), "save": not template})


def plan_and_run(base, database):
    result = imported(base, "Imported First Item")
    assert result["report"]["valid"], result
    workflow, saved = result["workflow"], result["saved"]
    key = saved["workflow_id"]
    assert workflow["permission_mode"] == "plan" and workflow["item_mode"], workflow
    planned = call(base, f"/api/workflows/{key}/plan", method="POST",
                   payload={"revision": saved["revision"]})
    assert planned["dry_run"] is True, planned
    assert [node["id"] for node in planned["nodes"]] == ["start", "mark"], planned
    call(base, "/api/runs", method="POST", status=400,
         payload={"workflow_id": key, "input": {"items": [{"n": 1}]}})
    with sqlite3.connect(database) as db:
        assert db.execute("SELECT count(*) FROM runs").fetchone() == (0,)

    mixed = {**workflow, "id": "mixed-items-plan"}
    mixed["nodes"] = [*workflow["nodes"][:-1], {**workflow["nodes"][-1], "permission_mode": "auto"}]
    save(base, mixed, status=400)

    published = call(base, f"/api/workflows/{key}/permission-mode", method="PUT",
                     payload={"permission_mode": "auto", "expected_revision": saved["revision"]})
    assert published["revision"] > saved["revision"], published
    run = run_to_end(base, key, {"items": [{"n": 7}, {"n": 9}]})
    assert run["state"] == "succeeded", run
    item, = run["output"]["mark"]["items"]
    assert (item["json"]["n"], item["json"]["marked"]) == (7, "yes"), item
    assert item["paired"] == [{"node": "start", "port": "main", "index": 0}], item
    empty = run_to_end(base, key, {"items": []})
    assert empty["output"]["mark"]["items"] == [{"json": {}, "paired": []}], empty

    call(base, "/api/runs", method="POST", status=400,
         payload={"workflow_id": key, "revision": saved["revision"], "input": {}})


def incompatible(base):
    export = source("Flags and HTTP")
    export["nodes"][1]["type"] = "n8n-nodes-base.httpRequest"
    export["nodes"][1]["executeOnce"] = False
    export["nodes"][1]["parameters"] = {"method": "POST", "url": "https://example.invalid/data"}
    result = call(base, "/api/integrations/n8n/convert", method="POST",
                  payload={"workflow": export})
    flow = result["workflow"]
    assert result["report"]["valid"] and flow["permission_mode"] == "plan", result
    assert any(node["kind"] == "http" for node in flow["nodes"]), flow
    assert not flow.get("item_mode"), flow
    assert all(not (node.get("execute_once") or node.get("always_output_data")) for node in flow["nodes"])
    pending = json.dumps(result["report"]["pending"])
    assert "Always Output Data" in pending, pending


if __name__ == "__main__":
    with TemporaryDirectory() as folder:
        database = Path(folder) / "item-import.sqlite"
        with launch(test_binary(), database) as base:
            if "--browser" in sys.argv:
                script = Path(__file__).parent / "e2e" / "phase208_item_import.cjs"
                subprocess.run(["node", str(script)], check=True, timeout=100, env={
                    **os.environ, "REDDINGTON_PHASE208_BASE": base,
                    "REDDINGTON_PHASE208_SOURCE": json.dumps(source("Browser First Item", template=True)),
                })
            else:
                plan_and_run(base, database)
                incompatible(base)
    print(json.dumps({"studio_phase208_item_import": "passed"}))
