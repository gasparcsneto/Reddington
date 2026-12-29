"""A schedule that repeats, spread with `jitter:` (`0 9 * * * jitter:5m`).

Through the real server. Checked here: the server's own scheduler fires such
a trigger again and again, never before its moved time; each time of a cron
line runs once, from none up to the jitter later, at a moment that stays the
same through saves, changes that leave the line as it is and a restart, also
after the line's own time has passed; triggers written alike are spread over
the jitter; an interval's wait is lengthened; what is refused; the line under
a workflow time zone; and the same on a routine.
"""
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
MINUTE, HOUR = 60_000, 3_600_000
FORM = "jitter: is written last, with a length of time such as 30s, 5m or 1h, from 1 second to 1 hour"
ONCE = "jitter: applies to a schedule that repeats, not to at: or in:"
HOURLY = "0 * * * * jitter:10m"


def check(condition, detail=None):
    global CHECKS
    assert condition, detail
    CHECKS += 1


def now():
    return int(time.time() * 1000)


def next_hour(after):
    return (after // HOUR + 1) * HOUR


def fired_by_the_scheduler(base):
    """The server's own loop fires it, each wait the interval and up to the jitter more."""
    before = now()
    registration, _ = register(base, "interval:2 jitter:2s", "p179-soon")
    due = registration["next_run_at"]
    check(before + 2_000 <= due <= now() + 4_000, (before, due))
    check(registration["next_run_preview"] == f"every 2s, each time up to 2s later · next {stamp(due)}", registration["next_run_preview"])
    deadline = time.time() + 40
    while shown(base, registration)["trigger_count"] < 3:
        assert time.time() < deadline, shown(base, registration)
        time.sleep(0.1)
    call(base, f"/api/triggers/{registration['id']}", method="PATCH", payload={"enabled": False})
    events = sorted(call(base, f"/api/triggers/{registration['id']}/events"), key=lambda event: event["created_at"])
    check(len(events) >= 3 and all(event["status"] == "succeeded" for event in events), events)
    # Not before its moved time, and no two closer than the interval.
    check(events[0]["created_at"] >= due, (events[0], due))
    gaps = [later["created_at"] - earlier["created_at"] for earlier, later in zip(events, events[1:])]
    check(all(gap >= 2_000 for gap in gaps), gaps)
    run = wait_run(base, events[0]["run_id"])
    check(run["state"] == "succeeded" and run["steps"][0]["output"]["schedule"]["expr"] == "interval:2 jitter:2s", run)
    # Off, it has nothing due and stays so.
    count = shown(base, registration)["trigger_count"]
    time.sleep(5)
    check(shown(base, registration)["trigger_count"] == count and shown(base, registration).get("next_run_at") is None)


def each_time_once_and_within_the_jitter(base):
    """With the scheduler off, time is whatever the tick is told."""
    before = now()
    first, revision = register(base, HOURLY, "p179-hourly")
    due = first["next_run_at"]
    # The first of the line's moved times still ahead. In the first minutes of an hour that
    # can be this hour's own, moved to a moment that has not come yet; otherwise it is the
    # next hour's (or the one after, if the hour turned between the two lines above).
    slot = due - due % HOUR
    ahead = next_hour(before)
    check(before < due and slot in (ahead - HOUR, ahead, ahead + HOUR), (before, slot, due))
    check(slot <= due <= slot + 10 * MINUTE and due % 1_000 == 0, (slot, due))
    check(first["next_run_preview"] == f"cron 0 * * * *, each time up to 10m later · next {stamp(due)}", first["next_run_preview"])
    # Saved again as it is, and changed without a new line: the moment stands.
    again, revision = register(base, HOURLY, "p179-hourly", revision)
    check(again["id"] == first["id"] and again["next_run_at"] == due, (again, due))
    for payload in ({"enabled": True}, {"schedule_expr": HOURLY}, {"schedule_expr": f"  {HOURLY} "}):
        patched = call(base, f"/api/triggers/{first['id']}", method="PATCH", payload=payload)
        check(patched["next_run_at"] == due and patched["schedule_expr"] == HOURLY, (payload, patched))
    # A day of hours: each fires once, at its moved time and not at the line's own.
    moved = []
    for hour in range(24):
        top = slot + hour * HOUR
        check(top <= due <= top + 10 * MINUTE, (hour, top, due))
        moved.append(due - top)
        if due > top:
            tick(base, due - 1)
            check(shown(base, first)["trigger_count"] == hour, (hour, shown(base, first)))
        fired = tick(base, due)["fired"]
        check(len(fired) == 1, (hour, fired))
        after = shown(base, first)
        check(after["trigger_count"] == hour + 1 and after["next_run_at"] > due, (hour, after))
        # The same moment again fires nothing.
        check(tick(base, due)["fired"] == [], hour)
        due = after["next_run_at"]
    # Spread over the ten minutes, not always at the top of the hour.
    check(len(set(moved)) >= 18 and max(moved) > 0, moved)


def kept_through_a_restart(base, registration, revision):
    """Another server on the same database: the moment stands, and a save says the same."""
    due = registration["next_run_at"]
    check(shown(base, registration)["next_run_at"] == due, (shown(base, registration), due))
    again, _ = register(base, HOURLY, "p179-kept", revision)
    # Unless its moment came while the server was away.
    if now() < due:
        check(again["id"] == registration["id"] and again["next_run_at"] == due, (again, due))


def left_due_hours_ago(database, registration):
    """With no server on the database: the trigger's moment is put hours behind, as after a long stop."""
    behind = now() - 5 * HOUR - 20 * MINUTE
    with closing(sqlite3.connect(database)) as connection:
        changed = connection.execute("UPDATE trigger_registrations SET next_run_at=? WHERE id=?", (behind, registration["id"]))
        connection.commit()
        check(changed.rowcount == 1)


def found_due_long_after(base, registration):
    """One run for all the hours missed, then the first moment still ahead."""
    asked = now()
    # This tick is told no time: it fires whatever is due by the clock, and another of the
    # triggers saved above may be. Only this one is counted.
    tick(base)
    after = shown(base, registration)
    check(after["trigger_count"] == 1 and asked < after["next_run_at"] <= now() + HOUR + 10 * MINUTE, (asked, after))
    check(after["next_run_at"] % HOUR <= 10 * MINUTE, after)
    tick(base)
    check(shown(base, registration)["trigger_count"] == 1)


def written_alike_they_are_spread(base):
    dues = []
    for index in range(20):
        registration, _ = register(base, HOURLY, f"p179-alike-{index}")
        dues.append(registration["next_run_at"])
    tops = {due - due % HOUR for due in dues}
    # All in the same hour unless the hour turned while they were saved.
    check(len(tops) <= 2 and all(due % HOUR <= 10 * MINUTE for due in dues), dues)
    check(len(set(dues)) >= 15, dues)
    # Without a jitter they all start at once.
    plain = {register(base, "0 * * * *", f"p179-plain-{index}")[0]["next_run_at"] for index in range(3)}
    check(len(plain) <= 2 and all(due % HOUR == 0 for due in plain), plain)


def an_interval_waits_longer(base):
    for line, length, jitter, said in [
        ("@every 15m jitter:30s", 15 * MINUTE, 30_000, "every 15m, each time up to 30s later"),
        ("interval:60 jitter:10s", 60_000, 10_000, "every 60s, each time up to 10s later"),
        ("@every 1h jitter:1h", HOUR, HOUR, "every 1h, each time up to 1h later"),
    ]:
        before = now()
        registration, _ = register(base, line, "p179-" + "".join(ch for ch in line if ch.isalnum()))
        due = registration["next_run_at"]
        check(before + length <= due <= now() + length + jitter, (line, before, due))
        check(registration["next_run_preview"] == f"{said} · next {stamp(due)}", registration["next_run_preview"])
    # Without one, a schedule is what it was.
    before = now()
    plain, _ = register(base, "@every 15m", "p179-every")
    check(before + 15 * MINUTE <= plain["next_run_at"] <= now() + 15 * MINUTE, plain)
    check(plain["next_run_preview"].startswith("every 15m · next"), plain)


def under_a_workflow_time_zone(base):
    """The workflow's zone is written before the line, and the jitter stays last."""
    document = {**workflow("0 9 * * * jitter:5m", "p179-zoned"), "schema_version": 32, "time_zone": "America/Sao_Paulo"}
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document, "expected_revision": None})
    registration = call(base, "/api/triggers/sync", method="POST", payload={"workflow_id": "p179-zoned", "workflow": document})["triggers"][0]
    check(registration["schedule_expr"] == "TZ=America/Sao_Paulo 0 9 * * * jitter:5m", registration)
    # 09:00 in São Paulo is 12:00 UTC, all year.
    due = registration["next_run_at"]
    check(12 * HOUR <= due % (24 * HOUR) <= 12 * HOUR + 5 * MINUTE, due)
    check(registration["next_run_preview"].startswith("cron 0 9 * * * (America/Sao_Paulo), each time up to 5m later · next"), registration)
    # An interval follows no clock: no zone is written before it.
    document = {**workflow("@every 15m jitter:30s", "p179-zoned-every"), "schema_version": 32, "time_zone": "America/Sao_Paulo"}
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document, "expected_revision": None})
    registration = call(base, "/api/triggers/sync", method="POST", payload={"workflow_id": "p179-zoned-every", "workflow": document})["triggers"][0]
    check(registration["schedule_expr"] == "@every 15m jitter:30s", registration)


