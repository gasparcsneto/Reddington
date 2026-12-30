"""A cron line that begins with a seconds field (`30 0 9 * * *` is 09:00:30).

Through the real server. Checked here: the server's own scheduler fires a
trigger and a routine written `*/2 * * * * *`, never before a time of the
line and never more often than its times; with the scheduler off and the
tick told the time, each time of a line runs once and at its second, through
saves and a restart; the line under a workflow time zone and with a jitter;
a line of five fields, and one of six whose seconds are 0, fire as the minute
begins; what is refused; and what the n8n converter makes of a seconds field.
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
SECOND, MINUTE, HOUR, DAY = 1_000, 60_000, 3_600_000, 86_400_000
FORM = ("schedule must be `@every 15m`, `interval:60`, `@daily`, `every monday 9am`, `in 1h30m` "
        "or a cron expression of 5 fields (or 6, with the seconds first), with `TZ=zone` before a "
        "clock-based line for a time zone. A seventh field specifies the year")
HALF_PAST = "30 0 * * * *"


def check(condition, detail=None):
    global CHECKS
    assert condition, detail
    CHECKS += 1


def now():
    return int(time.time() * 1000)


def fired_at(base, registration, due, detail=None):
    """Fires nothing a millisecond early and once at `due`; says the time after.

    Told a time, a tick fires whatever is due by it, and another trigger saved
    in the same database may be: only this one's count is looked at.
    """
    count = shown(base, registration)["trigger_count"]
    tick(base, due - 1)
    check(shown(base, registration)["trigger_count"] == count, detail)
    tick(base, due)
    after = shown(base, registration)
    check(after["trigger_count"] == count + 1 and after["next_run_at"] > due, (detail, after))
    tick(base, due)
    check(shown(base, registration)["trigger_count"] == count + 1, detail)
    return after["next_run_at"]


def fired_by_the_scheduler(base):
    """The server's own loop fires it at the line's seconds."""
    line = "*/2 * * * * *"
    before = now()
    registration, _ = register(base, line, "p181-soon")
    due = registration["next_run_at"]
    check(before < due <= now() + 2 * SECOND and due % (2 * SECOND) == 0, (before, due))
    check(registration["next_run_preview"] == f"cron {line} · next {stamp(due)}", registration["next_run_preview"])
    deadline = time.time() + 40
    while shown(base, registration)["trigger_count"] < 3:
        assert time.time() < deadline, shown(base, registration)
        time.sleep(0.1)
    call(base, f"/api/triggers/{registration['id']}", method="PATCH", payload={"enabled": False})
    events = sorted(call(base, f"/api/triggers/{registration['id']}/events"), key=lambda event: event["created_at"])
    check(len(events) >= 3 and all(event["status"] == "succeeded" for event in events), events)
    # Not before the line's time, and no more runs than the line has times.
    check(events[0]["created_at"] >= due, (events[0], due))
    check(len(events) <= (events[-1]["created_at"] - due) // (2 * SECOND) + 1, (events, due))
    run = wait_run(base, events[0]["run_id"])
    check(run["state"] == "succeeded" and run["steps"][0]["output"]["schedule"]["expr"] == line, run)
    # Off, it has nothing due and stays so.
    count = shown(base, registration)["trigger_count"]
    time.sleep(4)
    check(shown(base, registration)["trigger_count"] == count and shown(base, registration).get("next_run_at") is None)


def a_routine_fired_by_the_scheduler(base):
    document = workflow("@every 1h", "p181-routine-soon-flow")
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document, "expected_revision": None})
    before = now()
    routine = call(base, "/api/routines", method="POST", status=201, payload={
        "id": "p181-routine-soon", "name": "Soon", "workflow_id": "p181-routine-soon-flow", "permission_mode": "full_access",
        "enabled": True, "input": {}, "trigger": {"trigger_type": "schedule", "schedule": "*/2 * * * * *"}})
    due = routine["next_ms"]
    check(before < due <= now() + 2 * SECOND and due % (2 * SECOND) == 0, routine)
    deadline = time.time() + 40
    while len(call(base, "/api/routines/p181-routine-soon/runs")) < 2:
        assert time.time() < deadline, call(base, "/api/routines/p181-routine-soon")
        time.sleep(0.1)
    call(base, "/api/routines/p181-routine-soon/disable", method="POST", payload={})
    runs = call(base, "/api/routines/p181-routine-soon/runs")
    check(all(run["trigger_source"] == "schedule" for run in runs), runs)
    check(call(base, "/api/routines/p181-routine-soon")["last_run_ms"] >= due)


def each_time_once_and_at_its_second(base):
    """With the scheduler off, time is whatever the tick is told."""
    before = now()
    first, revision = register(base, HALF_PAST, "p181-hourly")
    due = first["next_run_at"]
    # Thirty seconds into an hour: this one's, if that second is still ahead, or the next one's.
    check(before < due <= now() + HOUR and due % HOUR == 30 * SECOND, (before, due))
    check(first["next_run_preview"] == f"cron {HALF_PAST} · next {stamp(due)}", first["next_run_preview"])
    # Saved again as it is, and changed without a new line: the moment stands.
    again, revision = register(base, HALF_PAST, "p181-hourly", revision)
    check(again["id"] == first["id"] and again["next_run_at"] == due, (again, due))
    for payload in ({"enabled": True}, {"schedule_expr": HALF_PAST}, {"schedule_expr": f"  {HALF_PAST} "}):
        patched = call(base, f"/api/triggers/{first['id']}", method="PATCH", payload=payload)
        check(patched["next_run_at"] == due and patched["schedule_expr"] == HALF_PAST, (payload, patched))
    # A day of hours: each fires once, at its thirtieth second and not as the hour begins.
    for hour in range(24):
        for early in (due - 30 * SECOND, due - 1):
            check(tick(base, early)["fired"] == [], (hour, early))
        check(shown(base, first)["trigger_count"] == hour, (hour, shown(base, first)))
        check(len(tick(base, due)["fired"]) == 1, hour)
        after = shown(base, first)
        check(after["trigger_count"] == hour + 1 and after["next_run_at"] == due + HOUR, (hour, after))
        # The same moment again fires nothing.
        check(tick(base, due)["fired"] == [], hour)
        due = after["next_run_at"]


def several_seconds_of_a_minute(base):
    registration, _ = register(base, "5,50 * * * * *", "p181-twice")
    due = registration["next_run_at"]
    check(due % MINUTE in (5 * SECOND, 50 * SECOND), due)
    seen = []
    for index in range(8):
        seen.append(due % MINUTE)
        after = fired_at(base, registration, due, index)
        # Forty-five seconds from :05 to :50, fifteen from :50 to the next :05.
        check(after - due == (45 * SECOND if due % MINUTE == 5 * SECOND else 15 * SECOND), (due, after))
        due = after
    check(seen.count(5 * SECOND) == 4 and seen.count(50 * SECOND) == 4, seen)
    # A step counts from the minute's first second.
    quarter, _ = register(base, "*/15 30 * * * *", "p181-quarter")
    due = quarter["next_run_at"]
    check(due % HOUR in (30 * MINUTE + step * 15 * SECOND for step in range(4)), due)


def five_fields_fire_as_the_minute_begins(base):
    plain, _ = register(base, "0 * * * *", "p181-five")
    zero, _ = register(base, "0 0 * * * *", "p181-six-zero")
    check(plain["next_run_at"] % HOUR == 0, plain)
    # Written with the seconds as 0, it is kept as written and fires at the same moment.
    check(zero["schedule_expr"] == "0 0 * * * *" and zero["next_run_at"] % HOUR == 0, zero)
    check(abs(zero["next_run_at"] - plain["next_run_at"]) in (0, HOUR), (plain, zero))
    daily, _ = register(base, "@daily", "p181-daily")
    check(daily["next_run_at"] % DAY == 0, daily)


def under_a_workflow_time_zone_and_with_a_jitter(base):
    """The workflow's zone is written before the line, the seconds stay first in it, the jitter last."""
    document = {**workflow("5,50 30 9 * * *", "p181-zoned"), "schema_version": 32, "time_zone": "America/Sao_Paulo"}
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document, "expected_revision": None})
    registration = call(base, "/api/triggers/sync", method="POST", payload={"workflow_id": "p181-zoned", "workflow": document})["triggers"][0]
    check(registration["schedule_expr"] == "TZ=America/Sao_Paulo 5,50 30 9 * * *", registration)
    # 09:30 in São Paulo is 12:30 UTC, all year.
    check(registration["next_run_at"] % DAY in (12 * HOUR + 30 * MINUTE + 5 * SECOND, 12 * HOUR + 30 * MINUTE + 50 * SECOND), registration)
    check(registration["next_run_preview"].startswith("cron 5,50 30 9 * * * (America/Sao_Paulo) · next"), registration)
    spread, _ = register(base, "*/20 * * * * * jitter:5s", "p181-spread")
    due = spread["next_run_at"]
    check(due % (20 * SECOND) <= 5 * SECOND and due % SECOND == 0, due)
    check(spread["next_run_preview"] == f"cron */20 * * * * *, each time up to 5s later · next {stamp(due)}", spread["next_run_preview"])
    # Each time once, none before the line's own second.
    for index in range(12):
        after = fired_at(base, spread, due, index)
        check(after % (20 * SECOND) <= 5 * SECOND, (due, after))
        check(after - after % (20 * SECOND) == due - due % (20 * SECOND) + 20 * SECOND, (due, after))
        due = after


