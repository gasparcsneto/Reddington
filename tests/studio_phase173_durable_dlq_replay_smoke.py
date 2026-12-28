"""A replay queued without a worker can settle after server restart."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, transform, wait_run


def main():
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "phase173.sqlite"
        flow_id = "p173-replay"
        with launch(test_binary(), database) as base:
            save(base, chain(flow_id, [
                transform("work", operation="stop_error", template="deliberate failure"),
            ]))
            failed = run_to_end(base, flow_id, {})
            assert failed["state"] == "dead_letter", failed
            path = f"/api/dlq/dlq-{failed['run_id']}"
            call(base, "/api/workflows", method="POST", status=201, payload={
                "expected_revision": 1,
                "workflow": chain(flow_id, [
                    {"id": "work", "kind": "set", "fields": {"result": "fixed"}},
                ]),
            })
        with launch(test_binary(), database, worker_mode="external") as base:
            pending = call(base, path + "/replay", method="POST", payload={})
            assert not pending["ok"] and pending["state"] == "queued", pending
            run_id = pending["run_id"]
            with sqlite3.connect(database) as conn:
                assert conn.execute("SELECT replay_of FROM runs WHERE id=?", (run_id,)).fetchone()[0] == failed["run_id"]
                assert conn.execute("SELECT COUNT(*) FROM events WHERE run_id=? AND kind='run.dlq_replay'",
                                    (run_id,)).fetchone()[0] == 1
                conn.execute("CREATE TRIGGER refuse_dlq_projection BEFORE UPDATE ON dlq_entries "
                             "BEGIN SELECT RAISE(ABORT,'fixture'); END")
        with launch(test_binary(), database) as base:
            view = wait_run(base, run_id)
            assert view["state"] == "succeeded", view
            with sqlite3.connect(database) as conn:
                assert conn.execute("SELECT status FROM dlq_entries WHERE run_id=?",
                                    (failed["run_id"],)).fetchone()[0] == "open"
                conn.execute("DROP TRIGGER refuse_dlq_projection")
            repaired = call(base, path)
            assert repaired["status"] == "replayed" and repaired["replayed_run_id"] == run_id, repaired
            with sqlite3.connect(database) as conn:
                assert conn.execute("SELECT COUNT(*) FROM runs").fetchone()[0] == 2
        with launch(test_binary(), database) as base:
            again = call(base, path)
            assert again == repaired, again
    print(json.dumps({"studio_phase173_durable_dlq_replay": "passed"}))


if __name__ == "__main__":
    main()
