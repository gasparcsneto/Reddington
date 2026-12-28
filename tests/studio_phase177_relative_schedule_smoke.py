"""A schedule that fires once, a length of time after it is set (`in:30m`).

Through the real server. Checked here: the server's own scheduler fires it
that long after the line was set, and never again; the time is counted from
when the line is first set on a trigger, so saving the same line again, or a
change that leaves the line as it is, does not move it; a new line, or a
trigger turned on again, counts from then; a fired one stays fired; what is
refused; the line is registered as written under a workflow time zone; and
the same on a routine, where a run by hand leaves the time waiting.
"""
import json
import os
import sqlite3
import sys
import time
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase157_one_shot_schedule_smoke import register, shown, stamp, tick
from studio_phase60_stop_and_respond_smoke import call, wait_run
from studio_phase78_schedule_zone_smoke import workflow

CHECKS = 0
MINUTE, HOUR, DAY = 60_000, 3_600_000, 86_400_000


def check(condition, detail=None):
    global CHECKS
    assert condition, detail
    CHECKS += 1


def now():
    return int(time.time() * 1000)


def counted(length, before, after, due):
    """Whether `due` is `length` after a moment between `before` and `after`."""
    return before + length <= due <= after + length


def fired_by_the_scheduler(base):
    """The server's own loop fires it that long after it was set, once."""
    before = now()
    registration, revision = register(base, "in:3s", "p177-soon")
    due = registration["next_run_at"]
    check(counted(3_000, before, now(), due), (before, due, now()))
    check(registration["next_run_preview"] == f"once, 3s after it was set · next {stamp(due)}", registration["next_run_preview"])
    deadline = time.time() + 20
    while shown(base, registration)["trigger_count"] == 0:
        assert time.time() < deadline, shown(base, registration)
        time.sleep(0.1)
    after = shown(base, registration)
    # Not before its time, and with nothing ahead.
    check(after["last_triggered_at"] >= due and after["trigger_count"] == 1, (after, due))
    check(after.get("next_run_at") is None and after["enabled"] is True, after)
    check(after["next_run_preview"] == "once, 3s after it was set · no further run", after["next_run_preview"])
    events = call(base, f"/api/triggers/{registration['id']}/events")
    check(len(events) == 1 and events[0]["status"] == "succeeded", events)
    run = wait_run(base, events[0]["run_id"])
    check(run["state"] == "succeeded" and run["steps"][0]["output"]["schedule"]["expr"] == "in:3s", run)
    # Left to itself, ticked by hand years later, and saved again as it is: it stays fired.
    time.sleep(2.5)
    check(tick(base, due + 10 * 365 * DAY)["fired"] == [])
    again, _ = register(base, "in:3s", "p177-soon", revision)
    check(again["id"] == registration["id"] and again.get("next_run_at") is None, again)
    time.sleep(4)
    check(shown(base, registration)["trigger_count"] == 1)
    check(len(call(base, f"/api/triggers/{registration['id']}/events")) == 1)


def counted_from_when_the_line_is_set(base):
    """With the scheduler off, time is whatever the tick is told."""
    before = now()
    first, revision = register(base, "in:30m", "p177-wait")
    due = first["next_run_at"]
    check(counted(30 * MINUTE, before, now(), due), (before, due))
    check(first["next_run_preview"] == f"once, 30m after it was set · next {stamp(due)}", first["next_run_preview"])
    # Saved again as it is, a moment later: the time has not moved.
    time.sleep(1.1)
    again, revision = register(base, "in:30m", "p177-wait", revision)
    check(again["id"] == first["id"] and again["next_run_at"] == due, (again, due))
    # Nor by a change that leaves the line as it is.
    for payload in ({"enabled": True}, {"schedule_expr": "in:30m"}, {"schedule_expr": " in:30m "}):
        patched = call(base, f"/api/triggers/{first['id']}", method="PATCH", payload=payload)
        check(patched["next_run_at"] == due and patched["schedule_expr"] == "in:30m", (payload, patched))
    # A moment before, nothing; at its time it fires; later, never again.
    tick(base, due - 1)
    check(shown(base, first)["trigger_count"] == 0)
    tick(base, due)
    after = shown(base, first)
    check(after["trigger_count"] == 1 and after.get("next_run_at") is None, after)
    check(after["next_run_preview"] == "once, 30m after it was set · no further run", after["next_run_preview"])
    tick(base, due + 10 * 365 * DAY)
    check(shown(base, first)["trigger_count"] == 1)
    # Fired, the same line saved again stays fired: it is not a schedule that repeats on every save.
    again, revision = register(base, "in:30m", "p177-wait", revision)
    check(again.get("next_run_at") is None and again["trigger_count"] == 1, again)
    patched = call(base, f"/api/triggers/{first['id']}", method="PATCH", payload={"schedule_expr": "in:30m"})
    check(patched.get("next_run_at") is None, patched)

    # A new line counts from when it is set.
    time.sleep(1.1)
    before = now()
    moved, revision = register(base, "in:2h", "p177-wait", revision)
    later = moved["next_run_at"]
    check(moved["id"] == first["id"] and counted(2 * HOUR, before, now(), later), (before, moved))
    # Paused, it has no next run and is not fired; turned on again, it counts from then.
    paused = call(base, f"/api/triggers/{first['id']}", method="PATCH", payload={"enabled": False})
    check(paused.get("next_run_at") is None and "no further run" not in paused["next_run_preview"], paused)
    tick(base, later + DAY)
    check(shown(base, first)["trigger_count"] == 1)
    time.sleep(1.1)
    before = now()
    resumed = call(base, f"/api/triggers/{first['id']}", method="PATCH", payload={"enabled": True})
    anew = resumed["next_run_at"]
    check(counted(2 * HOUR, before, now(), anew) and anew > later, (later, resumed))
    tick(base, anew - 1)
    check(shown(base, first)["trigger_count"] == 1)
    tick(base, anew)
    check(shown(base, first)["trigger_count"] == 2 and shown(base, first).get("next_run_at") is None)

    # The line changed by hand on the trigger: from one that fired to another length, and to a date.
    before = now()
    patched = call(base, f"/api/triggers/{first['id']}", method="PATCH", payload={"schedule_expr": "in:45s"})
    check(counted(45_000, before, now(), patched["next_run_at"]), patched)
    patched = call(base, f"/api/triggers/{first['id']}", method="PATCH", payload={"schedule_expr": "at:2031-03-10T12:00:00Z"})
    check(patched["next_run_preview"].startswith("once at 2031-03-10T12:00:00Z · next"), patched)
    before = now()
    patched = call(base, f"/api/triggers/{first['id']}", method="PATCH", payload={"schedule_expr": "in:45s"})
    check(counted(45_000, before, now(), patched["next_run_at"]), patched)


