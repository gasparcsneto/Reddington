"""Partial DLQ restoration and admission commit together."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform


def main():
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "phase172.sqlite"
        prefix = {"id": "prefix", "kind": "set", "fields": {"marker": "saved prefix"}}
        flow_id = "p172-replay"
        with launch(test_binary(), database) as base:
            save(base, chain(flow_id, [
                prefix,
                transform("work", operation="stop_error", template="deliberate failure"),
            ]))
            failed = run_to_end(base, flow_id, {})
            assert failed["state"] == "dead_letter", failed
            path = f"/api/dlq/dlq-{failed['run_id']}/replay"
            call(base, "/api/workflows", method="POST", status=201, payload={
                "expected_revision": 1,
                "workflow": chain(flow_id, [
                    prefix, {"id": "work", "kind": "set", "fields": {"result": "fixed"}},
                ]),
            })
            with sqlite3.connect(database) as conn:
                conn.execute("CREATE TRIGGER refuse_restore BEFORE UPDATE OF state ON steps "
                             "WHEN NEW.state='succeeded' AND NEW.node_id='prefix' "
                             "BEGIN SELECT RAISE(ABORT,'fixture'); END")
            call(base, path, method="POST", payload={"from_failed_node": True}, status=500)
            with sqlite3.connect(database) as conn:
                assert conn.execute("SELECT COUNT(*) FROM runs").fetchone()[0] == 1
                conn.execute("DROP TRIGGER refuse_restore")
            replayed = call(base, path, method="POST", payload={"from_failed_node": True})
            assert replayed["ok"] and replayed["state"] == "succeeded", replayed
            view = call(base, f"/api/runs/{replayed['run_id']}")
            restored = step(view, "prefix")
            assert restored["attempt"] == 0, restored
            assert restored["output"] == step(failed, "prefix")["output"], restored
            assert step(view, "work")["output"]["result"] == "fixed", view
            with sqlite3.connect(database) as conn:
                assert conn.execute("SELECT COUNT(*) FROM runs").fetchone()[0] == 2
    print(json.dumps({"studio_phase172_atomic_dlq_admission": "passed"}))


if __name__ == "__main__":
    main()
