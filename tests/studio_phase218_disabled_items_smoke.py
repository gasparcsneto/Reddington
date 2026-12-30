"""Deactivating an item node passes input before settings, approvals or effects."""

import argparse
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import time

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save, step
from studio_phase183_thread_title_smoke import thread
from studio_phase202_http_dispatch_receipts_smoke import lab, receipts
from studio_phase207_item_settings_smoke import item_graph
from studio_phase214_http_item_receipt_smoke import submit, workflow


def assert_passed_through(base, database, run):
    operation = step(run, "worker")
    assert run["state"] == "succeeded" and operation["attempt"] == 0, operation
    assert receipts(database, run["id"]) == []
    events = {(item.get("node_id"), item["kind"])
              for item in call(base, f"/api/runs/{run['id']}/events")}
    assert ("worker", "step.deactivated") in events and ("worker", "step.approval_required") not in events
    assert ("worker", "step.claimed") not in events
    return operation["output"]["items"]


def exercise(base, database):
    with lab() as (peer, dispatched, _, _):
        flow = workflow("skip-item-http", peer, "file", mode="auto")
        flow["nodes"][1]["disabled"] = True
        flow["nodes"].append({"id": "after", "kind": "set", "fields": {"done": True}})
        flow["edges"].append({"from": "worker", "from_port": "main", "to": "after", "to_port": "main"})
        stored = save(base, flow)
        run = run_to_end(base, flow["id"], {"items": [{"page": 4}, {"page": 9}]})
        passed = assert_passed_through(base, database, run)
        assert [item["json"]["page"] for item in passed] == [4, 9], passed
        assert [item["paired"] for item in passed] == [
            [{"node": "start", "port": "main", "index": index}] for index in range(2)
        ], passed
        assert all(item["json"]["done"] for item in run["output"]["after"]["items"])

        empty = run_to_end(base, flow["id"], {"items": []})
        assert assert_passed_through(base, database, empty) == []
        assert empty["output"]["after"]["items"] == []

        session = thread(base, mode="workflow", workflow_id=flow["id"], provider_id=None)
        reply = call(base, f"/api/chat/sessions/{session}/messages", method="POST",
                     payload={"content": "Run with this message."})["assistant"]
        from_chat = call(base, f"/api/runs/{reply['run_id']}")
        assert len(assert_passed_through(base, database, from_chat)) == 1
        assert not dispatched

        del flow["nodes"][1]["disabled"]
        call(base, "/api/workflows", method="POST", status=201, payload={
            "workflow": flow, "expected_revision": stored["revision"],
        })
        active = submit(base, flow["id"], [4, 9])
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            pending = call(base, f"/api/runs/{active}")
            if step(pending, "worker")["state"] == "awaiting_approval":
                break
            time.sleep(0.025)
        else:
            raise AssertionError("a reactivated POST did not wait for approval")
        assert receipts(database, active) == [] and not dispatched


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder:
        database = Path(folder) / "disabled-items.sqlite"
        with launch(test_binary(), database) as base:
            if args.browser:
                fixture = item_graph("disabled-item-editor", [{
                    "id": "edit", "kind": "set", "fields": {"updated": True},
                    "position": {"x": 440, "y": 200},
                }])
                fixture["nodes"][0]["position"] = {"x": 100, "y": 200}
                save(base, fixture)
                script = Path(__file__).parent / "e2e" / "phase207_item_settings.cjs"
                subprocess.run(["node", str(script)], check=True, timeout=100, env={
                    **os.environ,
                    "REDDINGTON_PHASE207_BASE": base,
                    "REDDINGTON_ITEM_SETTINGS_DEACTIVATE": "1",
                })
            exercise(base, database)
    print(json.dumps({"studio_phase218_disabled_items": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
