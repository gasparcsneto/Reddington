"""The keep count of runs against a real server: with none set every run
keeps what it carried; with one set, the runs that ended last, that many,
keep theirs, and each older one loses its input and outputs on the janitor's
timer while the server is idle, stays listed, and refuses a replay."""

import json
import os
import sqlite3
import subprocess
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, save, step, transform, wait_run
from studio_phase100_run_keep_time_smoke import in_files, protection, query

NAMES = ("REDDINGTON_RETAIN_RUN_COUNT", "REDDINGTON_RETAIN_RUN_DAYS", "REDDINGTON_RETAIN_CHAT_DAYS",
         "REDDINGTON_RETAIN_TRACE_DAYS", "REDDINGTON_RETAIN_AUDIT_DAYS", "REDDINGTON_JANITOR_SECS")
DAY_MS = 86_400_000


def start(base, secret):
    return call(base, "/api/runs", method="POST", status=202,
                payload={"workflow_id": "p105-counted", "input": {"secret": secret}})["run_id"]


def expired(database):
    return sorted(row[0] for row in query(database, "SELECT run_id FROM events WHERE kind='run.expired'"))


def retention_passes(base):
    passes = [event for event in call(base, "/api/audit?limit=100")["events"] if event["entity_id"] == "history-retention"]
    out = []
    for event in passes:
        metadata = event["metadata_json"]
        out.append(json.loads(metadata) if isinstance(metadata, str) else metadata)
    assert "PRIVATE" not in json.dumps(passes)
    return out


def wait_expired(database, wanted, what):
    deadline = time.monotonic() + 10
    while expired(database) != wanted:
        assert time.monotonic() < deadline, (what, expired(database), wanted)
        time.sleep(0.1)


def bad_counts_stop_the_start(binary, tmp):
    for value in ("0", "many", "-3", "", "2.5", "10000001"):
        result = subprocess.run(
            [str(binary)], capture_output=True, text=True, timeout=30,
            env={**os.environ, "REDDINGTON_ADDR": "127.0.0.1:0", "REDDINGTON_DB": str(Path(tmp) / "refused.sqlite"),
                 "REDDINGTON_RETAIN_RUN_COUNT": value})
        assert result.returncode != 0 and "REDDINGTON_RETAIN_RUN_COUNT" in result.stderr, (value, result.stderr[-300:])


