"""Prove schedule alias equivalence, committed one-shots and the Canvas form."""

import argparse
import datetime
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import time
from zoneinfo import ZoneInfo

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call
from studio_phase78_schedule_zone_smoke import workflow
from studio_phase157_one_shot_schedule_smoke import register, shown, tick


def check_retained_receipt(base):
    key = "alias-relative-once"
    first, revision = register(base, "in:90m", key)
    alias, revision = register(base, "in 1h30m", key, revision)
    due = first["next_run_at"]
    assert first["id"] == alias["id"] and alias["next_run_at"] == due, alias
    path = f"/api/triggers/{first['id']}"
    edited = call(base, path, method="PATCH", payload={"schedule_expr": "in:5400s"})
    assert edited["next_run_at"] == due, edited
    assert tick(base, due - 1)["fired"] == []
    assert len(tick(base, due)["fired"]) == 1
    fired = shown(base, first)
    assert fired["trigger_count"] == 1 and fired.get("next_run_at") is None, fired
    same, _ = register(base, "in:1h30m", key, revision)
    patched = call(base, path, method="PATCH", payload={"schedule_expr": "in 90 minutes"})
    assert same.get("next_run_at") is None and patched.get("next_run_at") is None
    assert tick(base, due + 86_400_000)["fired"] == []


def check_zones_and_routines(base):
    zone = "America/New_York"
    hour = (datetime.datetime.now(ZoneInfo(zone)).hour + 3) % 24
    phrase = f"monday, wednesday and friday at {hour:02}:30"
    key = "alias-zoned-weekdays"
    document = {**workflow(phrase, key), "schema_version": 32, "time_zone": zone}
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document})
    native = call(base, "/api/triggers/sync", method="POST", payload={"workflow_id": key, "workflow": document})["triggers"][0]
    reference, _ = register(base, f"TZ={zone} 30 {hour} * * 1,3,5", "alias-reference-cron")
    assert native["schedule_expr"] == f"TZ={zone} {phrase}", native
    assert native["next_run_at"] == reference["next_run_at"], (native, reference)
    local = datetime.datetime.fromtimestamp(native["next_run_at"] / 1000, ZoneInfo(zone))
    assert (local.hour, local.minute) == (hour, 30) and local.weekday() in (0, 2, 4), local

    for index, alias in enumerate(("in 1h30m", "every 1h30m", "every hour", "2027-01-05T09:00Z")):
        item = {**document, "id": f"alias-no-zone-{index}", "name": "Alias offset"}
        item["nodes"] = [{**document["nodes"][0], "trigger": {"trigger_type": "schedule", "schedule": alias}},
                         *document["nodes"][1:]]
        call(base, "/api/workflows", method="POST", status=201, payload={"workflow": item})
        result = call(base, "/api/triggers/sync", method="POST", payload={"workflow_id": item["id"], "workflow": item})
        assert result["triggers"][0]["schedule_expr"] == alias, result

    draft = {"id": "alias-routine", "name": "Relative interval", "workflow_id": key,
             "permission_mode": "full_access", "enabled": True, "input": {},
             "trigger": {"trigger_type": "schedule", "schedule": "in 1h30m"}}
    routine = call(base, "/api/routines", method="POST", status=201, payload=draft)
    update = {key: draft[key] for key in ("name", "workflow_id", "permission_mode", "input", "trigger")}
    update["trigger"]["schedule"] = "in:90m"
    same = call(base, "/api/routines/alias-routine", method="PUT", payload=update)
    assert same["next_ms"] == routine["next_ms"], (same, routine)


def check_consumed_routine(binary, database):
    path = "/api/routines/alias-routine-once"
    with launch(binary, database) as base:
        document = workflow("@every 1h", "alias-routine-once-workflow")
        call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document})
        update = {"name": "One routine slot", "workflow_id": document["id"],
                  "permission_mode": "full_access", "input": {},
                  "trigger": {"trigger_type": "schedule", "schedule": "in 2s"}}
        routine = call(base, "/api/routines", method="POST", status=201,
                       payload={**update, "id": "alias-routine-once", "enabled": True})
        assert routine["next_ms"] is not None, routine
        deadline = time.monotonic() + 15
        while True:
            current = call(base, path)
            history = call(base, path + "/runs")
            if current["next_ms"] is None and history:
                break
            assert time.monotonic() < deadline, (current, history)
            time.sleep(0.1)
        assert len(history) == 1 and history[0]["trigger_source"] == "schedule", history
        update["trigger"]["schedule"] = "in:2s"
        assert call(base, path, method="PUT", payload=update)["next_ms"] is None

    with launch(binary, database) as base:
        # Observe at least one old interval and two supervisor ticks after restart.
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline:
            assert call(base, path)["next_ms"] is None
            seen = call(base, path + "/runs")
            assert [entry["id"] for entry in seen] == [history[0]["id"]], seen
            time.sleep(0.1)


def check_ambiguous_phrases(base):
    for phrase in ("monday morning", "every day at 9-ish", "every weekday at 13am", "in 2m1h",
                   "in 30m jitter:5m", "TZ=UTC every 30m", "in 365d1s"):
        answer = call(base, "/api/workflows", method="POST", status=400,
                      payload={"workflow": workflow(phrase, "ambiguous-alias")})
        assert answer["message"], (phrase, answer)


def check_browser(base):
    document = workflow("0 9 * * 1", "schedule-alias-in-canvas")
    for index, node in enumerate(document["nodes"]):
        node["position"] = {"x": 100 + 320 * index, "y": 180}
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document})
    script = Path(__file__).parent / "e2e" / "phase230_schedule_formats.cjs"
    subprocess.run(["node", str(script)], check=True, timeout=100,
                   env={**os.environ, "REDDINGTON_PHASE230_BASE": base})


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    os.environ["REDDINGTON_TRIGGER_SCHEDULER"] = "off"
    with TemporaryDirectory() as folder:
        root = Path(folder)
        if args.browser:
            with launch(test_binary(), root / "studio.sqlite") as base:
                check_browser(base)
        with launch(test_binary(), root / "schedule.sqlite") as base:
            check_retained_receipt(base)
            check_zones_and_routines(base)
            check_ambiguous_phrases(base)
        check_consumed_routine(test_binary(), root / "routine.sqlite")
    print(json.dumps({"studio_phase230_schedule_formats": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
