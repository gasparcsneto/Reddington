"""A bounded item mutation uses durable positions and stops after a failure."""

import argparse
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save, step
from studio_phase183_thread_title_smoke import thread
from studio_phase201_mcp_effect_receipt_smoke import run_ends
from studio_phase202_http_dispatch_receipts_smoke import lab, receipts, refuse_unconfirmed
from studio_phase214_http_item_receipt_smoke import await_approval, submit, workflow


def batch(key, peer, route, ceiling=3, mode="full_access"):
    flow = workflow(key, peer, route, mode=mode)
    node = flow["nodes"][1]
    del node["execute_once"]
    node["http"]["max_mutating_items"] = ceiling
    return flow


def exercise(base, database):
    with lab() as (peer, seen, _, _):
        save(base, batch("item-post-approval", peer, "file", ceiling=2, mode="auto"))
        run = submit(base, "item-post-approval", [4, 9])
        await_approval(base, run)
        assert seen == {} and receipts(database, run) == []
        approval = call(base, f"/api/runs/{run}/steps/worker/permission-approval",
                        method="POST", payload={})
        assert approval["state"] == "approved"
        result = run_ends(base, run)
        assert result["state"] == "succeeded" and seen["/file"] == [4, 9], result
        items = result["output"]["worker"]["items"]
        assert [item["json"]["body_json_or_text"]["data"][0]["page"] for item in items] == [4, 9]
        assert [item["paired"] for item in items] == [
            [{"node": "start", "port": "main", "index": index}] for index in range(2)
        ]
        assert [(row[1], row[-1]) for row in receipts(database, run)] == [
            (1, "acknowledged"), (2, "acknowledged"),
        ]
        empty = submit(base, "item-post-approval", [])
        assert run_ends(base, empty)["output"]["worker"]["items"] == [{"json": {}, "paired": []}]
        assert seen["/file"] == [4, 9] and receipts(database, empty) == []

        flow = batch("item-post-over-ceiling", peer, "file", ceiling=2)
        flow["nodes"][1].update(on_error="fail", retry={"max_retries": 0, "backoff_ms": 10})
        save(base, flow)
        run = submit(base, flow["id"], [21, 22, 23])
        result = run_ends(base, run)
        assert result["state"] == "dead_letter" and "request ceiling" in step(result, "worker")["failure"]
        assert seen["/file"] == [4, 9] and receipts(database, run) == []

        save(base, batch("item-post-peer-loss", peer, "paged", ceiling=3))
        lost = submit(base, "item-post-peer-loss", [10, 17, 18])
        refuse_unconfirmed(base, database, lost, ["acknowledged", "indeterminate"])
        assert seen["/paged"] == [10, 17], seen

        flow = batch("item-post-preparation-fails", peer, "file", ceiling=2)
        flow["nodes"][1]["retry"]["max_retries"] = 0
        flow["nodes"][1]["http"]["body_text"] = "{{input.body}}"
        save(base, flow)
        result = run_to_end(base, flow["id"], {"items": [
            {"page": 30, "body": "small"},
            {"page": 31, "body": "z" * 33_000},
        ]})
        assert result["state"] == "dead_letter", (result["state"], seen)
        refuse_unconfirmed(base, database, result["id"], ["acknowledged"])
        assert seen["/file"] == [4, 9, 30], seen

        invalid_input = batch("item-post-safe-retry-before-dispatch", peer, "file", ceiling=2)
        invalid_input["nodes"][1].update(on_error="fail", retry={"max_retries": 1, "backoff_ms": 10})
        invalid_input["nodes"][1]["http"]["body_text"] = "{{input.body}}"
        save(base, invalid_input)
        before_dispatch = run_to_end(base, invalid_input["id"], {"items": [
            {"page": 38, "body": "z" * 33_000},
        ]})
        assert before_dispatch["state"] == "dead_letter"
        assert step(before_dispatch, "worker")["attempt"] == 2
        assert receipts(database, before_dispatch["id"]) == [] and seen["/file"] == [4, 9, 30]

        disabled = batch("item-post-legacy-refused", peer, "file")
        disabled["item_mode"] = False
        save(base, disabled, status=400)
        save(base, batch("item-post-invalid-ceiling", peer, "file", ceiling=17), status=400)
        invalid = batch("item-post-incompatible", peer, "file")
        invalid["nodes"][1]["execute_once"] = True
        save(base, invalid, status=400)

        chat_flow = batch("item-post-chat", peer, "file", ceiling=2)
        chat_flow["nodes"][1]["http"]["url"] = f"{peer}/file?page=91"
        save(base, chat_flow)
        session = thread(base, mode="workflow", workflow_id=chat_flow["id"], provider_id=None)
        reply = call(base, f"/api/chat/sessions/{session}/messages", method="POST",
                     payload={"content": "Start the approved local workflow."})["assistant"]
        from_chat = call(base, f"/api/runs/{reply['run_id']}")
        assert from_chat["state"] == "succeeded"
        assert [entry[1:] for entry in receipts(database, from_chat["id"])] == [
            (1, None, "POST", "acknowledged"),
        ]
        assert seen["/file"] == [4, 9, 30, 91], seen


def output_ceiling(base, database):
    with lab(padding=25_000) as (peer, seen, _, _):
        save(base, batch("item-post-output-cap", peer, "file", ceiling=4))
        run = submit(base, "item-post-output-cap", [1, 2, 3, 4])
        refuse_unconfirmed(base, database, run, ["acknowledged"] * 3)
        assert seen["/file"] == [1, 2, 3], seen


def shared_timeout(base, database):
    with lab(response_delay_by_page={1: 0.30, 2: 0.95}) as (peer, seen, _, _):
        flow = batch("item-post-shared-timeout", peer, "file")
        flow["nodes"][1]["http"]["timeout_ms"] = 1150
        save(base, flow)
        run = submit(base, flow["id"], [1, 2, 3])
        refuse_unconfirmed(base, database, run, ["acknowledged", "indeterminate"])
        assert seen["/file"] == [1, 2], seen


def browser(base):
    flow = workflow("mutating-item-editor", "http://127.0.0.1:1", "file")
    flow["nodes"][0]["position"] = {"x": 100, "y": 200}
    flow["nodes"][1]["position"] = {"x": 440, "y": 200}
    save(base, flow)
    script = Path(__file__).parent / "e2e" / "phase219_mutating_items.cjs"
    subprocess.run(["node", str(script)], check=True, timeout=100,
                   env={**os.environ, "REDDINGTON_PHASE219_BASE": base})


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder:
        database = Path(folder) / "mutating-items.sqlite"
        with launch(test_binary(), database) as base:
            if args.browser:
                browser(base)
            exercise(base, database)
            output_ceiling(base, database)
            shared_timeout(base, database)
    print(json.dumps({"studio_phase219_mutating_items": "passed", "browser": args.browser}))
