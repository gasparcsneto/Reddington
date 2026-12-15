"""Exercise local routine supervision using authenticated HTTP and SQLite on loopback."""

from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
from time import monotonic, sleep, time_ns
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary

OPT_IN = "REDDINGTON_ROUTINE_PROFILES"
ROOT = "/api/agents/{profile}/routines/schedules"
ITEM = ROOT + "/review"


def enroll(base, profile, token, anchor):
    item = ITEM.format(profile=profile)
    call(base, ROOT.format(profile=profile), token=token, method="POST", status=201,
         payload={"key": "review", "definition": {
             "title": "Fixture review", "schedule": {"anchor_ms": anchor},
         }})
    enabled = call(base, item + "/commands", token=token, method="POST",
                   payload={"expected_revision": 1, "change": {"command": "enable"}})
    assert enabled["enabled"] and enabled["next_ms"] == anchor


def history(base, profile, token):
    return call(base, ITEM.format(profile=profile), token=token)


def seed_due(database, past):
    # Cross the wall-clock boundary deterministically before starting the supervisor.
    with closing(sqlite3.connect(database)) as db, db:
        changed = db.execute(
            "UPDATE profile_routines SET anchor_ms=?,next_ms=? WHERE routine_key='review' AND revision=2",
            (past, past),
        )
        assert changed.rowcount == 2


def wait_for_occurrence(base, token):
    deadline = monotonic() + 6
    while True:
        result = history(base, "alpha", token)
        if result["occurrences"]["items"]:
            return result
        assert monotonic() < deadline, "the local supervisor did not record the due occurrence"
        sleep(0.05)


def test_invalid_config(binary, path):
    env = os.environ | {
        "REDDINGTON_ADDR": "127.0.0.1:0",
        "REDDINGTON_DB": str(path),
        OPT_IN: "alpha,unconfigured",
    }
    process = subprocess.run([str(binary)], env=env, capture_output=True, text=True, timeout=8)
    assert process.returncode != 0
    assert "routine profiles must name distinct authenticated profiles" in process.stderr
    assert "unconfigured" not in process.stderr


def main():
    with TemporaryDirectory(prefix="reddington-routines-supervisor-") as directory, patch.dict(os.environ):
        root = Path(directory)
        auth = root / "auth.json"
        database = root / "routines.sqlite"
        secrets = auth_file(auth)
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        os.environ.pop(OPT_IN, None)
        binary = test_binary()
        with launch(binary, database, worker_mode="external") as base:
            anchor = time_ns() // 1_000_000 + 120_000
            for profile in ("alpha", "beta"):
                enroll(base, profile, signin(base, profile, secrets[profile]), anchor)
        due = time_ns() // 1_000_000 - 5_000
        seed_due(database, due)
        with launch(binary, database, worker_mode="external") as base:
            alpha = signin(base, "alpha", secrets["alpha"])
            before = history(base, "alpha", alpha)
            assert before["routine"]["next_ms"] == due and not before["decisions"]["items"]
            assert not before["occurrences"]["items"]

        test_invalid_config(binary, database)
        os.environ[OPT_IN] = "alpha"
        with launch(binary, database, worker_mode="external") as base:
            alpha = signin(base, "alpha", secrets["alpha"])
            beta = signin(base, "beta", secrets["beta"])
            result = wait_for_occurrence(base, alpha)
            assert len(result["decisions"]["items"]) == len(result["occurrences"]["items"]) == 1
            occurrence = result["occurrences"]["items"][0]
            assert occurrence["scheduled_ms"] == due and occurrence["kind"] == "scheduled"
            assert occurrence["revision"] == 2 and result["routine"]["revision"] == 2
            assert result["routine"]["next_ms"] is None and result["routine"]["processed_through_ms"] == due
            denied = history(base, "beta", beta)
            assert denied["routine"]["next_ms"] == due and not denied["decisions"]["items"]
            assert not denied["occurrences"]["items"]
        with launch(binary, database, worker_mode="external") as base:
            alpha = signin(base, "alpha", secrets["alpha"])
            assert history(base, "alpha", alpha) == result
        with closing(sqlite3.connect(database)) as db:
            for table in ("workflows", "runs", "agent_turns", "model_turns", "agent_delegations", "effects"):
                assert db.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0] == 0
    print(json.dumps({"routines_supervisor": "passed", "checks": [
        "opt_in", "invalid_config", "server_profile_scope", "real_process_occurrence",
        "restart_and_deduplication", "no_dispatch",
    ]}))


if __name__ == "__main__":
    main()
