"""Long provider-key-shaped run input and raw run IDs are refused before storage."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, save, wait_run


def main():
    key = "sk-" + "p6Q7" * 6
    with TemporaryDirectory() as folder:
        database = Path(folder) / "p181.sqlite"
        with launch(test_binary(), database) as base:
            save(base, chain("p181-run", [{"id": "done", "kind": "set", "fields": {"ok": True}}]))
            clean = {"workflow_id": "p181-run", "input": {"note": "task-1"},
                     "idempotency_key": "normal-id"}
            accepted = call(base, "/api/runs", method="POST", status=202, payload=clean)
            assert wait_run(base, accepted["run_id"])["state"] == "succeeded"
            for body in [
                {**clean, "input": {"nested": [{"note": "literal " + key}]}},
                {**clean, "input": {"nested": [{key: "value"}]}},
                {**clean, "idempotency_key": key},
                {**clean, "idempotency_key": None, "input": {"note": key}},
            ]:
                denied = call(base, "/api/runs", method="POST", status=400, payload=body)
                assert "credential-shaped provider keys" in denied["message"], denied
                assert key[3:] not in json.dumps(denied), "fixture echoed in error"
            reused = call(base, "/api/runs", method="POST", status=200, payload=clean)
            assert reused["run_id"] == accepted["run_id"] and reused["reused"], reused
            with sqlite3.connect(database) as connection:
                rows = connection.execute("SELECT input,idempotency_key FROM runs").fetchall()
                assert len(rows) == 1, rows
                assert key[3:] not in json.dumps(rows), "fixture stored in run"
    print("phase 181 run key admission smoke passed")


if __name__ == "__main__":
    main()
