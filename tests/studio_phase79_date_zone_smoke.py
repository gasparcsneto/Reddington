"""Date operations of the transform node in a time zone: the zone's offset at
each date, steps that keep the zone's clock, refusals, and the n8n converter."""

import datetime
import json
import zoneinfo
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform

NEW_YORK = "America/New_York"


def date(node_id, operation, zone=NEW_YORK, **rest):
    binding = dict(operation=operation, value_path=["at"], output_field=node_id, **rest)
    if zone:
        binding["utc_offset"] = zone
    return transform(node_id, **binding)


def check_the_zones_clock(base):
    steps = [
        date("shown", "date_format"),
        date("day", "date_extract", part="day"),
        date("next_day", "date_add", amount=1, unit="day"),
        date("in_24h", "date_add", amount=24, unit="hour"),
        date("in_8_months", "date_add", amount=8, unit="month"),
        date("midnight", "date_round", unit="day"),
        date("fixed", "date_add", zone="-05:00", amount=1, unit="day"),
        date("plain", "date_add", zone=None, amount=1, unit="day"),
    ]
    save(base, chain("p79-clock", steps, schema=28))
    # 13 March 2027, 09:00 in New York: the clock goes ahead that night.
    run = run_to_end(base, "p79-clock", {"at": "2027-03-13T14:00:00Z"})
    assert run["state"] == "succeeded", run
    out = step(run, "plain")["output"]
    assert out["shown"] == "2027-03-13T09:00:00-05:00", out
    assert out["day"] == 13
    assert out["next_day"] == "2027-03-14T09:00:00-04:00", out
    assert out["in_24h"] == "2027-03-14T10:00:00-04:00", out
    assert out["in_8_months"] == "2027-11-13T09:00:00-05:00", out
    assert out["midnight"] == "2027-03-13T00:00:00-05:00", out
    # A fixed offset and no offset at all read as they always did.
    assert out["fixed"] == "2027-03-14T09:00:00-05:00", out
    assert out["plain"] == "2027-03-14T14:00:00Z", out
    # The same steps on a summer date take the summer offset; every result agrees with
    # Python's reader of the same zone database.
    run = run_to_end(base, "p79-clock", {"at": "2027-07-15T03:30:00Z"})
    out = step(run, "plain")["output"]
    zone = zoneinfo.ZoneInfo(NEW_YORK)
    start = datetime.datetime(2027, 7, 15, 3, 30, tzinfo=datetime.timezone.utc).astimezone(zone)
    assert out["shown"] == start.isoformat() == "2027-07-14T23:30:00-04:00", (out, start)
    assert out["day"] == 14
    assert out["next_day"] == (start + datetime.timedelta(days=1)).isoformat(), out
    assert out["midnight"] == start.replace(hour=0, minute=0).isoformat(), out


def check_skipped_and_now(base):
    save(base, chain("p79-edge", [
        date("skipped", "date_add", amount=1, unit="day"),
        transform("now", operation="date_now", output_field="now", utc_offset="Asia/Kolkata"),
        transform("now_utc", operation="date_now", output_field="now_utc"),
        transform("lisbon", operation="date_format", value_path=["at"], output_field="lisbon",
                  utc_offset="Europe/Lisbon", format="yyyy-MM-dd HH:mm ZZ"),
    ], schema=28))
    out = step(run_to_end(base, "p79-edge", {"at": "2027-03-13T02:30:00-05:00"}), "lisbon")["output"]
    # 02:30 is not on the clock on 14 March: it moves ahead by the hour the clock skips.
    assert out["skipped"] == "2027-03-14T03:30:00-04:00", out
    assert out["now"].endswith("+05:30") and out["now_utc"].endswith("Z"), out
    there = datetime.datetime.fromisoformat(out["now"])
    assert abs((there - datetime.datetime.now(datetime.timezone.utc)).total_seconds()) < 120, out
    assert out["lisbon"] == "2027-03-13 07:30 +00:00", out


def check_refusals(base):
    for zone, reason in [("Nowhere/Missing", "not in this system's time zone database"),
                         ("../etc/passwd", "is not a zone name"), ("right/UTC", "is not a zone name"),
                         ("+19:00", "is not a zone name"), ("", "utc_offset")]:
        refused = save(base, chain("p79-refused", [date("out", "date_format", zone=None, utc_offset=zone)], schema=28), status=400)
        assert reason in refused["message"], (zone, refused)
    assert "root:" not in json.dumps(refused)


def check_converter(base):
    def converted(zone):
        export = {"name": "Dated", "settings": {"timezone": zone} if zone else {}, "nodes": [
            {"name": "Go", "type": "n8n-nodes-base.manualTrigger", "parameters": {}},
            {"name": "When", "type": "n8n-nodes-base.dateTime",
             "parameters": {"operation": "addToDate", "magnitude": "={{ $json.at }}", "duration": 1, "timeUnit": "days"}}],
            "connections": {"Go": {"main": [[{"node": "When", "type": "main", "index": 0}]]}}}
        done = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": export})
        assert done["report"]["valid"] is True, done["report"]
        return done["workflow"], json.dumps(done["report"]["pending"])

    workflow, noted = converted(NEW_YORK)
    binding = next(node for node in workflow["nodes"] if node["id"] == "when")["transform"]
    assert binding["utc_offset"] == NEW_YORK and "in the time zone of the n8n workflow" in noted, (binding, noted)
    live = {**workflow, "id": "p79-converted", "permission_mode": "full_access"}
    save(base, live)
    out = step(run_to_end(base, "p79-converted", {"at": "2027-03-13T14:00:00Z"}), "when")["output"]
    assert out[binding["output_field"]] == "2027-03-14T09:00:00-04:00", out
    for zone in (None, "DEFAULT", "Nowhere/Missing"):
        workflow, noted = converted(zone)
        binding = next(node for node in workflow["nodes"] if node["id"] == "when")["transform"]
        assert "utc_offset" not in binding and "no time zone is applied" in noted, (zone, binding, noted)


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        with launch(binary, Path(tmp) / "phase79.sqlite") as base:
            check_the_zones_clock(base)
            check_skipped_and_now(base)
            check_refusals(base)
            check_converter(base)
    print("phase 79 date zone smoke passed")


if __name__ == "__main__":
    main()
