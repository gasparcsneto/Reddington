"""A marked item can dispatch a real local mutation with a durable receipt."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory
import time

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, save, step
from studio_phase201_mcp_effect_receipt_smoke import run_ends
from studio_phase202_http_dispatch_receipts_smoke import lab, receipts, refuse_unconfirmed


def workflow(key, peer, path, mode="full_access", timeout=2500):
    flow = chain(key, [{
        "id": "worker", "kind": "http", "execute_once": True, "always_output_data": True,
        "http": {"method": "POST", "url": f"{peer}/{path}?page={{{{input.page}}}}",
                 "allow_private_hosts": True, "timeout_ms": timeout},
        "on_error": "continue", "retry": {"max_retries": 2, "backoff_ms": 10},
    }], schema=32)
    return {**flow, "permission_mode": mode, "item_mode": True}


def submit(base, key, pages):
    return call(base, "/api/runs", method="POST", status=202, payload={
        "workflow_id": key, "input": {"items": [{"page": page} for page in pages]},
    })["run_id"]


def await_approval(base, run):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        view = call(base, f"/api/runs/{run}")
        if step(view, "worker")["state"] == "awaiting_approval":
            return
        time.sleep(0.025)
    raise AssertionError("mutating item did not wait for approval")


def exercise(base, database, peer, dispatched, held, release):
    save(base, workflow("http-write-approved", peer, "file", mode="auto"))
    run = submit(base, "http-write-approved", [4, 9])
    await_approval(base, run)
    assert not dispatched and receipts(database, run) == []

    approved = call(base, f"/api/runs/{run}/steps/worker/permission-approval", method="POST", payload={})
    assert approved["state"] == "approved", approved
    result = run_ends(base, run)
    assert result["state"] == "succeeded" and dispatched["/file"] == [4], result
    output, = result["output"]["worker"]["items"]
    assert output["json"]["body_json_or_text"] == {"data": [{"page": 4}]}, output
    assert output["paired"] == [{"node": "start", "port": "main", "index": 0}], output
    assert [entry[1:] for entry in receipts(database, run)] == [(1, None, "POST", "acknowledged")]

    save(base, workflow("http-write-empty", peer, "empty"))
    empty = submit(base, "http-write-empty", [])
    assert run_ends(base, empty)["output"]["worker"]["items"] == [{"json": {}, "paired": []}]
    assert "/empty" not in dispatched and receipts(database, empty) == []

    save(base, workflow("http-write-loss", peer, "loss"))
    lost = submit(base, "http-write-loss", [5, 10])
    refuse_unconfirmed(base, database, lost, ["indeterminate"])
    assert dispatched["/loss"] == [5], dispatched

    save(base, workflow("http-write-timeout", peer, "interrupted", timeout=1000))
    timed = submit(base, "http-write-timeout", [7, 11])
    assert held.wait(5), "the controlled peer did not receive the request"
    try:
        refuse_unconfirmed(base, database, timed, ["indeterminate"])
        assert dispatched["/interrupted"] == [7], dispatched
    finally:
        release.set()


if __name__ == "__main__":
    with TemporaryDirectory() as folder:
        database = Path(folder) / "item-receipts.sqlite"
        with lab() as (peer, dispatched, held, release), launch(test_binary(), database) as base:
            exercise(base, database, peer, dispatched, held, release)
    print(json.dumps({"studio_phase214_http_item_receipt": "passed"}))
