"""Qualify an explicit cron year and moving calendar days through the real server."""

import argparse
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase157_one_shot_schedule_smoke import ms, register, shown, tick
from studio_phase60_stop_and_respond_smoke import call, wait_run
from studio_phase78_schedule_zone_smoke import workflow


ZONE = "America/New_York"
CRON = "0 15 9 ? JAN MON#2 2031"
RULE = f"TZ={ZONE} {CRON}"


def check_server(base):
    due = ms(2031, 1, 13, 14, 15)
    registration, _ = register(base, RULE, "p235-second-monday")
    assert registration["next_run_at"] == due, registration
    assert tick(base, due - 1)["fired"] == []
    result = tick(base, due)["fired"]
    assert len(result) == 1, result
    finished = shown(base, registration)
    assert finished["trigger_count"] == 1 and finished.get("next_run_at") is None, finished
    event, = call(base, f"/api/triggers/{registration['id']}/events")
    assert wait_run(base, event["run_id"])["state"] == "succeeded", event
    assert tick(base, ms(2032, 1, 31, 12))["fired"] == []

    draft = {"id": "p235-routine", "name": "Last workday", "workflow_id": "p235-second-monday",
             "permission_mode": "full_access", "enabled": True, "input": {},
             "trigger": {"trigger_type": "schedule", "schedule": "0 0 9 LW FEB ? 2032"}}
    routine = call(base, "/api/routines", method="POST", status=201, payload=draft)
    assert routine["next_ms"] == ms(2032, 2, 27, 9), routine
    for expression in ("0 9 ? * ?", "0 9 32W * ?", "0 9 ? * MON#6", "0 0 9 L JAN ? 2200"):
        response = call(base, "/api/workflows", method="POST", status=400,
                        payload={"workflow": workflow(expression, "p235-refused")})
        assert response["message"], response
    return registration


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    os.environ["REDDINGTON_TRIGGER_SCHEDULER"] = "off"
    with TemporaryDirectory() as folder:
        root = Path(folder)
        if args.browser:
            with launch(test_binary(), root / "browser.sqlite") as base:
                draft = workflow("0 9 * * MON", "p235-edit")
                for index, node in enumerate(draft["nodes"]):
                    node["position"] = {"x": 100 + 320 * index, "y": 180}
                call(base, "/api/workflows", method="POST", status=201, payload={"workflow": draft})
                script = Path(__file__).parent / "e2e" / "phase230_schedule_formats.cjs"
                subprocess.run(["node", str(script)], check=True, timeout=100, env={**os.environ,
                               "REDDINGTON_PHASE230_BASE": base, "REDDINGTON_TEST_SCHEDULE": CRON,
                               "REDDINGTON_TEST_SCHEDULE_ZONE": ZONE})
        with launch(test_binary(), root / "server.sqlite") as base:
            registration = check_server(base)
        with launch(test_binary(), root / "server.sqlite") as base:
            view = shown(base, registration)
            assert view["trigger_count"] == 1 and view.get("next_run_at") is None, view
            assert tick(base, ms(2032, 1, 31, 12))["fired"] == []
    print(json.dumps({"studio_phase235_calendar_cron": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