def every_length(base):
    for line, length in [("in:90s", 90_000), ("in:1s", 1_000), ("in:15m", 15 * MINUTE), ("in:2h", 2 * HOUR), ("in:1d", DAY), ("in:365d", 365 * DAY)]:
        before = now()
        registration, _ = register(base, line, "p177-" + line[3:])
        check(counted(length, before, now(), registration["next_run_at"]), (line, registration))
    # A space after the colon is the same line.
    before = now()
    document = workflow("in: 10m", "p177-spaced")
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document, "expected_revision": None})
    spaced = call(base, "/api/triggers/sync", method="POST", payload={"workflow_id": "p177-spaced", "workflow": document})["triggers"][0]
    check(counted(10 * MINUTE, before, now(), spaced["next_run_at"]), spaced)
    # Other schedules are what they were.
    every, _ = register(base, "@every 15m", "p177-every")
    check(every["next_run_preview"].startswith("every 15m · next"), every)
    once, _ = register(base, "at:2020-01-01T00:00:00Z", "p177-behind")
    check(once.get("next_run_at") is None and once["next_run_preview"] == "once at 2020-01-01T00:00:00Z · no further run", once)


def under_a_workflow_time_zone(base):
    """A length of time follows no clock: the workflow's zone is not written before it."""
    document = {**workflow("in:30m", "p177-zoned"), "schema_version": 32, "time_zone": "America/Sao_Paulo"}
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document, "expected_revision": None})
    before = now()
    registration = call(base, "/api/triggers/sync", method="POST", payload={"workflow_id": "p177-zoned", "workflow": document})["triggers"][0]
    check(registration["schedule_expr"] == "in:30m", registration)
    check(counted(30 * MINUTE, before, now(), registration["next_run_at"]), registration)
    patched = call(base, f"/api/triggers/{registration['id']}", method="PATCH", payload={"schedule_expr": "in:30m"})
    check(patched["schedule_expr"] == "in:30m" and patched["next_run_at"] == registration["next_run_at"], patched)


def refused(base):
    form = "in: needs a length of time such as 90s, 30m, 2h or 1d, from 1 second to 365 days"
    for expression, reason in [
        ("in:", form), ("in:soon", form), ("in:30", form), ("in:0m", form), ("in:-5m", form), ("in:1w", form),
        ("in:366d", form), ("in:1h30m", form), ("in:30m and more", form), ("in:1.5h", form), ("in:m", form),
        ("in:30 m", form), ("in:99999999999999999999d", form),
        ("TZ=America/Sao_Paulo in:30m", "a time zone applies to a cron line or to at:, not to a length of time"),
        ("CRON_TZ=UTC in:30m", "a time zone applies to a cron line or to at:, not to a length of time"),
    ]:
        answer = call(base, "/api/workflows", method="POST", status=400,
                      payload={"workflow": workflow(expression, "p177-refused"), "expected_revision": None})
        check(answer["message"] == reason, (expression, answer))
    registration, _ = register(base, "in:30m", "p177-patched")
    for expression in ("in:soon", "in:0s", "TZ=UTC in:30m"):
        call(base, f"/api/triggers/{registration['id']}", method="PATCH", status=400, payload={"schedule_expr": expression})
    check(shown(base, registration)["next_run_at"] == registration["next_run_at"], shown(base, registration))


