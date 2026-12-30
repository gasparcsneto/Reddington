"""Qualify interruption and acknowledged output failure for one mutating item."""

import json
import os
from pathlib import Path
import signal
from tempfile import TemporaryDirectory
from threading import Event
import time

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, save, step
from studio_phase201_mcp_effect_receipt_smoke import expire_lease, run_ends
from studio_phase202_http_dispatch_receipts_smoke import lab, receipts, refuse_unconfirmed
from studio_phase214_http_item_receipt_smoke import submit, workflow


def one_receipt(database, run, state):
    entry, = receipts(database, run)
    assert entry[1:] == (1, None, "POST", state), entry
    return entry[0]


def interrupted(base, database, peer, dispatched, held, *, key, max_seconds=None):
    flow = workflow(key, peer, "interrupted", timeout=15_000)
    if max_seconds is not None:
        flow["limits"] = {"max_seconds": max_seconds}
    save(base, flow)
    run = submit(base, key, [17, 23])
    assert held.wait(5), "the local peer did not receive the mutating item"
    assert dispatched["/interrupted"] == [17], dispatched
    return run, one_receipt(database, run, "started")


def canceled(database):
    peer_closed = Event()
    with lab(peer_closed=peer_closed) as (peer, dispatched, held, _):
        with launch(test_binary(), database) as base:
            run, operation = interrupted(
                base, database, peer, dispatched, held, key="item-http-cancel"
            )
            cancelled = call(base, f"/api/runs/{run}/cancel", method="POST", payload={})
            assert cancelled["state"] == "cancelled"
            assert step(cancelled, "worker")["output"] is None
            assert one_receipt(database, run, "indeterminate") == operation
            assert peer_closed.wait(5), "cancel did not close the active HTTP request"
        with launch(test_binary(), database) as base:
            assert call(base, f"/api/runs/{run}")["state"] == "cancelled"
            assert one_receipt(database, run, "indeterminate") == operation
            assert dispatched["/interrupted"] == [17], dispatched


def crashed(database):
    with lab() as (peer, dispatched, held, release):
        with launch(test_binary(), database, include_pid=True) as (base, pid):
            run, operation = interrupted(
                base, database, peer, dispatched, held, key="item-http-crash"
            )
            os.kill(pid, signal.SIGKILL)
        release.set()
        expire_lease(database, run)
        with launch(test_binary(), database) as base:
            refuse_unconfirmed(base, database, run, ["indeterminate"])
            assert one_receipt(database, run, "indeterminate") == operation
            assert dispatched["/interrupted"] == [17], dispatched


def output_too_large(database):
    with lab(padding=4_000) as (peer, dispatched, _, _), launch(test_binary(), database) as base:
        def large_run(flow, page):
            save(base, flow)
            run = call(base, "/api/runs", method="POST", status=202, payload={
                "workflow_id": flow["id"],
                "input": {"items": [{"page": page, "padding": "a" * 63_000}]},
            })["run_id"]
            return run, run_ends(base, run)

        run, result = large_run(workflow("item-http-ack-output-limit", peer, "file"), 19)
        operation = one_receipt(database, run, "acknowledged")
        write = step(result, "worker")
        assert result["state"] == "dead_letter" and write["attempt"] == 1, (
            result["state"], write["state"], write["failure"], write["attempt"],
            receipts(database, run), dispatched,
        )
        assert write["output"] is None
        assert write["failure"].endswith(f"operator reconciliation required for HTTP effect {operation}")
        assert dispatched["/file"] == [19], dispatched

        no_retry = workflow("item-http-ack-output-continue", peer, "file")
        no_retry["nodes"][1]["retry"]["max_retries"] = 0
        run, result = large_run(no_retry, 21)
        write = step(result, "worker")
        assert result["state"] == "succeeded" and write["attempt"] == 1
        item, = write["output"]["items"]
        assert item["json"]["continued"] is True, item["json"].get("error_code")
        assert "64 KiB" in item["json"]["error_code"], item["json"]["error_code"]
        assert item["paired"] == [{"node": "start", "port": "main", "index": 0}]
        one_receipt(database, run, "acknowledged")
        assert dispatched["/file"] == [19, 21], dispatched


def run_deadline(database):
    peer_closed = Event()
    with lab(peer_closed=peer_closed) as (peer, dispatched, held, _):
        with launch(test_binary(), database) as base:
            started = time.monotonic()
            run, operation = interrupted(
                base, database, peer, dispatched, held, key="item-http-budget", max_seconds=3
            )
            result = run_ends(base, run)
            write = step(result, "worker")
            assert result["state"] == "dead_letter" and write["state"] == "dead_letter"
            assert write["failure"] == "run_limit_time" and write["attempt"] == 1
            assert write["output"] is None
            assert result["finished_ms"] - result["created_ms"] >= 3_000
            assert peer_closed.wait(5), "the time ceiling did not close the HTTP request"
            assert time.monotonic() - started < 12, "the request ran to its transport timeout"
            assert one_receipt(database, run, "indeterminate") == operation
        with launch(test_binary(), database) as base:
            assert step(call(base, f"/api/runs/{run}"), "worker")["failure"] == "run_limit_time"
            assert one_receipt(database, run, "indeterminate") == operation
            assert dispatched["/interrupted"] == [17], dispatched


if __name__ == "__main__":
    with TemporaryDirectory() as folder:
        root = Path(folder)
        for scenario in (canceled, crashed, output_too_large, run_deadline):
            scenario(root / f"{scenario.__name__}.sqlite")
    print(json.dumps({"studio_phase216_http_item_recovery": "passed", "scenarios": 4}))