def refused(base):
    for expression, reason in [
        ("0 9 * * * jitter:", FORM), ("0 9 * * * jitter:5", FORM), ("0 9 * * * jitter:0s", FORM),
        ("0 9 * * * jitter:-5m", FORM), ("0 9 * * * jitter:5x", FORM), ("0 9 * * * jitter:61m", FORM),
        ("0 9 * * * jitter:2h", FORM), ("0 9 * * * jitter:1d", FORM), ("jitter:5m 0 9 * * *", FORM),
        ("jitter:5m", FORM), ("0 9 * * * jitter:5m jitter:5m", FORM), ("@every 15m jitter:soon", FORM),
        ("in:30m jitter:5m", ONCE), ("at:2031-03-10T12:00:00Z jitter:5m", ONCE),
        ("TZ=America/Sao_Paulo at:2031-03-10T09:00 jitter:5m", ONCE),
    ]:
        answer = call(base, "/api/workflows", method="POST", status=400,
                      payload={"workflow": workflow(expression, "p179-refused"), "expected_revision": None})
        check(answer["message"] == reason, (expression, answer))
    registration, _ = register(base, HOURLY, "p179-patched")
    for expression, reason in (("0 * * * * jitter:2h", FORM), ("in:30m jitter:5m", ONCE)):
        answer = call(base, f"/api/triggers/{registration['id']}", method="PATCH", status=400, payload={"schedule_expr": expression})
        check(answer["message"] == reason, (expression, answer))
    check(shown(base, registration)["next_run_at"] == registration["next_run_at"], shown(base, registration))
    # The jitter taken off by hand: the line's own time.
    plain = call(base, f"/api/triggers/{registration['id']}", method="PATCH", payload={"schedule_expr": "0 * * * *"})
    check(plain["next_run_at"] % HOUR == 0 and plain["next_run_preview"].startswith("cron 0 * * * * · next"), plain)


