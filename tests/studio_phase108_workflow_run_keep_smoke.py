"""A workflow's own keep time for run content, against a real server: with
no keep time on the instance, the runs of a workflow that asks for one lose
their input and outputs that many minutes after they end, on the janitor's
timer while the server is idle; success and failure are set apart; a run is
judged by the revision it ran with; every other run keeps what it carried."""

import json
import os
import sqlite3
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, save, step, transform, wait_run
from studio_phase100_run_keep_time_smoke import in_files, left_files, protection, query
from studio_phase105_run_keep_count_smoke import expired, retention_passes, wait_expired

NAMES = ("REDDINGTON_RETAIN_RUN_COUNT", "REDDINGTON_RETAIN_RUN_DAYS", "REDDINGTON_RETAIN_CHAT_DAYS",
         "REDDINGTON_RETAIN_TRACE_DAYS", "REDDINGTON_RETAIN_AUDIT_DAYS", "REDDINGTON_JANITOR_SECS")
DAY_MS = 86_400_000
LABEL = transform("label", operation="template", template="seen {{input.secret}}", output_field="label")
STOP = transform("stop", operation="stop_error", template="stopped with {{input.secret}}")


def flow(workflow_id, nodes, keep=None):
    workflow = chain(workflow_id, nodes)
    if keep is not None:
        workflow["run_keep"] = keep
    return workflow


def run(base, workflow_id, secret):
    started = call(base, "/api/runs", method="POST", status=202,
                   payload={"workflow_id": workflow_id, "input": {"secret": secret}})
    return wait_run(base, started["run_id"])


def age(database, run_id, ended_ms):
    query(database, "UPDATE runs SET created_ms=?1, finished_ms=?1 WHERE id=?2", ended_ms, run_id)


def refused(base, workflow):
    """The status and text of a save that is not accepted."""
    body = json.dumps({"workflow": workflow, "expected_revision": None}).encode()
    try:
        with urlopen(Request(base + "/api/workflows", body, {"Content-Type": "application/json"}, method="POST"), timeout=30) as reply:
            raise AssertionError(("saved", reply.status, workflow.get("run_keep")))
    except HTTPError as error:
        return error.code, error.read().decode()