def main():
    binary = test_binary()
    report = {}
    saved = {name: os.environ.pop(name, None) for name in NAMES}
    os.environ["REDDINGTON_JANITOR_SECS"] = "1"
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "phase105.sqlite"
            with launch(binary, database) as base:
                save(base, chain("p105-counted", [
                    transform("label", operation="template", template="seen {{input.secret}}", output_field="label")]))
                runs = [wait_run(base, start(base, f"PRIVATE-{n}"))["id"] for n in range(5)]

                # The default: no count. Three janitor passes later every run holds what it held.
                passes = protection(base)["counters"]["janitor_passes"]
                deadline = time.monotonic() + 10
                while protection(base)["counters"]["janitor_passes"] < passes + 3:
                    assert time.monotonic() < deadline, "the janitor is not running"
                    time.sleep(0.2)
                assert protection(base)["retention"]["run_count"] is None, protection(base)["retention"]
                assert expired(database) == [] and retention_passes(base) == []
            # The runs ended minutes apart, the last one a minute ago: none is old.
            now = int(time.time() * 1000)
            for index, run in enumerate(runs):
                at = now - (len(runs) - index) * 60_000
                query(database, "UPDATE runs SET created_ms=?1, finished_ms=?1 WHERE id=?2", at, run)

            # More runs allowed than there are: nothing happens.
            os.environ["REDDINGTON_RETAIN_RUN_COUNT"] = "5"
            with launch(binary, database) as base:
                time.sleep(2.5)
                assert protection(base)["retention"]["run_count"] == 5
                assert expired(database) == [] and retention_passes(base) == []

            # The two runs that ended last keep theirs. No request is sent until the janitor has acted.
            os.environ["REDDINGTON_RETAIN_RUN_COUNT"] = "2"
            with launch(binary, database) as base:
                started = time.monotonic()
                wait_expired(database, runs[:3], "the runs over the count did not expire while the server was idle")
                report["idle_expiry_s"] = round(time.monotonic() - started, 2)

                for index, run in enumerate(runs):
                    view = call(base, f"/api/runs/{run}")
                    assert view["state"] == "succeeded" and len(view["steps"]) == 2, view
                    if index < 3:
                        assert view["expired_ms"] >= now and view["input"] == {} and view["output"] == {}, view
                        assert all(item["output"] is None for item in view["steps"]), view
                        assert not in_files(database, f"PRIVATE-{index}"), index
                    else:
                        assert "expired_ms" not in view and view["input"] == {"secret": f"PRIVATE-{index}"}, view
                        assert step(view, "label")["output"]["label"] == f"seen PRIVATE-{index}", view
                # Every run is still listed.
                listed = call(base, "/api/workflows/p105-counted/runs")
                listed = listed["runs"] if isinstance(listed, dict) else listed
                assert len(listed) == 5, listed

                refused = call(base, f"/api/runs/{runs[0]}/replay", method="POST", status=409)
                assert "past its keep time" in refused["message"], refused

                # One audit entry, with numbers and the policy only.
                passes = retention_passes(base)
                assert len(passes) == 1 and passes[0]["removed"] == {"runs": 3}, passes
                assert passes[0]["policy"] == {"chat_days": None, "trace_days": None, "audit_days": None,
                                               "run_days": None, "run_count": 2}, passes
                state = protection(base)
                assert state["retention"] == passes[0]["policy"], state["retention"]
                assert state["counters"]["janitor_failures"] == 0, state["counters"]

                # Later passes find nothing more, until another run ends: then the oldest kept one goes.
                time.sleep(2.5)
                assert expired(database) == runs[:3] and len(retention_passes(base)) == 1
                sixth = wait_run(base, start(base, "PRIVATE-5"))["id"]
                wait_expired(database, runs[:4], "the run that fell out of the count did not expire")
                assert not in_files(database, "PRIVATE-3")
                for run, secret in ((runs[4], "PRIVATE-4"), (sixth, "PRIVATE-5")):
                    assert call(base, f"/api/runs/{run}")["input"] == {"secret": secret}
                # A run that has not ended is not counted and is not taken.
                save(base, chain("p105-waits", [{"id": "pause", "kind": "wait", "wait_ms": 30_000}]))
                waiting = call(base, "/api/runs", method="POST", status=202,
                               payload={"workflow_id": "p105-waits", "input": {"secret": "PRIVATE-waiting"}})["run_id"]
                time.sleep(2.5)
                assert expired(database) == runs[:4], expired(database)
                assert call(base, f"/api/runs/{waiting}")["input"] == {"secret": "PRIVATE-waiting"}
                call(base, f"/api/runs/{waiting}/cancel", method="POST")

            # With days as well, a run goes when it is past either: the count allows these, the days do not.
            query(database, "UPDATE runs SET created_ms=?1, finished_ms=?1 WHERE id=?2", now - 40 * DAY_MS, runs[4])
            os.environ["REDDINGTON_RETAIN_RUN_COUNT"] = "50"
            os.environ["REDDINGTON_RETAIN_RUN_DAYS"] = "30"
            with launch(binary, database) as base:
                wait_expired(database, runs, "the run past its days did not expire under a wide count")
                assert protection(base)["retention"]["run_days"] == 30 and protection(base)["retention"]["run_count"] == 50
                assert call(base, f"/api/runs/{sixth}")["input"] == {"secret": "PRIVATE-5"}
            assert query(database, "PRAGMA user_version")[0][0] == 66
            for name in ("REDDINGTON_RETAIN_RUN_COUNT", "REDDINGTON_RETAIN_RUN_DAYS"):
                os.environ.pop(name, None)
            bad_counts_stop_the_start(binary, tmp)
    finally:
        for name, value in saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
    print("phase 105 run keep count smoke: ok", json.dumps(report))


if __name__ == "__main__":
    main()