def refused(base):
    def unsaved(expression):
        return call(base, "/api/workflows", method="POST", status=400,
                    payload={"workflow": workflow(expression, "p181-refused"), "expected_revision": None})

    for expression in ("* * * *", "* * * * * * * *", "0 0 0 9 * * * *"):
        check(unsaved(expression)["message"] == FORM, expression)
    for expression in ("60 * * * * *", "-1 * * * * *", "x * * * * *", "*/0 * * * * *", "5/10 * * * * *",
                       "30-10 * * * * *", "MON * * * * *", "30 @daily", "0 0 0 9 * * 1"):
        check("message" in unsaved(expression), expression)
    registration, _ = register(base, HALF_PAST, "p181-patched")
    for expression in ("60 0 * * * *", "* * * * * * * *"):
        call(base, f"/api/triggers/{registration['id']}", method="PATCH", status=400, payload={"schedule_expr": expression})
    check(shown(base, registration)["schedule_expr"] == HALF_PAST)
    # Taken off, the line is one of five fields again.
    plain = call(base, f"/api/triggers/{registration['id']}", method="PATCH", payload={"schedule_expr": "0 * * * *"})
    check(plain["next_run_at"] % HOUR == 0 and plain["next_run_preview"].startswith("cron 0 * * * * · next"), plain)