def main():
    binary = test_binary()
    report = {}
    saved = {name: os.environ.pop(name, None) for name in NAMES}
    os.environ["REDDINGTON_JANITOR_SECS"] = "1"
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "phase108.sqlite"
            with launch(binary, database) as base:
                # ---- The setting is part of the workflow document and is checked on save. ----
                for bad, status, why in (
                    ({"success_minutes": 0}, 400, "run_keep.success_minutes must be from 1 to 5256000"),
                    ({"failure_minutes": 5256001}, 400, "run_keep.failure_minutes must be from 1 to 5256000"),
                    ({"success_minutes": 5, "days": 1}, 422, "days"),
                    ({"success_minutes": "5"}, 422, "success_minutes"),
                    ({"success_minutes": 1.5}, 422, "success_minutes"),
                ):
                    code, text = refused(base, flow("p108-bad", [LABEL], bad))
                    assert code == status and why in text, (bad, code, text)
                call(base, "/api/workflows/p108-bad", status=404)

                save(base, flow("p108-brief", [LABEL], {"success_minutes": 1, "failure_minutes": 30}))
                save(base, flow("p108-fails", [STOP], {"failure_minutes": 1}))
                save(base, flow("p108-slow", [LABEL], {"success_minutes": 5}))
                save(base, flow("p108-plain", [LABEL]))
                stored = call(base, "/api/workflows/p108-brief")
                stored = stored.get("workflow", stored)
                assert stored["run_keep"] == {"success_minutes": 1, "failure_minutes": 30}, stored
                plain = call(base, "/api/workflows/p108-plain")
                assert "run_keep" not in plain.get("workflow", plain), plain

                old = run(base, "p108-brief", "PRIVATE-OLD")
                soon = run(base, "p108-brief", "PRIVATE-SOON")
                fresh = run(base, "p108-brief", "PRIVATE-FRESH")
                failed = run(base, "p108-fails", "PRIVATE-FAILED")
                slow = run(base, "p108-slow", "PRIVATE-SLOW")
                other = run(base, "p108-plain", "PRIVATE-OTHER")
                assert [view["state"] for view in (old, soon, fresh, failed, slow, other)] == \
                    ["succeeded", "succeeded", "succeeded", "dead_letter", "succeeded", "succeeded"]
                # A later revision of the first workflow drops the setting; its run is judged by that.
                call(base, "/api/workflows", method="POST", status=201,
                     payload={"workflow": flow("p108-brief", [LABEL]), "expected_revision": 1})
                later = run(base, "p108-brief", "PRIVATE-LATER")
                assert (old["revision"], later["revision"]) == (1, 2), (old["revision"], later["revision"])

                # Runs that just ended are inside their minute: three janitor passes change nothing.
                passes = protection(base)["counters"]["janitor_passes"]
                deadline = time.monotonic() + 10
                while protection(base)["counters"]["janitor_passes"] < passes + 3:
                    assert time.monotonic() < deadline, "the janitor is not running"
                    time.sleep(0.2)
                assert expired(database) == [] and retention_passes(base) == []
                # The instance itself keeps everything: nothing below is its doing.
                retention = protection(base)["retention"]
                assert retention["run_days"] is None and retention["run_count"] is None, retention

            # ---- While the server is down, the runs are given the ages the test needs. ----
            now = int(time.time() * 1000)
            age(database, old["id"], now - 90_000)          # past its minute
            age(database, soon["id"], now - 48_000)         # twelve seconds short of it
            age(database, failed["id"], now - 90_000)       # a failure, past its minute
            age(database, slow["id"], now - 90_000)         # its workflow keeps five minutes
            age(database, other["id"], now - 40 * DAY_MS)   # no setting at all
            age(database, later["id"], now - 40 * DAY_MS)   # its revision has no setting
            query(database, "UPDATE dlq_entries SET created_at=?1 WHERE run_id=?2", now - 90_000, failed["id"])

            with launch(binary, database) as base:
                # No request is sent until the janitor has acted.
                started = time.monotonic()
                wait_expired(database, sorted([old["id"], failed["id"]]),
                             "the runs past their workflow's keep time did not expire while the server was idle")
                report["idle_expiry_s"] = round(time.monotonic() - started, 2)

                gone = call(base, f"/api/runs/{old['id']}")
                assert gone["state"] == "succeeded" and len(gone["steps"]) == 2, gone
                assert gone["expired_ms"] >= now and gone["input"] == {} and gone["output"] == {}, gone
                assert all(item["output"] is None for item in gone["steps"]), gone
                assert left_files(database, "PRIVATE-OLD")
                stopped = call(base, f"/api/runs/{failed['id']}")
                assert stopped["state"] == "dead_letter" and stopped["expired_ms"] >= now and stopped["input"] == {}, stopped
                assert all(item.get("failure") in (None, "") or "PRIVATE" not in json.dumps(item) for item in stopped["steps"]), stopped
                # The dead-letter queue keeps its own copy, to replay from.
                entries = call(base, "/api/dlq?status=open")
                entries = entries["entries"] if isinstance(entries, dict) else entries
                assert [entry["run_id"] for entry in entries] == [failed["id"]], entries
                assert in_files(database, "PRIVATE-FAILED")
                # Everything else holds what it held.
                for view, secret in ((soon, "PRIVATE-SOON"), (fresh, "PRIVATE-FRESH"), (slow, "PRIVATE-SLOW"),
                                     (other, "PRIVATE-OTHER"), (later, "PRIVATE-LATER")):
                    kept = call(base, f"/api/runs/{view['id']}")
                    assert "expired_ms" not in kept and kept["input"] == {"secret": secret}, kept
                    assert step(kept, "label")["output"]["label"] == f"seen {secret}", kept
                # A run without its content is still listed, and refuses a replay with the reason.
                listed = call(base, "/api/workflows/p108-brief/runs")
                listed = listed["runs"] if isinstance(listed, dict) else listed
                assert len(listed) == 4, listed
                no = call(base, f"/api/runs/{old['id']}/replay", method="POST", status=409)
                assert "past its keep time" in json.dumps(no), no
                call(base, f"/api/runs/{fresh['id']}/replay", method="POST", status=202)

                # The pass is in the audit log: two runs, both by a workflow's setting, no content.
                recorded = retention_passes(base)
                assert sum(entry["removed"]["runs"] for entry in recorded) == 2, recorded
                assert sum(entry["runs_by_workflow_setting"] for entry in recorded) == 2, recorded
                assert all(entry["policy"]["run_days"] is None for entry in recorded), recorded

                # ---- The run twelve seconds short of its minute goes when the minute is over. ----
                assert soon["id"] not in expired(database)
                deadline = time.monotonic() + 40
                while soon["id"] not in expired(database):
                    assert time.monotonic() < deadline, ("the run did not expire at its minute", expired(database))
                    time.sleep(0.2)
                went_ms = call(base, f"/api/runs/{soon['id']}")["expired_ms"]
                # Not before its minute, and within a few janitor passes after it.
                assert 60_000 <= went_ms - (now - 48_000) < 75_000, went_ms - (now - 48_000)
                report["at_its_minute_ms"] = went_ms - (now - 48_000)
                assert left_files(database, "PRIVATE-SOON")
                # The run that ended during the test is inside its minute; the slow workflow's and the others stay.
                still = expired(database)
                assert still == sorted([old["id"], failed["id"], soon["id"]]), still

                counters = protection(base)["counters"]
                assert counters["history_rows_purged"] == 3 and counters["janitor_failures"] == 0, counters
                with sqlite3.connect(database) as connection:
                    assert connection.execute("PRAGMA user_version").fetchone()[0] == 70
    finally:
        for name in NAMES:
            os.environ.pop(name, None)
        for name, value in saved.items():
            if value is not None:
                os.environ[name] = value
    print(json.dumps({"studio_phase108_workflow_run_keep": "passed", **report}))


if __name__ == "__main__":
    main()
