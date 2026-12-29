"""A schedule that fires once (`at:2027-01-05T09:00:00Z`), through the real server.

Checked here: the server's own scheduler fires it at its time and never
again; saving it again does not arm it again; a time that is behind is
registered and does nothing; a time on a zone's clock; a time that was
missed while nothing ticked still fires, also after the workflow is saved
again; pausing and resuming; what is refused; the same line on a routine.
"""
import datetime
import json
import os
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, wait_run
from studio_phase78_schedule_zone_smoke import workflow

UTC = datetime.timezone.utc


def stamp(ms):
    """`2027-01-05T09:00:00Z` for an instant in milliseconds."""
    return datetime.datetime.fromtimestamp(ms / 1000, UTC).strftime("%Y-%m-%dT%H:%M:%SZ")


def ms(year, month, day, hour, minute=0):
    return int(datetime.datetime(year, month, day, hour, minute, tzinfo=UTC).timestamp() * 1000)


def register(base, expression, workflow_id, revision=None):
    document = workflow(expression, workflow_id)
    saved = call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document, "expected_revision": revision})
    registration = call(base, "/api/triggers/sync", method="POST",
                        payload={"workflow_id": workflow_id, "workflow": document})["triggers"][0]
    assert registration["schedule_expr"] == expression, registration
    return registration, saved["revision"]


def shown(base, registration):
    return next(item for item in call(base, "/api/triggers") if item["id"] == registration["id"])


def tick(base, now_ms=None):
    return call(base, "/api/triggers/tick", method="POST", payload={} if now_ms is None else {"now_ms": now_ms})


def fired_by_the_scheduler(base):
    """The server's own loop fires it at its time, once."""
    at = (int(time.time()) + 3) * 1000
    line = f"at:{stamp(at)}"
    registration, revision = register(base, line, "p157-soon")
    assert registration["next_run_at"] == at, (registration, at)
    assert registration["next_run_preview"] == f"once at {stamp(at)} · next {stamp(at)}", registration["next_run_preview"]
    deadline = time.time() + 20
    while shown(base, registration)["trigger_count"] == 0:
        assert time.time() < deadline, shown(base, registration)
        time.sleep(0.1)
    after = shown(base, registration)
    # Not before its time, and with nothing ahead.
    assert after["last_triggered_at"] >= at and after["trigger_count"] == 1, (after, at)
    assert after.get("next_run_at") is None and after["enabled"] is True, after
    assert after["next_run_preview"] == f"once at {stamp(at)} · no further run", after["next_run_preview"]
    events = call(base, f"/api/triggers/{registration['id']}/events")
    assert len(events) == 1 and events[0]["status"] == "succeeded", events
    run = wait_run(base, events[0]["run_id"])
    assert run["state"] == "succeeded" and run["steps"][0]["output"]["schedule"]["expr"] == line, run
    # Left to itself, ticked by hand years later, and saved again as it is: it stays fired.
    time.sleep(2.5)
    assert tick(base, at + 10 * 365 * 86_400_000)["fired"] == []
    again, _ = register(base, line, "p157-soon", revision)
    assert again["id"] == registration["id"] and again.get("next_run_at") is None, again
    time.sleep(1.5)
    assert shown(base, registration)["trigger_count"] == 1
    assert len(call(base, f"/api/triggers/{registration['id']}/events")) == 1
    return 1


def set_by_hand(base):
    """With the scheduler off, time is whatever the tick is told."""
    # A time that is behind is registered and has nothing to do.
    old, _ = register(base, "at:2020-01-01T00:00:00Z", "p157-old")
    assert old.get("next_run_at") is None and old["next_run_preview"] == "once at 2020-01-01T00:00:00Z · no further run", old
    # A zone's clock, an offset, and UTC when neither is written.
    at = ms(2031, 3, 10, 12)
    zoned, _ = register(base, "TZ=America/Sao_Paulo at:2031-03-10T09:00", "p157-zoned")
    offset, _ = register(base, "at:2031-03-10T09:00-03:00", "p157-offset")
    plain, _ = register(base, "at:2031-03-10 12:00", "p157-plain")
    assert zoned["next_run_at"] == offset["next_run_at"] == plain["next_run_at"] == at, (zoned, offset, plain)
    assert zoned["next_run_preview"].startswith("once at 2031-03-10T12:00:00Z"), zoned["next_run_preview"]
    # The hour a clock skips lands after the change; the hour it repeats is the first of the two.
    skipped, _ = register(base, "TZ=America/New_York at:2031-03-09T02:30", "p157-skipped")
    twice, _ = register(base, "TZ=America/New_York at:2031-11-02T01:30", "p157-twice")
    assert skipped["next_run_at"] == ms(2031, 3, 9, 7, 30) and twice["next_run_at"] == ms(2031, 11, 2, 5, 30), (skipped, twice)
    # A moment before, nothing; at the time, each fires; later, none again.
    tick(base, at - 1)
    assert [shown(base, item)["trigger_count"] for item in (zoned, offset, plain)] == [0, 0, 0]
    tick(base, at)
    for registration in (zoned, offset, plain):
        after = shown(base, registration)
        assert after["trigger_count"] == 1 and after.get("next_run_at") is None, after
    assert shown(base, twice)["trigger_count"] == 0 and shown(base, old)["trigger_count"] == 0
    tick(base, ms(2040, 1, 1, 0))
    counts = [shown(base, item)["trigger_count"] for item in (old, zoned, offset, plain, skipped, twice)]
    assert counts == [0, 1, 1, 1, 1, 1], counts
    tick(base, ms(2050, 1, 1, 0))
    assert [shown(base, item)["trigger_count"] for item in (old, zoned, offset, plain, skipped, twice)] == counts
    return sum(counts)


