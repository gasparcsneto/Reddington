"""Restart a worker while a controlled peer holds position two of an HTTP batch."""

import json
import os
from pathlib import Path
import signal
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, save
from studio_phase201_mcp_effect_receipt_smoke import expire_lease
from studio_phase202_http_dispatch_receipts_smoke import lab, receipts, refuse_unconfirmed
from studio_phase214_http_item_receipt_smoke import submit
from studio_phase219_mutating_items_smoke import batch


def recover(database):
    with lab(hold_page=20) as (peer, dispatched, held, release):
        with launch(test_binary(), database, include_pid=True) as (base, pid):
            flow = batch("cancelled-batch-recovery", peer, "interrupted")
            flow["nodes"][1]["http"]["timeout_ms"] = 15_000
            save(base, flow)
            run = submit(base, flow["id"], [10, 20, 30])
            assert held.wait(5), "the local peer did not receive the second position"
            before = receipts(database, run)
            assert [(row[1], row[-1]) for row in before] == [(1, "acknowledged"), (2, "started")]
            assert dispatched["/interrupted"] == [10, 20], dispatched
            os.kill(pid, signal.SIGKILL)
        release.set()
        expire_lease(database, run)
        with launch(test_binary(), database) as base:
            refuse_unconfirmed(base, database, run, ["acknowledged", "indeterminate"])
            expected_ids = [row[0] for row in before]
            assert [row[0] for row in receipts(database, run)] == expected_ids
            replay = call(base, f"/api/runs/{run}/replay", method="POST", payload={}, status=409)
            assert "operator reconciliation required" in json.dumps(replay)
            assert expected_ids[1] in json.dumps(replay)
            many = call(base, "/api/runs/replay", method="POST", payload={"run_ids": [run]})
            assert many["replayed"] == []
            assert [entry["run_id"] for entry in many["refused"]] == [run]
            assert expected_ids[1] in many["refused"][0]["message"]
            assert dispatched["/interrupted"] == [10, 20], dispatched


if __name__ == "__main__":
    with TemporaryDirectory() as folder:
        recover(Path(folder) / "mutating-batch-recovery.sqlite")
    print(json.dumps({"studio_phase223_mutating_batch_recovery": "passed", "sent_positions": [1, 2]}))
