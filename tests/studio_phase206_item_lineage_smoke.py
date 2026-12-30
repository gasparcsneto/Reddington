"""Execute item graphs through the real workflow API and the Canvas replay."""
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save
from studio_phase183_thread_title_smoke import thread


def graph(item_mode):
    return {
        "schema_version": 32, "id": "item-lineage", "name": "Item lineage", "item_mode": item_mode,
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "left", "kind": "set", "fields": {"left": True}},
            {"id": "right", "kind": "set", "fields": {"right": True}},
            {"id": "join", "kind": "join", "inputs": ["a", "b"], "item_merge_by_index": item_mode},
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": branch, "to_port": "main"}
            for branch in ("left", "right")
        ] + [
            {"from": branch, "from_port": "main", "to": "join", "to_port": port}
            for branch, port in (("left", "a"), ("right", "b"))
        ],
    }


def check_joined(result, count):
    assert result["state"] == "succeeded", result
    items = result["output"]["join"]["items"]
    assert len(items) == count, items
    for index, item in enumerate(items):
        assert item["json"]["left"] and item["json"]["right"], item
        assert item["paired"] == [{"node": node, "port": "main", "index": index}
                                  for node in ("left", "right")], item


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "items.sqlite") as base:
        browser = "--browser" in sys.argv
        save(base, graph(not browser))
        if browser:
            script = Path(__file__).parent / "e2e" / "phase206_item_lineage.cjs"
            subprocess.run(["node", str(script)], check=True, timeout=100,
                           env={**os.environ, "REDDINGTON_PHASE206_BASE": base})
            print(json.dumps({"studio_phase206_item_lineage_browser": "passed"}))
            return
        run = run_to_end(base, "item-lineage", {"items": [{"n": i} for i in range(18)]})
        check_joined(run, 18)
        timeline = call(base, f"/api/runs/{run['id']}/timeline")
        lineage = next(step["item_lineage"] for step in timeline["steps"] if step["node_id"] == "join")
        assert lineage["total"] == 18 and len(lineage["items"]) == 16, lineage
        assert lineage["items"][0]["paired"] == [{"node": node, "port": "main", "index": 0}
                                                  for node in ("left", "right")]
        session = thread(base, mode="workflow", workflow_id="item-lineage", provider_id=None)
        reply = call(base, f"/api/chat/sessions/{session}/messages", method="POST",
                     payload={"content": "Run this workflow with the conversation input."})["assistant"]
        check_joined(call(base, f"/api/runs/{reply['run_id']}"), 1)
    print(json.dumps({"studio_phase206_item_lineage": "passed"}))


if __name__ == "__main__":
    main()
