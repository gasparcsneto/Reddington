"""The keep time of runs against a real server: with none set a run keeps
everything; with one set, a run that ended before it loses its input and
outputs on the janitor's timer while the server is idle, stays listed with
its state, times and steps, and refuses what would need the removed data."""

import json
import os
import sqlite3
import subprocess
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, max_schema, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, save, step, transform, wait_run

DAY_MS = 86_400_000
NAMES = ("REDDINGTON_RETAIN_RUN_DAYS", "REDDINGTON_RETAIN_CHAT_DAYS", "REDDINGTON_RETAIN_TRACE_DAYS",
         "REDDINGTON_RETAIN_AUDIT_DAYS", "REDDINGTON_JANITOR_SECS")


def in_files(database, needle):
    """Whether the text is anywhere in the live database files (main file, log, shared memory)."""
    return any(needle.encode() in path.read_bytes() for path in Path(database).parent.glob(Path(database).name + "*"))


def left_files(database, needle, patience=2.0):
    """Whether the text leaves the live database files within a short wait.

    A removal is committed first and the log is emptied right after. A test that
    sees the commit through its own connection can read the files in between,
    where the text is still in the log: measured under load, 5 times in 36, gone
    within 100 ms each time. So what is asked is that it goes, soon.
    """
    deadline = time.monotonic() + patience
    while in_files(database, needle):
        if time.monotonic() >= deadline:
            return False
        time.sleep(0.05)
    return True


def query(database, sql, *args):
    connection = sqlite3.connect(database)
    try:
        with connection:
            return connection.execute(sql, args).fetchall()
    finally:
        connection.close()


def protection(base):
    return call(base, "/api/system/health")["protection"]


def start(base, secret, key=None, status=202):
    payload = {"workflow_id": "p100-kept", "input": {"secret": secret}}
    if key:
        payload["idempotency_key"] = key
    return call(base, "/api/runs", method="POST", status=status, payload=payload)


def check_reads(base, old, new):
    """Every page that reads a run still opens for one whose content is gone."""
    for path in (f"/api/runs/{old}/events", f"/api/runs/{old}/telemetry", f"/api/runs/{old}/profile",
                 f"/api/runs/{old}/timeline", f"/api/runs/{old}/agent-steps", f"/api/runs/{old}/comparisons",
                 f"/api/runs/{old}/delegation-traces", f"/api/runs/{old}/permission-gates", f"/api/runs/{old}/limits",
                 f"/api/runs/compare?run_a={old}&run_b={new}", "/api/runs/history"):
        body = call(base, path)
        assert "PRIVATE-old" not in json.dumps(body), path
    events = call(base, f"/api/runs/{old}/events")
    kinds = [event["kind"] for event in events]
    assert kinds[0] == "run.queued" and kinds[-1] == "run.expired" and "run.succeeded" in kinds, kinds
    history = call(base, "/api/runs/history")
    listed = history["runs"] if isinstance(history, dict) else history
    assert any(item.get("id") == old or item.get("run_id") == old for item in listed), listed


def bad_keep_times_stop_the_start(binary, tmp):
    for value in ("0", "forever", "-7", "", "3651"):
        result = subprocess.run(
            [str(binary)], capture_output=True, text=True, timeout=30,
            env={**os.environ, "REDDINGTON_ADDR": "127.0.0.1:0", "REDDINGTON_DB": str(Path(tmp) / "refused.sqlite"),
                 "REDDINGTON_RETAIN_RUN_DAYS": value})
        assert result.returncode != 0 and "REDDINGTON_RETAIN_RUN_DAYS" in result.stderr, (value, result.stderr[-300:])


