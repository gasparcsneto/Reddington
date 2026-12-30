"""Route and trace items in a real Switch, including the saved editor options."""

import argparse
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save, step
from studio_phase183_thread_title_smoke import thread


def native(workflow_id, *, once=False, always=False):
    decision = {
        "id": "edit", "kind": "switch", "position": {"x": 440, "y": 200},
        "switch": {
            "rules": [
                {"branch": "fast", "path": ["class"], "op": "equals", "value": "urgent"},
                {"branch": "bulk", "path": ["size"], "op": "gt", "value": 50},
            ],
            "default_branch": "rest",
        },
    }
    if once:
        decision["execute_once"] = True
    if always:
        decision["always_output_data"] = True
    return {
        "id": workflow_id, "name": workflow_id, "schema_version": 32, "item_mode": True,
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"},
             "position": {"x": 100, "y": 200}},
            decision,
            *[{"id": f"out-{port}", "kind": "set", "fields": {"route": port},
               "position": {"x": 760, "y": 80 + 160 * index}}
              for index, port in enumerate(("fast", "bulk", "rest"))],
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": "edit", "to_port": "main"},
            *[{"from": "edit", "from_port": port, "to": f"out-{port}", "to_port": "main"}
              for port in ("fast", "bulk", "rest")],
        ],
    }


def routing(base):
    inputs = {"items": [
        {"n": 1, "class": "urgent", "size": 90},
        {"n": 2, "size": 80},
        {"n": 3, "size": 10},
        {"n": 4, "class": "urgent"},
    ]}
    save(base, native("item-switch-routing", always=True))
    result = run_to_end(base, "item-switch-routing", inputs)
    routed = step(result, "edit")["output"]["items"]
    assert [item["port"] for item in routed] == ["fast", "bulk", "rest", "fast"], routed
    assert [item["paired"] for item in routed] == [
        [{"node": "start", "port": "main", "index": index}] for index in range(4)
    ], routed
    for port, expected in (("fast", [1, 4]), ("bulk", [2]), ("rest", [3])):
        branch = result["output"][f"out-{port}"]["items"]
        assert [item["json"]["n"] for item in branch] == expected, branch
        assert [item["paired"] for item in branch] == [
            [{"node": "edit", "port": port, "index": index}] for index in range(len(expected))
        ], branch

    empty = run_to_end(base, "item-switch-routing", {"items": []})
    assert step(empty, "edit")["output"]["items"] == [{"json": {}, "paired": [], "port": "rest"}]
    assert step(empty, "out-fast")["state"] == "skipped"
    assert empty["output"]["out-rest"]["items"][0]["json"] == {"route": "rest"}

    save(base, native("item-switch-once", once=True))
    first = run_to_end(base, "item-switch-once", inputs)
    assert [item["json"]["n"] for item in step(first, "edit")["output"]["items"]] == [1]
    assert [step(first, f"out-{port}")["state"] for port in ("bulk", "rest")] == ["skipped", "skipped"]

    session = thread(base, mode="workflow", workflow_id="item-switch-routing", provider_id=None)
    reply = call(base, f"/api/chat/sessions/{session}/messages", method="POST",
                 payload={"content": "Run the workflow with this message."})["assistant"]
    chat = call(base, f"/api/runs/{reply['run_id']}")
    assert chat["state"] == "succeeded" and chat["output"]["out-rest"]["items"][0]["json"]["route"] == "rest"

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder:
        with launch(test_binary(), Path(folder) / "item-switch.sqlite") as base:
            if args.browser:
                save(base, native("item-switch-editor"))
                script = Path(__file__).parent / "e2e" / "phase207_item_settings.cjs"
                subprocess.run(["node", str(script)], check=True, timeout=100,
                               env={**os.environ, "REDDINGTON_PHASE207_BASE": base})
            routing(base)
    print(json.dumps({"studio_phase217_item_switch": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