def on_a_routine(base):
    document = workflow("@every 1h", "p179-routine-flow")
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document, "expected_revision": None})
    draft = {"id": "p179-routine", "name": "Spread", "workflow_id": "p179-routine-flow", "permission_mode": "full_access",
             "enabled": True, "input": {}, "trigger": {"trigger_type": "schedule", "schedule": HOURLY}}
    routine = call(base, "/api/routines", method="POST", status=201, payload=draft)
    due = routine["next_ms"]
    check(due % HOUR <= 10 * MINUTE and due > now(), routine)
    update = {key: draft[key] for key in ("name", "workflow_id", "permission_mode", "input", "trigger")}
    # Saved again, renamed, turned on while on, run by hand: the moment stands.
    check(call(base, "/api/routines/p179-routine", method="PUT", payload=update)["next_ms"] == due)
    check(call(base, "/api/routines/p179-routine", method="PUT", payload={**update, "name": "Spread still"})["next_ms"] == due)
    check(call(base, "/api/routines/p179-routine/enable", method="POST", payload={})["next_ms"] == due)
    call(base, "/api/routines/p179-routine/run", method="POST", payload={})
    check(call(base, "/api/routines/p179-routine")["next_ms"] == due)
    # Routines written alike are spread too.
    dues = {due}
    for index in range(12):
        other = call(base, "/api/routines", method="POST", status=201, payload={**draft, "id": f"p179-routine-{index}"})
        check(other["next_ms"] % HOUR <= 10 * MINUTE, other)
        dues.add(other["next_ms"])
    check(len(dues) >= 9, dues)
    for expression, reason in (("0 * * * * jitter:2h", FORM), ("in:30m jitter:5m", ONCE)):
        answer = call(base, "/api/routines", method="POST", status=400,
                      payload={**draft, "id": "p179-routine-bad", "trigger": {"trigger_type": "schedule", "schedule": expression}})
        check(reason in answer["message"], (expression, answer))