def on_a_routine(base):
    document = workflow("@every 1h", "p181-routine-flow")
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document, "expected_revision": None})
    draft = {"id": "p181-routine", "name": "At fifteen", "workflow_id": "p181-routine-flow", "permission_mode": "full_access",
             "enabled": True, "input": {}, "trigger": {"trigger_type": "schedule", "schedule": "15 * * * * *"}}
    routine = call(base, "/api/routines", method="POST", status=201, payload=draft)
    due = routine["next_ms"]
    check(due % MINUTE == 15 * SECOND and due > now(), routine)
    update = {key: draft[key] for key in ("name", "workflow_id", "permission_mode", "input", "trigger")}
    check(call(base, "/api/routines/p181-routine", method="PUT", payload=update)["next_ms"] in (due, due + MINUTE))
    for expression in ("60 * * * * *", "* * * * * * * *"):
        call(base, "/api/routines", method="POST", status=400,
             payload={**draft, "id": "p181-routine-bad", "trigger": {"trigger_type": "schedule", "schedule": expression}})
        check(True)


def converted_from_n8n(base):
    def converted(expression):
        export = {"name": "Often", "settings": {}, "nodes": [
            {"name": "Tick", "type": "n8n-nodes-base.scheduleTrigger",
             "parameters": {"rule": {"interval": [{"field": "cronExpression", "expression": expression}]}}},
            {"name": "Mark", "type": "n8n-nodes-base.set", "parameters": {}}],
            "connections": {"Tick": {"main": [[{"node": "Mark", "type": "main", "index": 0}]]}}}
        done = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": export})
        check(done["report"]["valid"] is True, done["report"])
        trigger = next(node for node in done["workflow"]["nodes"] if node["id"] == "tick")["trigger"]
        return trigger, json.dumps(done["report"]["pending"])

    # A seconds field is kept; one that is 0 is dropped, as before.
    check(converted("*/5 * * * * *")[0] == {"trigger_type": "schedule", "schedule": "*/5 * * * * *"})
    check(converted("30 0 9 * * MON-FRI")[0] == {"trigger_type": "schedule", "schedule": "30 0 9 * * MON-FRI"})
    check(converted("0 30 8 * * MON-FRI")[0] == {"trigger_type": "schedule", "schedule": "30 8 * * MON-FRI"})
    trigger, noted = converted("60 * * * * *")
    check(trigger == {"trigger_type": "manual"} and "could not be converted" in noted, (trigger, noted))
    # What the converter wrote registers and fires at its seconds.
    registration, _ = register(base, "*/5 * * * * *", "p181-converted")
    check(registration["next_run_at"] % (5 * SECOND) == 0, registration)