def main():
    binary = test_binary()
    report = {}
    saved = {name: os.environ.pop(name, None) for name in NAMES}
    os.environ["REDDINGTON_JANITOR_SECS"] = "1"
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "phase100.sqlite"
            with launch(binary, database) as base:
                save(base, chain("p100-kept", [
                    transform("label", operation="template", template="seen {{input.secret}}", output_field="label")]))
                old = wait_run(base, start(base, "PRIVATE-old", key="p100-key")["run_id"])
                new = wait_run(base, start(base, "PRIVATE-new")["run_id"])
                assert step(old, "label")["output"]["label"] == "seen PRIVATE-old", old
                assert "expired_ms" not in old, old
                # A run that was stopped at a checkpoint, to be continued from it later.
                save(base, chain("p100-saved", [
                    transform("prior", operation="template", template="kept {{input.secret}}", output_field="label"),
                    {"id": "save", "kind": "checkpoint", "checkpoint": {"label": "Saved", "action": "save"}},
                    transform("later", operation="template", template="after {{input.secret}}", output_field="label"),
                ], schema=max_schema()))
                stopped = wait_run(base, call(base, "/api/runs", method="POST", status=202, payload={
                    "workflow_id": "p100-saved", "input": {"secret": "PRIVATE-saved"}, "stop_after": "save"})["run_id"])
                checkpoint = step(stopped, "save")["output"]["checkpoint_id"]
            # Both ended forty days ago.
            now = int(time.time() * 1000)
            for run in (old, stopped):
                query(database, "UPDATE runs SET created_ms=?1, finished_ms=?1 WHERE id=?2", now - 40 * DAY_MS, run["id"])

            # The default: no keep time. Three janitor passes later the run holds what it held.
            with launch(binary, database) as base:
                passes = protection(base)["counters"]["janitor_passes"]
                deadline = time.monotonic() + 10
                while protection(base)["counters"]["janitor_passes"] < passes + 3:
                    assert time.monotonic() < deadline, "the janitor is not running"
                    time.sleep(0.2)
                assert protection(base)["retention"]["run_days"] is None, protection(base)["retention"]
                kept = call(base, f"/api/runs/{old['id']}")
                assert kept["input"] == {"secret": "PRIVATE-old"} and "expired_ms" not in kept, kept
            assert in_files(database, "PRIVATE-old")

            # A keep time of thirty days. No request is sent until the janitor has acted.
            os.environ["REDDINGTON_RETAIN_RUN_DAYS"] = "30"
            with launch(binary, database) as base:
                started = time.monotonic()
                while not query(database, "SELECT 1 FROM events WHERE run_id=?1 AND kind='run.expired'", old["id"]):
                    assert time.monotonic() - started < 10, "the run did not expire while the server was idle"
                    time.sleep(0.1)
                report["idle_expiry_s"] = round(time.monotonic() - started, 2)

                gone = call(base, f"/api/runs/{old['id']}")
                assert gone["expired_ms"] >= now, gone
                assert (gone["state"], gone["finished_ms"], gone["revision"]) == ("succeeded", now - 40 * DAY_MS, 1), gone
                assert gone["input"] == {} and gone["output"] == {}, gone
                assert [item["node_id"] for item in gone["steps"]] == [item["node_id"] for item in old["steps"]]
                assert all(item["state"] == "succeeded" and item["output"] is None for item in gone["steps"]), gone
                assert left_files(database, "PRIVATE-old"), "removed text is still in the live database files"
                assert in_files(database, "PRIVATE-new")

                # The run inside its keep time is whole.
                whole = call(base, f"/api/runs/{new['id']}")
                assert whole["input"] == {"secret": "PRIVATE-new"} and "expired_ms" not in whole, whole
                assert step(whole, "label")["output"]["label"] == "seen PRIVATE-new"

                check_reads(base, old["id"], new["id"])

                # What needs the removed data is refused, and says why.
                refused = call(base, f"/api/runs/{old['id']}/replay", method="POST", status=409)
                assert "past its keep time" in refused["message"] and "start a new run" in refused["message"], refused
                reused = start(base, "PRIVATE-old", key="p100-key", status=409)
                assert "past its keep time" in reused["message"], reused
                again = call(base, f"/api/runs/{new['id']}/replay", method="POST", status=202)
                assert wait_run(base, again["run_id"])["state"] == "succeeded"
                # So is continuing from the checkpoint of such a run: the outputs it would
                # carry over are gone. The checkpoint itself is still listed.
                assert "expired_ms" in call(base, f"/api/runs/{stopped['id']}")
                before = len(call(base, f"/api/workflows/p100-saved/runs"))
                halted = call(base, f"/api/checkpoints/{checkpoint}/resume", method="POST", payload={}, status=409)
                assert "no saved output" in halted["message"], halted
                assert len(call(base, f"/api/workflows/p100-saved/runs")) == before
                assert call(base, f"/api/checkpoints/{checkpoint}")["id"] == checkpoint

                # The pass is in the audit log, with numbers and the policy only.
                passes = [event for event in call(base, "/api/audit?limit=100")["events"]
                          if event["entity_id"] == "history-retention"]
                assert len(passes) == 1, passes
                metadata = passes[0]["metadata_json"]
                metadata = json.loads(metadata) if isinstance(metadata, str) else metadata
                assert metadata["removed"] == {"runs": 2}, metadata
                assert metadata["policy"] == {"chat_days": None, "trace_days": None, "audit_days": None,
                                              "run_days": 30, "run_count": None}, metadata
                assert "PRIVATE" not in json.dumps(passes)
                state = protection(base)
                assert state["retention"]["run_days"] == 30, state["retention"]
                assert state["counters"]["janitor_failures"] == 0, state["counters"]

                # Later passes find nothing more.
                time.sleep(2.5)
                assert len([event for event in call(base, "/api/audit?limit=100")["events"]
                            if event["entity_id"] == "history-retention"]) == 1
            os.environ.pop("REDDINGTON_RETAIN_RUN_DAYS", None)
            bad_keep_times_stop_the_start(binary, tmp)
    finally:
        for name, value in saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
    print("phase 100 run keep time smoke: ok", json.dumps(report))


if __name__ == "__main__":
    main()
