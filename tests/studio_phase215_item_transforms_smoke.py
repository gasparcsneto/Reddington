"""Exercise item-local transforms and empty HTTP inputs on the real worker."""

import argparse
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import time

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save, step, transform
from studio_phase57_list_operations_smoke import ORDERS, PIPELINE
from studio_phase183_thread_title_smoke import thread
from studio_phase202_http_dispatch_receipts_smoke import lab, receipts
from studio_phase207_item_settings_smoke import item_graph
from studio_phase214_http_item_receipt_smoke import workflow


def selected_item(base):
    node = transform("select", operation="pick", keys=["order"])
    node.update(execute_once=True, always_output_data=True, position={"x": 440, "y": 200})
    flow = item_graph("item-transform-editor", [node])
    flow["nodes"][0]["position"] = {"x": 100, "y": 200}
    save(base, flow)
    result = run_to_end(base, flow["id"], {"items": [{"order": 41}, {"order": 42}]})
    item, = result["output"]["select"]["items"]
    assert item["json"]["order"] == 41, item
    assert item["paired"] == [{"node": "start", "port": "main", "index": 0}], item
    empty = run_to_end(base, flow["id"], {"items": []})
    assert empty["output"]["select"]["items"] == [{"json": {}, "paired": []}], empty
    return flow["id"]


def transforms(base):
    nodes = [
        transform("select", operation="pick", keys=["orders"]),
        transform("rename", operation="rename", mapping={"orders": "cart"}),
        transform("filter", operation="filter_array", array_path=["cart"],
                  field="city", matcher="equals", value="Recife", output_field="orders"),
        *PIPELINE[:6],
    ]
    flow = item_graph("item-transform-pipeline", nodes)
    save(base, flow)
    result = run_to_end(base, flow["id"], {"items": [
        {"orders": ORDERS[:3]},
        {"orders": ORDERS[3:]},
    ]})
    assert result["state"] == "succeeded", result
    filtered = step(result, "filter")["output"]["items"]
    assert [[row["id"] for row in item["json"]["orders"]] for item in filtered] == [[1, 3], [4]]
    output = result["output"]["by_city"]["items"]
    assert output[0]["json"]["by_city"][0]["orders"] == 2, output
    assert output[0]["json"]["by_city"][0]["revenue"] == 150, output
    assert output[1]["json"]["by_city"][0]["orders"] == 1, output
    assert [item["paired"] for item in output] == [
        [{"node": "lines", "port": "main", "index": index}] for index in range(2)
    ], output

    chat = thread(base, mode="workflow", workflow_id="item-transform-editor", provider_id=None)
    reply = call(base, f"/api/chat/sessions/{chat}/messages", method="POST",
                 payload={"content": "Run the item selection."})["assistant"]
    from_chat = call(base, f"/api/runs/{reply['run_id']}")
    assert from_chat["state"] == "succeeded" and len(from_chat["output"]["select"]["items"]) == 1

    forbidden = transform("respond", operation="respond", status_code=200, template="no")
    save(base, item_graph("item-transform-effect", [forbidden]), status=400)


def auto_permissions(base, database):
    with lab() as (peer, dispatched, _, _):
        save(base, workflow("http-auto-empty", peer, "empty", mode="auto"))
        empty = run_to_end(base, "http-auto-empty", {"items": []})
        assert empty["state"] == "succeeded", empty
        assert empty["output"]["worker"]["items"] == [{"json": {}, "paired": []}], empty
        empty_id = empty["id"]
        assert receipts(database, empty_id) == [] and not dispatched
        # One object is a real input even when the object has no fields.
        live = call(base, "/api/runs", method="POST", status=202, payload={
            "workflow_id": "http-auto-empty", "input": {"items": [{}]},
        })["run_id"]
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            view = call(base, f"/api/runs/{live}")
            if step(view, "worker")["state"] == "awaiting_approval":
                break
            time.sleep(0.025)
        else:
            raise AssertionError("an empty object did not require approval")
        assert receipts(database, live) == [] and not dispatched


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder:
        database = Path(folder) / "item-transforms.sqlite"
        with launch(test_binary(), database) as base:
            key = selected_item(base)
            if args.browser:
                script = Path(__file__).parent / "e2e" / "phase215_item_transforms.cjs"
                subprocess.run(["node", str(script)], check=True, timeout=100, env={
                    **os.environ, "REDDINGTON_PHASE215_BASE": base, "REDDINGTON_PHASE215_WORKFLOW": key,
                })
            transforms(base)
            auto_permissions(base, database)
    print(json.dumps({"studio_phase215_item_transforms": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