def left_due_hours_ago(database, registration):
    """With no server on the database: the trigger's moment is put hours behind, as after a long stop."""
    behind = now() - 5 * HOUR - 20 * MINUTE
    with closing(sqlite3.connect(database)) as connection:
        changed = connection.execute("UPDATE trigger_registrations SET next_run_at=? WHERE id=?", (behind, registration["id"]))
        connection.commit()
        check(changed.rowcount == 1)


def kept_through_a_restart(base, registration, revision):
    due = registration["next_run_at"]
    # Unless its moment came while the server was away.
    if now() < due:
        check(shown(base, registration)["next_run_at"] == due, (shown(base, registration), due))
        again, _ = register(base, HALF_PAST, "p181-kept", revision)
        check(again["id"] == registration["id"] and again["next_run_at"] == due, (again, due))


def found_due_long_after(base, registration):
    """One run for all the hours missed, then the first moment still ahead."""
    asked = now()
    # Told no time, the tick fires whatever is due by the clock: only this trigger is counted.
    tick(base)
    after = shown(base, registration)
    check(after["trigger_count"] == 1 and asked < after["next_run_at"] <= now() + HOUR, (asked, after))
    check(after["next_run_at"] % HOUR == 30 * SECOND, after)
    tick(base)
    check(shown(base, registration)["trigger_count"] == 1)


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "scheduler.sqlite"
        with launch(binary, database) as base:
            fired_by_the_scheduler(base)
            a_routine_fired_by_the_scheduler(base)
        os.environ["REDDINGTON_TRIGGER_SCHEDULER"] = "off"
        try:
            by_hand = Path(tmp) / "by-hand.sqlite"
            with launch(binary, by_hand) as base:
                each_time_once_and_at_its_second(base)
                several_seconds_of_a_minute(base)
                five_fields_fire_as_the_minute_begins(base)
                under_a_workflow_time_zone_and_with_a_jitter(base)
                refused(base)
                on_a_routine(base)
                converted_from_n8n(base)
                # Saved last: the ticks above are told times ahead of the clock.
                kept, revision = register(base, HALF_PAST, "p181-kept")
                late, _ = register(base, HALF_PAST, "p181-late")
            left_due_hours_ago(by_hand, late)
            with launch(binary, by_hand) as base:
                kept_through_a_restart(base, kept, revision)
                found_due_long_after(base, late)
        finally:
            os.environ.pop("REDDINGTON_TRIGGER_SCHEDULER", None)
        # No change to the database's layout.
        with closing(sqlite3.connect(database)) as connection:
            check(connection.execute("PRAGMA user_version").fetchone()[0] == 72)
    print(f"phase 181 cron seconds smoke passed ({CHECKS} checks)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
