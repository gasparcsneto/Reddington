"""Review fixes, part 13: with most sandbox slots taken, the janitor removes
what ended runs left, and stops as soon as there is room again."""

import os
import sqlite3
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call

CROWDED = 900


def held(database):
    with sqlite3.connect(database, timeout=30) as ledger:
        return [row[0] for row in ledger.execute("SELECT session_key FROM agent_sandboxes ORDER BY slot")]


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "phase75.sqlite"
        os.environ["REDDINGTON_JANITOR_SECS"] = "1"
        with launch(binary, database) as base:
            assert call(base, "/api/sandboxes")["sandboxes"] == []
            now = int(time.time() * 1000)
            with sqlite3.connect(database, timeout=30) as ledger:
                # One slot short of crowded: sandboxes of runs that are over, all used just now.
                ledger.executemany(
                    "INSERT INTO agent_sandboxes(session_key,workspace_id,run_id,slot,level,bytes,over_quota,created_ms,last_used_ms)"
                    " VALUES(?,?,?,?,'none',0,0,?,?)",
                    [(f"run-{slot + 1}", "default", slot + 1, slot, now, now + slot) for slot in range(CROWDED - 1)])
            time.sleep(4)
            # Used a moment ago and with room left: the janitor leaves them all.
            assert len(held(database)) == CROWDED - 1
            with sqlite3.connect(database, timeout=30) as ledger:
                ledger.execute(
                    "INSERT INTO agent_sandboxes(session_key,workspace_id,run_id,slot,level,bytes,over_quota,created_ms,last_used_ms)"
                    " VALUES('shared-default','default',NULL,?,'none',0,0,?,?)", (CROWDED - 1, now - 5, now - 5))
            deadline = time.time() + 20
            while time.time() < deadline and len(held(database)) >= CROWDED:
                time.sleep(0.3)
            time.sleep(3)
            left = held(database)
            # One pass takes the 25 used longest ago, and with room again nothing more goes.
            assert len(left) == CROWDED - 25, len(left)
            assert "shared-default" in left, "a sandbox that belongs to no run was taken"
            assert "run-25" not in left and "run-26" in left, left[:3]
            listed = call(base, "/api/sandboxes")["sandboxes"]
            assert len(listed) == min(len(left), 500), len(listed)
    print("phase 75 sandbox slots smoke passed")


if __name__ == "__main__":
    main()