def due_of(routine):
    return routine.get("next_ms")


def on_a_routine(base):
    document = workflow("@every 1h", "p177-routine-flow")
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document, "expected_revision": None})
    draft = {"id": "p177-routine", "name": "Later", "workflow_id": "p177-routine-flow", "permission_mode": "full_access",
             "enabled": True, "input": {}, "trigger": {"trigger_type": "schedule", "schedule": "in:30m"}}
    before = now()
    routine = call(base, "/api/routines", method="POST", status=201, payload=draft)
    due = due_of(routine)
    check(counted(30 * MINUTE, before, now(), due), routine)
    update = {key: draft[key] for key in ("name", "workflow_id", "permission_mode", "input", "trigger")}
    # Saved again with the same line, renamed, turned on while on: the time has not moved.
    time.sleep(1.1)
    check(due_of(call(base, "/api/routines/p177-routine", method="PUT", payload=update)) == due)
    check(due_of(call(base, "/api/routines/p177-routine", method="PUT", payload={**update, "name": "Later still"})) == due)
    check(due_of(call(base, "/api/routines/p177-routine/enable", method="POST", payload={})) == due)
    # Run by hand, it runs, and its time is still waiting.
    ran = call(base, "/api/routines/p177-routine/run", method="POST", payload={})
    check("run_id" in json.dumps(ran), ran)
    check(due_of(call(base, "/api/routines/p177-routine")) == due, call(base, "/api/routines/p177-routine"))
    # A new line counts from when it is set.
    before = now()
    changed = call(base, "/api/routines/p177-routine", method="PUT", payload={**update, "trigger": {"trigger_type": "schedule", "schedule": "in:2h"}})
    check(counted(2 * HOUR, before, now(), due_of(changed)), changed)
    # Turned off, nothing is due; turned on again, it counts from then.
    check(due_of(call(base, "/api/routines/p177-routine/disable", method="POST", payload={})) is None)
    time.sleep(1.1)
    before = now()
    resumed = call(base, "/api/routines/p177-routine/enable", method="POST", payload={})
    check(counted(2 * HOUR, before, now(), due_of(resumed)) and due_of(resumed) > due_of(changed), (changed, resumed))
    # Created off, nothing is due.
    off = call(base, "/api/routines", method="POST", status=201, payload={**draft, "id": "p177-routine-off", "enabled": False})
    check(due_of(off) is None, off)
    answer = call(base, "/api/routines", method="POST", status=400,
                  payload={**draft, "id": "p177-routine-bad", "trigger": {"trigger_type": "schedule", "schedule": "in:soon"}})
    check("in: needs a length of time" in answer["message"], answer)


def a_routine_fired_by_the_scheduler(base):
    document = workflow("@every 1h", "p177-routine-soon-flow")
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document, "expected_revision": None})
    before = now()
    routine = call(base, "/api/routines", method="POST", status=201, payload={
        "id": "p177-routine-soon", "name": "Soon", "workflow_id": "p177-routine-soon-flow", "permission_mode": "full_access",
        "enabled": True, "input": {}, "trigger": {"trigger_type": "schedule", "schedule": "in:2s"}})
    due = due_of(routine)
    check(counted(2_000, before, now(), due), routine)
    deadline = time.time() + 20
    while not call(base, "/api/routines/p177-routine-soon/runs"):
        assert time.time() < deadline, call(base, "/api/routines/p177-routine-soon")
        time.sleep(0.1)
    time.sleep(3)
    runs = call(base, "/api/routines/p177-routine-soon/runs")
    check(len(runs) == 1 and runs[0]["trigger_source"] == "schedule", runs)
    after = call(base, "/api/routines/p177-routine-soon")
    check(due_of(after) is None and after["enabled"] is True and after["last_run_ms"] >= due, (after, due))
    # Saved again with the same line, it stays fired.
    update = {key: after[key] for key in ("name", "workflow_id", "permission_mode", "input", "trigger")}
    check(due_of(call(base, "/api/routines/p177-routine-soon", method="PUT", payload=update)) is None)
    time.sleep(3)
    check(len(call(base, "/api/routines/p177-routine-soon/runs")) == 1)


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "scheduler.sqlite"
        with launch(binary, database) as base:
            fired_by_the_scheduler(base)
            a_routine_fired_by_the_scheduler(base)
        os.environ["REDDINGTON_TRIGGER_SCHEDULER"] = "off"
        try:
            with launch(binary, Path(tmp) / "by-hand.sqlite") as base:
                counted_from_when_the_line_is_set(base)
                every_length(base)
                under_a_workflow_time_zone(base)
                refused(base)
                on_a_routine(base)
        finally:
            os.environ.pop("REDDINGTON_TRIGGER_SCHEDULER", None)
        # No change to the database's layout.
        with closing(sqlite3.connect(database)) as connection:
            check(connection.execute("PRAGMA user_version").fetchone()[0] == 72)
    print(f"phase 177 relative schedule smoke passed ({CHECKS} checks)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