def a_routine_fired_by_the_scheduler(base):
    document = workflow("@every 1h", "p179-routine-soon-flow")
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document, "expected_revision": None})
    before = now()
    routine = call(base, "/api/routines", method="POST", status=201, payload={
        "id": "p179-routine-soon", "name": "Soon", "workflow_id": "p179-routine-soon-flow", "permission_mode": "full_access",
        "enabled": True, "input": {}, "trigger": {"trigger_type": "schedule", "schedule": "@every 2s jitter:2s"}})
    due = routine["next_ms"]
    check(before + 2_000 <= due <= now() + 4_000, routine)
    deadline = time.time() + 40
    while len(call(base, "/api/routines/p179-routine-soon/runs")) < 2:
        assert time.time() < deadline, call(base, "/api/routines/p179-routine-soon")
        time.sleep(0.1)
    call(base, "/api/routines/p179-routine-soon/disable", method="POST", payload={})
    runs = call(base, "/api/routines/p179-routine-soon/runs")
    check(all(run["trigger_source"] == "schedule" for run in runs), runs)
    check(call(base, "/api/routines/p179-routine-soon")["last_run_ms"] >= due)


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
                each_time_once_and_within_the_jitter(base)
                kept, revision = register(base, HOURLY, "p179-kept")
                late, _ = register(base, HOURLY, "p179-late")
                written_alike_they_are_spread(base)
                an_interval_waits_longer(base)
                under_a_workflow_time_zone(base)
                refused(base)
                on_a_routine(base)
            left_due_hours_ago(by_hand, late)
            with launch(binary, by_hand) as base:
                kept_through_a_restart(base, kept, revision)
                found_due_long_after(base, late)
        finally:
            os.environ.pop("REDDINGTON_TRIGGER_SCHEDULER", None)
        # No change to the database's layout.
        with closing(sqlite3.connect(database)) as connection:
            check(connection.execute("PRAGMA user_version").fetchone()[0] == 73)
    print(f"phase 179 schedule jitter smoke passed ({CHECKS} checks)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
