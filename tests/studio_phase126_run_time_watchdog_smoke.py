"""A broken revision cannot starve other time ceilings, and health reports it."""
import json
import sqlite3
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase52_run_ceilings_smoke import call, chain, save
from studio_phase118_harness_queue_smoke import wait_for


def start(base, workflow_id):
    return call(base, "/api/runs", method="POST", status=202,
                payload={"workflow_id": workflow_id, "input": {}})["run_id"]


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "watchdog.sqlite"
        with launch(binary, database, worker_mode="external") as base:
            for name in ("damaged", "healthy"):
                save(base, chain(name, [{"id": "step", "kind": "set", "fields": {"ok": True}}],
                                 {"max_seconds": 3600}))
            damaged = start(base, "damaged")
            healthy = start(base, "healthy")

        # Only this disposable test database is altered, while Studio is down.
        with sqlite3.connect(database) as connection:
            doc = connection.execute(
                "SELECT document FROM revisions WHERE workflow_id='damaged'"
            ).fetchone()[0]
            connection.execute("UPDATE revisions SET document=? WHERE workflow_id='damaged'",
                               ("invalid-revision-test-marker",))
            connection.execute("UPDATE runs SET created_ms=0 WHERE id IN (?,?)", (damaged, healthy))

        with launch(binary, database, worker_mode="external") as base:
            def observed():
                report = call(base, "/api/system/health")
                run = call(base, f"/api/runs/{healthy}")
                return report if run["state"] == "dead_letter" and report["protection"]["run_time_watch_unresolved"] else None

            report = wait_for(observed, timeout=20)
            assert report["status"] == "degraded"
            assert any("run-time watchdog" in issue for issue in report["issues"]), report
            assert report["protection"]["counters"]["run_time_watch_failures"] >= 1
            assert "invalid-revision-test-marker" not in json.dumps(report)
            with sqlite3.connect(database) as connection:
                row = connection.execute("SELECT state FROM runs WHERE id=?", (damaged,)).fetchone()
                assert row == ("queued",), row
                # Repair the test document so the next pass can evaluate it.
                connection.execute("UPDATE revisions SET document=? WHERE workflow_id='damaged'", (doc,))

            def repaired():
                report = call(base, "/api/system/health")
                run = call(base, f"/api/runs/{damaged}")
                return report if run["state"] == "dead_letter" and report["protection"]["run_time_watch_unresolved"] == 0 else None

            report = wait_for(repaired, timeout=20)
            assert not any("run-time watchdog" in issue for issue in report["issues"]), report
            assert report["protection"]["counters"]["run_time_watch_failures"] >= 1
    print(json.dumps({"studio_phase126_run_time_watchdog": "passed"}))


if __name__ == "__main__":
    main()
