"""A workflow says how many of its own runs keep what they carried.

`run_keep.success_count` and `run_keep.failure_count`, beside the minutes of
Phase 108: the newest runs of the workflow that ended that way, that many,
keep their input and outputs; an older one loses them at the janitor's next
pass, stays listed, and can no longer be replayed. Judged by the revision
the run ran with. Nothing is aged by hand here: a count needs no clock.
"""
import json
import os
import sqlite3
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, save, step, wait_run
from studio_phase100_run_keep_time_smoke import in_files, left_files, protection
from studio_phase105_run_keep_count_smoke import expired, retention_passes, wait_expired
from studio_phase108_workflow_run_keep_smoke import LABEL, NAMES, STOP, flow, refused, run

CHECKS = 0


def check(condition, detail=None):
    global CHECKS
    CHECKS += 1
    assert condition, detail


def quiet(base, database, passes=3):
    """The janitor goes round a few times and takes nothing more."""
    before = expired(database)
    done = protection(base)["counters"]["janitor_passes"]
    deadline = time.monotonic() + 15
    while protection(base)["counters"]["janitor_passes"] < done + passes:
        assert time.monotonic() < deadline, "the janitor is not running"
        time.sleep(0.2)
    check(expired(database) == before, (expired(database), before))


def kept(base, view, secret):
    seen = call(base, f"/api/runs/{view['id']}")
    check("expired_ms" not in seen and seen["input"] == {"secret": secret}, seen)


