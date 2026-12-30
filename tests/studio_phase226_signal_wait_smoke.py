"""Resume a durable wait without a deadline from the editor and workflow Chat."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
import time

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import chain, step
from studio_phase175_wait_resume_smoke import after, call, ended, pause, resume, save, send, sleeping, start
from studio_phase183_thread_title_smoke import thread


def signal_flow(key):
    return chain(key, [{"id": "pause", "kind": "wait", "wait_for_signal": True}, after()], schema=32)


def check_pending(view):
    wait = step(view, "pause")
    assert wait["state"] == "sleeping" and wait["timer_state"] == "pending"
    assert "wake_ms" not in wait, wait
    assert step(view, "after")["state"] == "waiting", view


def check_invalid_waits(base):
    ambiguous = signal_flow("signal-invalid-duration")
    ambiguous["nodes"][1].update(wait_ms=1000, node_version=2)
    invalid = call(base, "/api/workflows", method="POST", status=400,
                   payload={"workflow": ambiguous, "expected_revision": None})
    assert "does not support version 2 with its current settings" in invalid["message"]
    legacy = signal_flow("signal-invalid-schema")
    legacy["schema_version"] = 31
    call(base, "/api/workflows", method="POST", status=400,
         payload={"workflow": legacy, "expected_revision": None})


def restore_timed_schema(database):
    # Represent the previous schema faithfully while retaining a real timer.
    with sqlite3.connect(database) as connection:
        connection.executescript("""
            ALTER TABLE workflow_wait_timers RENAME TO waits_nullable;
            CREATE TABLE workflow_wait_timers (
                run_id INTEGER NOT NULL,
                node_id TEXT NOT NULL,
                epoch INTEGER NOT NULL,
                armed_ms INTEGER NOT NULL CHECK(armed_ms>=0),
                wake_ms INTEGER NOT NULL CHECK(wake_ms>armed_ms AND wake_ms<=253402300799999),
                state TEXT NOT NULL CHECK(state IN ('pending','resumed','cancelled')),
                PRIMARY KEY (run_id,node_id),
                FOREIGN KEY (run_id,node_id) REFERENCES steps(run_id,node_id)
            );
            INSERT INTO workflow_wait_timers(run_id,node_id,epoch,armed_ms,wake_ms,state)
            SELECT run_id,node_id,epoch,armed_ms,wake_ms,state FROM waits_nullable;
            DROP TABLE waits_nullable;
            CREATE INDEX workflow_wait_due ON workflow_wait_timers(wake_ms,run_id,node_id)
              WHERE state='pending';
        """)


def migration_and_restart(root):
    binary = test_binary()
    database = root / "signal-migration.sqlite"
    with launch(binary, database) as base:
        save(base, chain("signal-migration-timed", [pause(), after()]))
        timed = start(base, "signal-migration-timed")
        wake = step(sleeping(base, timed), "pause")["wake_ms"]
    restore_timed_schema(database)
    with launch(binary, database) as base:
        assert step(sleeping(base, timed), "pause")["wake_ms"] == wake
        assert resume(base, timed)[0] == 200
        assert ended(base, timed)["state"] == "succeeded"
        save(base, signal_flow("resume-with-signal"))
        held = start(base, "resume-with-signal", {"order": 7})
        check_pending(sleeping(base, held))
    with launch(binary, database) as base:
        check_pending(sleeping(base, held))
        assert resume(base, held, node="after")[0] == 409
        with ThreadPoolExecutor(2) as pool:
            outcomes = list(pool.map(lambda value: resume(base, held, payload={"value": value})[0], [1, 2]))
        assert sorted(outcomes) == [200, 409], outcomes
        finished = ended(base, held)
        result = step(finished, "after")["output"]
        assert result["order"] == 7 and result["after"] is True
        assert result["resumed"]["body"]["value"] in (1, 2)
        assert step(finished, "after")["attempt"] == 1
        cancelled = start(base, "resume-with-signal")
        check_pending(sleeping(base, cancelled))
        call(base, f"/api/runs/{cancelled}/cancel", method="POST", payload={})
        assert resume(base, cancelled)[0] == 409
        assert step(ended(base, cancelled), "pause")["timer_state"] == "cancelled"


def check_chat(base):
    flow = signal_flow("signal-chat")
    save(base, flow)
    for streaming in (False, True):
        session = thread(base, mode="workflow", workflow_id=flow["id"], provider_id=None)
        uri = f"/api/chat/sessions/{session}/messages"
        before = time.monotonic()
        if streaming:
            status, events = send(base, uri + "/stream", method="POST", payload={"content": "Wait here."})
            assert status == 200 and "event: done" in events, (status, events)
            assert "waiting for an editor to resume it" in events
            run_event = next(block for block in events.split("\n\n") if block.startswith("event: run\n"))
            line = next(line for line in run_event.splitlines() if line.startswith("data: "))
            run_id = json.loads(line[6:])["run_id"]
        else:
            message = call(base, uri, method="POST", payload={"content": "Wait here."})["assistant"]
            assert "waiting for an editor to resume it" in message["content"]
            run_id = message["run_id"]
        assert time.monotonic() - before < 10, "Chat did not release its signal wait"
        check_pending(sleeping(base, run_id))
        assert resume(base, run_id)[0] == 200
        assert ended(base, run_id)["state"] == "succeeded"


def check_browser(base):
    workflow = chain("signal-wait-editor", [pause(), after()], schema=32)
    for index, node in enumerate(workflow["nodes"]):
        node["position"] = {"x": 95 + 310 * index, "y": 175}
    save(base, workflow)
    script = Path(__file__).parent / "e2e" / "phase226_signal_wait.cjs"
    subprocess.run(["node", str(script)], check=True, timeout=100,
                   env={**os.environ, "REDDINGTON_PHASE226_BASE": base})


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder:
        root = Path(folder)
        migration_and_restart(root)
        with launch(test_binary(), root / "signal-studio.sqlite") as base:
            if args.browser:
                check_browser(base)
            check_invalid_waits(base)
            check_chat(base)
    print(json.dumps({"studio_phase226_signal_wait": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