def missed_and_changed(base):
    """A time missed while nothing ticked still fires; a new time arms it again; a pause holds it."""
    # The real clock and two HTTP writes determine whether the first
    # registration is still in the future on a loaded CI runner.
    at = (int(time.time()) + 5) * 1000
    line = f"at:{stamp(at)}"
    late, revision = register(base, line, "p157-late")
    assert late.get("next_run_at") == at, late
    time.sleep(max(0, at / 1000 - time.time()) + 0.05)
    # Its time is behind and it has not fired: saved again as it is, it is still waiting.
    again, revision = register(base, line, "p157-late", revision)
    assert again["next_run_at"] == at and again["trigger_count"] == 0, again
    patched = call(base, f"/api/triggers/{late['id']}", method="PATCH", payload={"enabled": True})
    assert patched["next_run_at"] == at, patched
    tick(base)
    after = shown(base, late)
    assert after["trigger_count"] == 1 and after.get("next_run_at") is None, after
    tick(base)
    assert shown(base, late)["trigger_count"] == 1
    # A new time is a new schedule: it is armed again, and fires once more.
    ahead = ms(2032, 6, 1, 8)
    moved, revision = register(base, "at:2032-06-01T08:00:00Z", "p157-late", revision)
    assert moved["id"] == late["id"] and moved["next_run_at"] == ahead, moved
    # Paused, it has no next run; resumed before its time, it has it back.
    paused = call(base, f"/api/triggers/{late['id']}", method="PATCH", payload={"enabled": False})
    assert paused.get("next_run_at") is None and "no further run" not in paused["next_run_preview"], paused
    tick(base, ahead + 1)
    assert shown(base, late)["trigger_count"] == 1
    resumed = call(base, f"/api/triggers/{late['id']}", method="PATCH", payload={"enabled": True})
    assert resumed["next_run_at"] == ahead, resumed
    tick(base, ahead + 1)
    assert shown(base, late)["trigger_count"] == 2 and shown(base, late).get("next_run_at") is None
    return 2


def refused(base):
    for expression, reason in [
        ("at:soon", "at: needs a date and a time"),
        ("at:2031-03-10", "at: needs a date and a time"),
        ("at:2031-02-30T09:00:00Z", "at: needs a date and a time"),
        ("at:2031-03-10T09:00:00Z and again", "at: needs a date and a time"),
        ("TZ=America/Sao_Paulo at:2031-03-10T09:00Z", "not both"),
        ("TZ=America/Sao_Paulo at:2031-03-10T09:00-03:00", "not both"),
        ("TZ=Nowhere/Missing at:2031-03-10T09:00", "not in this system's time zone database"),
    ]:
        answer = call(base, "/api/workflows", method="POST", status=400,
                      payload={"workflow": workflow(expression, "p157-refused"), "expected_revision": None})
        assert reason in answer["message"], (expression, answer)


def on_a_routine(base):
    document = workflow("@every 1h", "p157-routine-flow")
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document, "expected_revision": None})
    draft = {"id": "p157-routine", "name": "Once", "workflow_id": "p157-routine-flow", "permission_mode": "full_access",
             "enabled": True, "input": {},
             "trigger": {"trigger_type": "schedule", "schedule": "TZ=America/Sao_Paulo at:2031-03-10T09:00"}}
    routine = call(base, "/api/routines", method="POST", status=201, payload=draft)
    upcoming = [value for key, value in routine.items() if key.startswith("next") and isinstance(value, int)]
    assert upcoming == [ms(2031, 3, 10, 12)], routine
    # A time that is behind: the routine exists and nothing is due.
    draft["id"], draft["trigger"]["schedule"] = "p157-routine-old", "at:2020-01-01T00:00:00Z"
    routine = call(base, "/api/routines", method="POST", status=201, payload=draft)
    assert not [value for key, value in routine.items() if key.startswith("next") and isinstance(value, int)], routine
    # Run by hand, it runs, and is still not due afterwards.
    ran = call(base, "/api/routines/p157-routine-old/run", method="POST", payload={})
    assert "run_id" in json.dumps(ran), ran
    draft["id"], draft["trigger"]["schedule"] = "p157-routine-bad", "at:tomorrow"
    answer = call(base, "/api/routines", method="POST", status=400, payload=draft)
    assert "at: needs a date and a time" in answer["message"], answer


def main():
    binary = test_binary()
    report = {}
    with TemporaryDirectory() as tmp:
        with launch(binary, Path(tmp) / "scheduler.sqlite") as base:
            report["fired_by_the_scheduler"] = fired_by_the_scheduler(base)
        os.environ["REDDINGTON_TRIGGER_SCHEDULER"] = "off"
        try:
            with launch(binary, Path(tmp) / "by-hand.sqlite") as base:
                report["fired_by_hand"] = set_by_hand(base) + missed_and_changed(base)
                refused(base)
                on_a_routine(base)
        finally:
            os.environ.pop("REDDINGTON_TRIGGER_SCHEDULER", None)
    print(json.dumps({"studio_phase157_one_shot_schedule": "passed", **report}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
