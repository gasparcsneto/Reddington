"""Schedules in a time zone, with month and weekday names and the @daily
shortcuts: registered, fired, converted from n8n and refused when unreadable."""

import datetime
import json
import time
import zoneinfo
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call

DAY_MS = 86_400_000


def workflow(expression, workflow_id):
    return {"schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
            "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "schedule", "schedule": expression}},
                      {"id": "mark", "kind": "set", "fields": {"ran": True}}],
            "edges": [{"from": "start", "from_port": "main", "to": "mark", "to_port": "main"}]}


def register(base, expression, workflow_id):
    document = workflow(expression, workflow_id)
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document, "expected_revision": None})
    registration = call(base, "/api/triggers/sync", method="POST",
                        payload={"workflow_id": workflow_id, "workflow": document})["triggers"][0]
    assert registration["schedule_expr"] == expression, registration
    return registration


def local(registration, zone):
    """The registration's next run on the clock of `zone`, read by Python's own zone database reader."""
    upcoming = registration["next_run_at"]
    assert 0 < upcoming - time.time() * 1000 <= 8 * DAY_MS, registration
    return datetime.datetime.fromtimestamp(upcoming / 1000, zone)


def check_zones(base):
    # 09:00 on working days in São Paulo is 12:00 UTC.
    registration = register(base, "TZ=America/Sao_Paulo 0 9 * * MON-FRI", "p78-sp")
    moment = time.gmtime(registration["next_run_at"] / 1000)
    assert (moment.tm_hour, moment.tm_min, moment.tm_sec) == (12, 0, 0) and moment.tm_wday <= 4, moment
    assert "(America/Sao_Paulo)" in registration["next_run_preview"], registration["next_run_preview"]
    # Zones with every kind of rule in the database: no daylight time, daylight time north and
    # south of the equator, a half-hour offset, and "winter time" written as the exception.
    names = ["America/Sao_Paulo", "America/New_York", "Europe/Lisbon", "Europe/Dublin", "Asia/Kolkata",
             "Australia/Sydney", "Australia/Lord_Howe", "Pacific/Auckland", "Africa/Casablanca", "America/Nuuk",
             "Asia/Kathmandu", "Etc/GMT+3"]
    for index, name in enumerate(names):
        registration = register(base, f"TZ={name} 30 7 * * *", f"p78-zone-{index}")
        at = local(registration, zoneinfo.ZoneInfo(name))
        assert (at.hour, at.minute, at.second) == (7, 30, 0), (name, at)
        assert registration["next_run_at"] - time.time() * 1000 <= DAY_MS + 3_600_000 + 60_000, (name, at)
    # The weekday is the zone's: Monday 00:30 at +09:00 is Sunday 15:30 in UTC.
    registration = register(base, "CRON_TZ=+09:00 30 0 * * MON", "p78-offset")
    moment = time.gmtime(registration["next_run_at"] / 1000)
    assert (moment.tm_wday, moment.tm_hour, moment.tm_min) == (6, 15, 30), moment
    # UTC written out, names and shortcuts.
    at = local(register(base, "TZ=UTC 15 6 * * *", "p78-utc"), datetime.timezone.utc)
    assert (at.hour, at.minute) == (6, 15), at
    at = local(register(base, "@daily", "p78-daily"), datetime.timezone.utc)
    assert (at.hour, at.minute) == (0, 0) and at.timestamp() - time.time() <= 86_400 + 60, at
    at = local(register(base, "@hourly", "p78-hourly"), datetime.timezone.utc)
    assert at.minute == 0 and at.timestamp() - time.time() <= 3_600 + 60, at
    at = local(register(base, "TZ=America/New_York @weekly", "p78-weekly"), zoneinfo.ZoneInfo("America/New_York"))
    assert (at.weekday(), at.hour, at.minute) == (6, 0, 0), at
    at = local(register(base, "0 9 * * sat,SUN", "p78-names"), datetime.timezone.utc)
    assert at.weekday() >= 5 and at.hour == 9, at


def check_fires(base):
    registration = register(base, "TZ=America/New_York 0 9 * * *", "p78-fire")
    due = registration["next_run_at"]
    ticked = call(base, "/api/triggers/tick", method="POST", payload={"now_ms": due + 5})
    fired = [item for item in ticked["fired"] if item.get("trigger_id") == registration["id"]] or ticked["fired"]
    assert fired and fired[0]["ok"] is True, ticked
    after = next(item for item in call(base, "/api/triggers") if item["id"] == registration["id"])
    assert after["trigger_count"] == 1 and after["last_triggered_at"], after
    at = local(after, zoneinfo.ZoneInfo("America/New_York"))
    assert (at.hour, at.minute) == (9, 0), at
    events = call(base, f"/api/triggers/{registration['id']}/events")
    assert events and events[0]["status"] in ("accepted", "ok", "fired", "succeeded", "queued"), events[:1]


