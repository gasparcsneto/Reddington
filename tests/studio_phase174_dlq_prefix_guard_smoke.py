"""Partial replay refuses changed input and saved prefix, but permits repaired suffix."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform


def main():
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "phase174.sqlite"
        flow_id = "p174-replay"
        original_prefix = {"id": "prefix", "kind": "set", "fields": {"marker": "original"}}
        changed_prefix = {"id": "prefix", "kind": "set", "fields": {"marker": "changed"}}
        fixed = {"id": "work", "kind": "set", "fields": {"result": "fixed"}}
        with launch(test_binary(), database) as base:
            save(base, chain(flow_id, [
                original_prefix, transform("work", operation="stop_error", template="fixture failure"),
            ]))
            failed = run_to_end(base, flow_id, {"prompt": "original"})
            assert failed["state"] == "dead_letter", failed
            path = f"/api/dlq/dlq-{failed['run_id']}/replay"
            rejected = call(base, path, method="POST", status=409, payload={
                "from_failed_node": True, "override_input": {"prompt": "changed"},
            })
            assert "full replay" in rejected["message"], rejected
            call(base, "/api/workflows", method="POST", status=201, payload={
                "expected_revision": 1, "workflow": chain(flow_id, [changed_prefix, fixed]),
            })
            rejected = call(base, path, method="POST", status=409, payload={"from_failed_node": True})
            assert "full replay" in rejected["message"], rejected
            with sqlite3.connect(database) as conn:
                assert conn.execute("SELECT COUNT(*) FROM runs").fetchone()[0] == 1
            full = call(base, path, method="POST", payload={
                "from_failed_node": False, "override_input": {"prompt": "changed"},
            })
            assert full["ok"], full
            view = call(base, f"/api/runs/{full['run_id']}")
            assert view["input"]["prompt"] == "changed"
            assert step(view, "prefix")["output"]["marker"] == "changed"
            assert step(view, "prefix")["attempt"] == 1
            call(base, "/api/workflows", method="POST", status=201, payload={
                "expected_revision": 2, "workflow": chain(flow_id, [original_prefix, fixed]),
            })
            partial = call(base, path, method="POST", payload={"from_failed_node": True})
            assert partial["ok"], partial
            view = call(base, f"/api/runs/{partial['run_id']}")
            assert step(view, "prefix")["attempt"] == 0
            assert step(view, "prefix")["output"] == step(failed, "prefix")["output"]
            assert step(view, "work")["output"]["result"] == "fixed"
    print(json.dumps({"studio_phase174_dlq_prefix_guard": "passed"}))


if __name__ == "__main__":
    main()