def main():
    binary = test_binary()
    saved = {name: os.environ.pop(name, None) for name in NAMES}
    os.environ["REDDINGTON_JANITOR_SECS"] = "1"
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "phase180.sqlite"
            with launch(binary, database) as base:
                # ---- The counts are part of the workflow document and are checked on save. ----
                for bad, status, why in (
                    ({"success_count": 0}, 400, "run_keep.success_count must be from 1 to 100000"),
                    ({"failure_count": 100001}, 400, "run_keep.failure_count must be from 1 to 100000"),
                    ({"success_count": 5, "count": 1}, 422, "count"),
                    ({"success_count": "5"}, 422, "success_count"),
                    ({"failure_count": 1.5}, 422, "failure_count"),
                    ({"failure_count": -1}, 422, "failure_count"),
                ):
                    code, text = refused(base, flow("p180-bad", [LABEL], bad))
                    check(code == status and why in text, (bad, code, text))
                call(base, "/api/workflows/p180-bad", status=404)

                save(base, flow("p180-two", [LABEL], {"success_count": 2}))
                save(base, flow("p180-fails", [STOP], {"failure_count": 1, "success_count": 1}))
                save(base, flow("p180-both", [LABEL], {"success_minutes": 600, "success_count": 1, "failure_count": 100000}))
                save(base, flow("p180-plain", [LABEL]))
                stored = call(base, "/api/workflows/p180-both")
                stored = stored.get("workflow", stored)
                check(stored["run_keep"] == {"success_minutes": 600, "success_count": 1, "failure_count": 100000}, stored)
                # The instance itself keeps everything: nothing below is its doing.
                retention = protection(base)["retention"]
                check(retention["run_days"] is None and retention["run_count"] is None, retention)

                # ---- Two runs that succeeded: within the count, nothing goes. ----
                first = run(base, "p180-two", "PRIVATE-FIRST")
                second = run(base, "p180-two", "PRIVATE-SECOND")
                plain = [run(base, "p180-plain", f"PRIVATE-PLAIN-{number}") for number in range(4)]
                check([view["state"] for view in (first, second, *plain)] == ["succeeded"] * 6)
                quiet(base, database)
                check(expired(database) == [] and retention_passes(base) == [])

                # ---- A third and a fourth: the first two are over the count, by the next passes. ----
                third = run(base, "p180-two", "PRIVATE-THIRD")
                fourth = run(base, "p180-two", "PRIVATE-FOURTH")
                started = time.monotonic()
                wait_expired(database, sorted([first["id"], second["id"]]), "the runs over the workflow's count kept their content")
                waited = round(time.monotonic() - started, 2)
                gone = call(base, f"/api/runs/{first['id']}")
                check(gone["state"] == "succeeded" and len(gone["steps"]) == 2, gone)
                check(gone["expired_ms"] > 0 and gone["input"] == {} and gone["output"] == {}, gone)
                check(all(item["output"] is None for item in gone["steps"]), gone)
                check(left_files(database, "PRIVATE-FIRST") and left_files(database, "PRIVATE-SECOND"))
                kept(base, third, "PRIVATE-THIRD")
                kept(base, fourth, "PRIVATE-FOURTH")
                check(step(call(base, f"/api/runs/{fourth['id']}"), "label")["output"]["label"] == "seen PRIVATE-FOURTH")
                # The workflow without a count, with as many runs, loses nothing.
                for number, view in enumerate(plain):
                    kept(base, view, f"PRIVATE-PLAIN-{number}")
                quiet(base, database)

                # Listed still, and a replay is refused with the reason; a kept run is replayed.
                listed = call(base, "/api/workflows/p180-two/runs")
                listed = listed["runs"] if isinstance(listed, dict) else listed
                check(len(listed) == 4, listed)
                no = call(base, f"/api/runs/{first['id']}/replay", method="POST", status=409)
                check("past its keep time" in json.dumps(no), no)
                # The replay is a run of the workflow, and it succeeds: the third is pushed out.
                again = call(base, f"/api/runs/{fourth['id']}/replay", method="POST", status=202)
                again = wait_run(base, again["run_id"])
                check(again["state"] == "succeeded", again)
                wait_expired(database, sorted([first["id"], second["id"], third["id"]]), "the replay did not count as a run")
                kept(base, fourth, "PRIVATE-FOURTH")

                # ---- Failures are counted apart, and the dead-letter queue keeps its own copy. ----
                failed_one = run(base, "p180-fails", "PRIVATE-FAILED-ONE")
                check(failed_one["state"] == "dead_letter", failed_one)
                quiet(base, database)
                failed_two = run(base, "p180-fails", "PRIVATE-FAILED-TWO")
                taken = sorted([first["id"], second["id"], third["id"], failed_one["id"]])
                wait_expired(database, taken, "the failure over the workflow's count kept its content")
                stopped = call(base, f"/api/runs/{failed_one['id']}")
                check(stopped["state"] == "dead_letter" and stopped["input"] == {}, stopped)
                entries = call(base, "/api/dlq?status=open")
                entries = entries["entries"] if isinstance(entries, dict) else entries
                check(sorted(entry["run_id"] for entry in entries) == sorted([failed_one["id"], failed_two["id"]]), entries)
                check(in_files(database, "PRIVATE-FAILED-ONE"))
                kept(base, failed_two, "PRIVATE-FAILED-TWO")

                # ---- Minutes and a count together: the count is reached long before the ten hours. ----
                both_one = run(base, "p180-both", "PRIVATE-BOTH-ONE")
                both_two = run(base, "p180-both", "PRIVATE-BOTH-TWO")
                taken = sorted(taken + [both_one["id"]])
                wait_expired(database, taken, "the run over its count waited for its minutes")
                kept(base, both_two, "PRIVATE-BOTH-TWO")

                # ---- A later revision without the count: its runs are not taken, the earlier ones still are. ----
                call(base, "/api/workflows", method="POST", status=201,
                     payload={"workflow": flow("p180-two", [LABEL]), "expected_revision": 1})
                later = [run(base, "p180-two", f"PRIVATE-LATER-{number}") for number in range(3)]
                check([view["revision"] for view in later] == [2, 2, 2], later)
                # They pushed out the two runs of the first revision that still had their content.
                taken = sorted(taken + [fourth["id"], again["id"]])
                wait_expired(database, taken, "runs of a later revision did not count against the earlier ones")
                quiet(base, database)
                for number, view in enumerate(later):
                    kept(base, view, f"PRIVATE-LATER-{number}")

                # The passes are in the audit log, by a workflow's setting, with no content.
                recorded = retention_passes(base)
                check(sum(entry["removed"]["runs"] for entry in recorded) == len(taken), recorded)
                check(sum(entry["runs_by_workflow_setting"] for entry in recorded) == len(taken), recorded)
                check(all(entry["policy"]["run_days"] is None and entry["policy"]["run_count"] is None for entry in recorded), recorded)

            # ---- A new process reads the counts from the revisions and takes nothing twice. ----
            with launch(binary, database) as base:
                quiet(base, database)
                check(expired(database) == taken, (expired(database), taken))
                kept(base, failed_two, "PRIVATE-FAILED-TWO")
                kept(base, both_two, "PRIVATE-BOTH-TWO")
                both_three = run(base, "p180-both", "PRIVATE-BOTH-THREE")
                taken = sorted(taken + [both_two["id"]])
                wait_expired(database, taken, "after a restart the count was not kept")
                kept(base, both_three, "PRIVATE-BOTH-THREE")
                counters = protection(base)["counters"]
                check(counters["janitor_failures"] == 0, counters)
                with sqlite3.connect(database) as connection:
                    check(connection.execute("PRAGMA user_version").fetchone()[0] == 72)
    finally:
        for name in NAMES:
            os.environ.pop(name, None)
        for name, value in saved.items():
            if value is not None:
                os.environ[name] = value
    print(json.dumps({"studio_phase180_run_keep_count": "passed", "checks": CHECKS, "first_two_gone_s": waited}))


if __name__ == "__main__":
    main()