def check_routine(base):
    document = workflow("@every 1h", "p78-routine-flow")
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document, "expected_revision": None})
    draft = {"id": "p78-routine", "name": "Morning", "workflow_id": "p78-routine-flow", "permission_mode": "full_access",
             "enabled": True, "input": {},
             "trigger": {"trigger_type": "schedule", "schedule": "TZ=America/Sao_Paulo 0 9 * * MON-FRI"}}
    routine = call(base, "/api/routines", method="POST", status=201, payload=draft)
    upcoming = next(value for key, value in routine.items() if key.startswith("next") and isinstance(value, int))
    moment = time.gmtime(upcoming / 1000)
    assert (moment.tm_hour, moment.tm_min) == (12, 0) and moment.tm_wday <= 4, (routine, moment)
    draft["id"], draft["trigger"]["schedule"] = "p78-routine-bad", "TZ=Nowhere/Missing 0 9 * * *"
    refused = call(base, "/api/routines", method="POST", status=400, payload=draft)
    assert "time zone database" in refused["message"], refused


def check_refusals(base):
    for expression, reason in [
        ("TZ=Nowhere/Missing 0 9 * * *", "not in this system's time zone database"),
        ("TZ=../../etc/passwd 0 9 * * *", "is not a zone name"),
        ("TZ=right/UTC 0 9 * * *", "is not a zone name"),
        ("TZ=America/Sao_Paulo @every 15m", "not to an interval"),
        ("TZ=America/Sao_Paulo interval:60", "not to an interval"),
        ("TZ=America/Sao_Paulo", "must follow the time zone"),
        ("0 9 * * mon-fr", "not a month or weekday name"),
        ("0 9 mon * *", "invalid cron"),
        ("@fortnightly", "schedule must be"),
        ("TZ=UTC 0 9 * * " + "1," * 80 + "1", "invalid schedule"),
    ]:
        refused = call(base, "/api/workflows", method="POST", status=400,
                       payload={"workflow": workflow(expression, "p78-refused"), "expected_revision": None})
        assert reason in refused["message"], (expression, refused)
    # Nothing of a refused name is opened: the answer names no file and carries none of its content.
    refused = call(base, "/api/workflows", method="POST", status=400,
                   payload={"workflow": workflow("TZ=../../etc/hostname 0 9 * * *", "p78-refused"), "expected_revision": None})
    assert "/usr/share" not in refused["message"] and "root:" not in json.dumps(refused), refused


def check_converter(base):
    def converted(zone, rule):
        export = {"name": "Nightly", "settings": {"timezone": zone} if zone else {}, "nodes": [
            {"name": "Tick", "type": "n8n-nodes-base.scheduleTrigger", "parameters": {"rule": {"interval": [rule]}}},
            {"name": "Mark", "type": "n8n-nodes-base.set", "parameters": {}}],
            "connections": {"Tick": {"main": [[{"node": "Mark", "type": "main", "index": 0}]]}}}
        done = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": export})
        assert done["report"]["valid"] is True, done["report"]
        trigger = next(node for node in done["workflow"]["nodes"] if node["id"] == "tick")["trigger"]
        return trigger, json.dumps(done["report"]["pending"])

    trigger, noted = converted("Europe/Lisbon", {"field": "cronExpression", "expression": "0 30 8 * * MON-FRI"})
    assert trigger == {"trigger_type": "schedule", "schedule": "TZ=Europe/Lisbon 30 8 * * MON-FRI"}, trigger
    assert "in the time zone of the n8n workflow" in noted and "no time zone is applied" not in noted, noted
    at = local(register(base, trigger["schedule"], "p78-converted"), zoneinfo.ZoneInfo("Europe/Lisbon"))
    assert (at.hour, at.minute) == (8, 30) and at.weekday() <= 4, at
    for zone in (None, "DEFAULT", "Nowhere/Missing"):
        trigger, noted = converted(zone, {"field": "days", "triggerAtHour": 9})
        assert trigger["schedule"] == "0 9 * * *" and "no time zone is applied" in noted, (zone, trigger, noted)
    trigger, _ = converted("America/Sao_Paulo", {"field": "minutes", "minutesInterval": 10})
    assert trigger["schedule"] == "@every 10m", trigger


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        with launch(binary, Path(tmp) / "phase78.sqlite") as base:
            check_zones(base)
            check_fires(base)
            check_routine(base)
            check_refusals(base)
            check_converter(base)
            # What was accepted before reads as before.
            at = local(register(base, "*/15 * * * *", "p78-plain"), datetime.timezone.utc)
            assert at.minute % 15 == 0 and at.timestamp() - time.time() <= 15 * 60 + 60, at
    print("phase 78 schedule zone smoke passed")


if __name__ == "__main__":
    main()
