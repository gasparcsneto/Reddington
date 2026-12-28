"""Phase 168: one time zone for a whole workflow.

A workflow names the zone its clock is read in. Its registered schedules,
`{{$now}}` and `{{$today}}` in the texts its steps fill in, and its date
steps follow it, each where it names no zone of its own. A workflow without
the setting reads the clock in UTC, as before. A real server; nothing leaves
this machine.
"""
import datetime
import json
import os
import sys
import threading
import time
import zoneinfo
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, step, transform, wait_run
from studio_phase76_webhook_options_smoke import post

CHECKS = 0
ZONE = "America/Sao_Paulo"
THERE = zoneinfo.ZoneInfo(ZONE)
HOUR_MS = 3_600_000
DAY_MS = 24 * HOUR_MS
AT = "2027-01-04T01:30:00Z"


def check(condition, detail=None):
    global CHECKS
    CHECKS += 1
    assert condition, detail


def flow(identity, nodes=None, zone=None, schedule=None, schema=29):
    trigger = {"trigger_type": "schedule", "schedule": schedule} if schedule else None
    workflow = chain(identity, nodes or [{"id": "mark", "kind": "set", "fields": {"ran": True}}], schema=schema, trigger=trigger)
    if zone is not None:
        workflow["time_zone"] = zone
    return workflow


def save(base, workflow, revision=None, status=201):
    return call(base, "/api/workflows", method="POST", status=status,
                payload={"workflow": workflow, "expected_revision": revision})


def sync(base, workflow):
    triggers = call(base, "/api/triggers/sync", method="POST",
                    payload={"workflow_id": workflow["id"], "workflow": workflow})["triggers"]
    check(len(triggers) == 1, triggers)
    return triggers[0]


def shown(base, registration):
    return next(item for item in call(base, "/api/triggers") if item["id"] == registration["id"])


def on_clock(registration, zone):
    upcoming = registration["next_run_at"]
    check(0 < upcoming - time.time() * 1000 <= 8 * DAY_MS, registration)
    return datetime.datetime.fromtimestamp(upcoming / 1000, zone)


def the_setting(base):
    workflow = flow("p168-kept", zone=ZONE)
    save(base, workflow)
    kept = call(base, "/api/workflows/p168-kept")["workflow"]
    check(kept["time_zone"] == ZONE, kept)
    # It travels with the export.
    bundle = json.dumps(call(base, "/api/workflows/p168-kept/export"))
    check(f'"time_zone": "{ZONE}"' in bundle or f'"time_zone":"{ZONE}"' in bundle, bundle[:400])
    # A fixed offset is a zone too; UTC by name as well.
    for index, zone in enumerate(("-03:00", "+05:30", "UTC", "Europe/Lisbon", "Asia/Kolkata")):
        save(base, flow(f"p168-zone-{index}", zone=zone))
    # A workflow without the setting is written as before.
    save(base, flow("p168-plain"))
    check("time_zone" not in json.dumps(call(base, "/api/workflows/p168-plain")))
    # What is no zone this host can read is refused when the workflow is saved.
    for bad in ("Nowhere/Missing", "../etc/passwd", "", " UTC", "UTC ", "+27:00", "right/UTC", "A" * 65, "America/São_Paulo"):
        answer = call(base, "/api/workflows", method="POST", status=400,
                      payload={"workflow": flow("p168-bad", zone=bad), "expected_revision": None})
        check("time_zone" in json.dumps(answer), (bad, answer))
    for wrong in (3, ["UTC"], {"name": "UTC"}):
        document = flow("p168-bad")
        document["time_zone"] = wrong
        status, _ = post(base, "/api/workflows", {"workflow": document, "expected_revision": None})
        check(status in (400, 422), (wrong, status))
    call(base, "/api/workflows/p168-bad", status=404)


def schedules(base):
    # Without the setting: nine is nine in UTC, and the line is as written.
    plain = flow("p168-nine-utc", schedule="0 9 * * *")
    save(base, plain)
    registration = sync(base, plain)
    check(registration["schedule_expr"] == "0 9 * * *", registration)
    at = on_clock(registration, datetime.timezone.utc)
    check((at.hour, at.minute) == (9, 0), at)

    # With it: nine is nine there, and the registered line says so.
    zoned = flow("p168-nine-there", zone=ZONE, schedule="0 9 * * *")
    save(base, zoned)
    registration = sync(base, zoned)
    check(registration["schedule_expr"] == f"TZ={ZONE} 0 9 * * *", registration)
    at = on_clock(registration, THERE)
    check((at.hour, at.minute) == (9, 0), at)
    check(on_clock(registration, datetime.timezone.utc).hour == 12, registration)
    check(ZONE in (registration.get("next_run_preview") or ""), registration)

    # It fires at that time, runs the workflow, and the next slot is on the same clock.
    due = registration["next_run_at"]
    ticked = call(base, "/api/triggers/tick", method="POST", payload={"now_ms": due + 5})
    check(any(item.get("ok") is True for item in ticked["fired"]), ticked)
    after = shown(base, registration)
    check(after["trigger_count"] == 1 and after["next_run_at"] == due + DAY_MS, after)
    events = call(base, f"/api/triggers/{registration['id']}/events")
    check(events and events[0].get("run_id"), events[:1])

    # Registered again, the zone is written once.
    again = sync(base, zoned)
    check(again["id"] == registration["id"] and again["schedule_expr"] == f"TZ={ZONE} 0 9 * * *", again)

    # A line with its own zone keeps it; one that follows no clock is left alone.
    own = flow("p168-own", zone=ZONE, schedule="TZ=Asia/Tokyo 0 9 * * *")
    save(base, own)
    registration = sync(base, own)
    check(registration["schedule_expr"] == "TZ=Asia/Tokyo 0 9 * * *", registration)
    check(on_clock(registration, zoneinfo.ZoneInfo("Asia/Tokyo")).hour == 9, registration)
    every = flow("p168-every", zone=ZONE, schedule="@every 15m")
    save(base, every)
    registration = sync(base, every)
    check(registration["schedule_expr"] == "@every 15m", registration)
    check(0 < registration["next_run_at"] - time.time() * 1000 <= 15 * 60_000 + 5_000, registration)
    # A time given once without an offset is read on the workflow's clock.
    year = datetime.datetime.now(THERE).year + 1
    once = flow("p168-once", zone=ZONE, schedule=f"at:{year}-03-05T09:00")
    save(base, once)
    registration = sync(base, once)
    check(registration["schedule_expr"] == f"TZ={ZONE} at:{year}-03-05T09:00", registration)
    at = datetime.datetime.fromtimestamp(registration["next_run_at"] / 1000, THERE)
    check((at.year, at.month, at.day, at.hour, at.minute) == (year, 3, 5, 9, 0), at)

    # A new line given to a registration takes the zone it was registered with.
    zoned_id = again["id"]
    patched = call(base, f"/api/triggers/{zoned_id}", method="PATCH", payload={"schedule_expr": "30 7 * * *"})
    check(patched["schedule_expr"] == f"TZ={ZONE} 30 7 * * *", patched)
    at = on_clock(patched, THERE)
    check((at.hour, at.minute) == (7, 30), at)
    patched = call(base, f"/api/triggers/{zoned_id}", method="PATCH", payload={"schedule_expr": "TZ=UTC 30 7 * * *"})
    check(patched["schedule_expr"] == "TZ=UTC 30 7 * * *", patched)

    # A newer revision in another zone does not move what is registered, as a
    # newer schedule line would not; registering again does.
    moved = flow("p168-nine-there", zone="Asia/Tokyo", schedule="0 9 * * *")
    save(base, moved, revision=1)
    check(shown(base, again)["schedule_expr"] == "TZ=UTC 30 7 * * *", shown(base, again))
    registration = sync(base, moved)
    check(registration["id"] == zoned_id and registration["schedule_expr"] == "TZ=Asia/Tokyo 0 9 * * *", registration)
    check(on_clock(registration, zoneinfo.ZoneInfo("Asia/Tokyo")).hour == 9, registration)
    # The setting taken away, the line is as written again.
    bare = flow("p168-nine-there", schedule="0 9 * * *")
    save(base, bare, revision=2)
    registration = sync(base, bare)
    check(registration["schedule_expr"] == "0 9 * * *", registration)
    check(on_clock(registration, datetime.timezone.utc).hour == 9, registration)


CLOCK = [
    transform("stamp", operation="template", output_field="stamp",
              template="{{$now}}|{{$today}}|{{$now | date: \"x\"}}|{{$now | date: \"HH\"}}|{{$now | date_in: \"UTC\" | date: \"HH\"}}"),
    transform("shown", operation="date_format", value_path=["at"], output_field="shown", format="yyyy-MM-dd HH:mm"),
    transform("tokyo", operation="date_format", value_path=["at"], output_field="tokyo", format="yyyy-MM-dd HH:mm",
              utc_offset="Asia/Tokyo"),
    transform("hour", operation="date_extract", value_path=["at"], output_field="hour", part="hour"),
    transform("next", operation="date_add", value_path=["at"], output_field="next", amount=1, unit="day"),
    transform("now", operation="date_now", output_field="now"),
    {"id": "script", "kind": "code", "code": {"language": "python", "timeout_ms": 2000,
     "script": "result = {'count': len(vars), 'zone': vars.get('$time_zone', 'none'), 'region': vars.get('REGION', '')}"}},
    transform("var", operation="template", output_field="var", template="[{{vars.$time_zone}}] [{{vars.REGION}}]"),
]


def read(run):
    out = {node["id"]: step(run, node["id"])["output"] for node in CLOCK}
    stamp = out["stamp"]["stamp"].split("|")
    return out, stamp


def clocks(base):
    call(base, "/api/variables", method="POST", status=201,
         payload={"id": "p168-region", "key": "REGION", "value": "south", "description": ""})

    # Without the setting: UTC everywhere, as before.
    save(base, flow("p168-clock-utc", CLOCK))
    before = datetime.datetime.now(datetime.timezone.utc)
    run = run_to_end(base, "p168-clock-utc", {"at": AT})
    check(run["state"] == "succeeded", run)
    out, stamp = read(run)
    after = datetime.datetime.now(datetime.timezone.utc)
    check(stamp[0].endswith("Z") and stamp[1] in (before.date().isoformat(), after.date().isoformat()), stamp)
    check(stamp[3] == stamp[4], stamp)
    check(out["shown"]["shown"] == "2027-01-04 01:30" and out["hour"]["hour"] == 1, out)
    check(out["tokyo"]["tokyo"] == "2027-01-04 10:30", out)
    check(out["next"]["next"].startswith("2027-01-05T01:30") and out["now"]["now"].endswith("Z"), out)
    check(out["script"]["result"] == {"count": 1, "zone": "none", "region": "south"}, out["script"])
    check(out["var"]["var"] == "[] [south]", out["var"])

    # With it: the same instants, read on the workflow's clock.
    save(base, flow("p168-clock-there", CLOCK, zone=ZONE))
    before = datetime.datetime.now(THERE)
    started = time.time() * 1000
    run = run_to_end(base, "p168-clock-there", {"at": AT})
    check(run["state"] == "succeeded", run)
    out, stamp = read(run)
    after = datetime.datetime.now(THERE)
    check(stamp[0].endswith("-03:00") and stamp[0][10] == "T", stamp)
    check(stamp[1] in (before.date().isoformat(), after.date().isoformat()), stamp)
    check(started - 2_000 <= int(stamp[2]) <= time.time() * 1000 + 2_000, stamp)
    check((int(stamp[4]) - int(stamp[3])) % 24 == 3, stamp)
    check(out["shown"]["shown"] == "2027-01-03 22:30" and out["hour"]["hour"] == 22, out)
    # A step's own zone wins over the workflow's.
    check(out["tokyo"]["tokyo"] == "2027-01-04 10:30", out)
    check(out["next"]["next"].startswith("2027-01-04T22:30") and out["next"]["next"].endswith("-03:00"), out["next"])
    check(out["now"]["now"].endswith("-03:00"), out["now"])
    # The zone is not a variable: a script is not handed it, and no token names it.
    check(out["script"]["result"] == {"count": 1, "zone": "none", "region": "south"}, out["script"])
    check(out["var"]["var"] == "[] [south]", out["var"])

    # A run started after a save is on the revision saved, and reads its clock.
    save(base, flow("p168-clock-there", CLOCK, zone="+05:30"), revision=1)
    out, stamp = read(run_to_end(base, "p168-clock-there", {"at": AT}))
    check(stamp[0].endswith("+05:30") and out["shown"]["shown"] == "2027-01-04 07:00", (stamp, out["shown"]))
    save(base, flow("p168-clock-there", CLOCK), revision=2)
    out, stamp = read(run_to_end(base, "p168-clock-there", {"at": AT}))
    check(stamp[0].endswith("Z") and out["shown"]["shown"] == "2027-01-04 01:30", (stamp, out["shown"]))


class Echo(BaseHTTPRequestHandler):
    """Keeps what an `http` step sent, so the clock it was written on can be read."""
    received = []

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")
        Echo.received.append(body)
        answer = b'{"ok": true}'
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(answer)))
        self.end_headers()
        self.wfile.write(answer)

    def log_message(self, *_):
        return


def pinned(base, echo, apart):
    """A run keeps the clock of the revision it was started with.

    Revision 1 is saved in one zone and a run is started and left waiting for
    a person. Revision 2 is saved in another zone. The first run, a run
    started afterwards and a replay of the first each read the clock of the
    revision they run.
    """
    stamp_text = "{{$now}}|{{$today}}|{{$now | date: \"x\"}}"

    def nodes(tag):
        return [
            transform("first", operation="template", output_field="stamp", template=stamp_text),
            transform("first_shown", operation="date_format", value_path=["at"], output_field="shown", format="yyyy-MM-dd HH:mm"),
            {"id": "review", "kind": "human_input", "human_input": {
                "title": "At {{$now}}", "instructions": "Go on?", "require_decision": True, "on_reject": "cancel",
                "fields": [{"key": "notes", "label": "Notes", "field_type": "text", "required": False}]}},
            transform("after", operation="template", output_field="stamp", template=stamp_text),
            transform("after_shown", operation="date_format", value_path=["at"], output_field="shown", format="yyyy-MM-dd HH:mm"),
            # Filled by workflow id inside the step, not by the step's claim.
            {"id": "send", "kind": "http", "retry": {"max_retries": 0, "backoff_ms": 10}, "http": {
                "method": "POST", "url": echo + "/echo", "allow_private_hosts": True, "timeout_ms": 5000,
                "body_json": {"tag": tag, "now": "{{$now}}", "today": "{{$today}}"}}},
            {"id": "script", "kind": "code", "code": {"language": "python", "timeout_ms": 2000,
             "script": "result = {'zone': vars.get('$time_zone', 'none')}"}},
        ]

    def start(identity):
        run_id = call(base, "/api/runs", method="POST", status=202,
                      payload={"workflow_id": identity, "input": {"at": AT}})["run_id"]
        return run_id, waiting(run_id)

    def waiting(run_id):
        deadline = time.time() + 30
        while time.time() < deadline:
            task = next((item for item in call(base, "/api/human-tasks?status=pending") if item["run_id"] == run_id), None)
            if task:
                return task
            time.sleep(0.05)
        raise AssertionError(("no task", call(base, f"/api/runs/{run_id}")))

    def go_on(task):
        call(base, f"/api/human-tasks/{task['id']}/respond", method="POST",
             payload={"decision": "approve", "values": {}, "comment": None})
        run = wait_run(base, task["run_id"])
        check(run["state"] == "succeeded", run)
        return run

    def stamp(run, node):
        written, today, instant = step(run, node)["output"]["stamp"].split("|")
        return written, today, int(instant)

    def sent(tag):
        found = [body for body in Echo.received if body.get("tag") == tag]
        check(len(found) >= 1, (tag, Echo.received))
        return found[-1]

    def reads(run, tag, ends, shown, task):
        """Every step of the run, before and after the pause, read this clock."""
        for node in ("first", "after"):
            check(stamp(run, node)[0].endswith(ends), (node, stamp(run, node)))
        for node in ("first_shown", "after_shown"):
            check(step(run, node)["output"]["shown"] == shown, (node, step(run, node)["output"]))
        check(task["title"].endswith(ends), task["title"])
        check(sent(tag)["now"].endswith(ends), sent(tag))
        check(step(run, "script")["output"]["result"] == {"zone": "none"}, step(run, "script")["output"])

    there, there_shown = "-03:00", "2027-01-03 22:30"
    east, east_shown = "+05:30", "2027-01-04 07:00"
    utc, utc_shown = "Z", "2027-01-04 01:30"
    name = "p168-pinned" + ("-apart" if apart else "")

    # Revision 1 on one clock; its run takes its first steps and waits.
    save(base, flow(name, nodes(name), zone=there))
    old, old_task = start(name)
    paused = call(base, f"/api/runs/{old}")
    check(paused["revision"] == 1 and stamp(paused, "first")[0].endswith(there), paused)
    # Revision 2 on another clock, before the run's next step.
    save(base, flow(name, nodes(name), zone=east), revision=1)
    check(call(base, f"/api/workflows/{name}")["workflow"]["time_zone"] == east)
    # No run is in hand in the preview: it shows the clock a run started now would read.
    shown_now = call(base, "/api/expressions/preview", method="POST", payload={"template": "{{$now}}", "workflow_id": name})
    check(shown_now["rendered"].endswith(east), shown_now)
    time.sleep(0.02)
    done = go_on(old_task)
    check(done["revision"] == 1, done["revision"])
    reads(done, name, there, there_shown, old_task)
    # The zone is kept; the moment is not: each step read the time when it ran.
    check(stamp(done, "after")[2] > stamp(done, "first")[2], (stamp(done, "first"), stamp(done, "after")))
    check(abs(stamp(done, "after")[2] - time.time() * 1000) < 60_000, stamp(done, "after"))

    # A run started now is on revision 2 and reads its clock.
    Echo.received.clear()
    new, new_task = start(name)
    fresh = go_on(new_task)
    check(fresh["revision"] == 2, fresh["revision"])
    reads(fresh, name, east, east_shown, new_task)

    # A replay of the first run runs revision 1 again, on its clock.
    Echo.received.clear()
    again = call(base, f"/api/runs/{old}/replay", method="POST", status=202)["run_id"]
    again_task = waiting(again)
    replayed = go_on(again_task)
    check(replayed["revision"] == 1 and replayed["id"] not in (old, new), replayed)
    reads(replayed, name, there, there_shown, again_task)
    check(stamp(replayed, "first")[2] > stamp(done, "after")[2], (stamp(done, "after"), stamp(replayed, "first")))
    # What the first run wrote is as it was written.
    check(stamp(call(base, f"/api/runs/{old}"), "first") == stamp(done, "first"))

    # A run started before the workflow named a zone stays on UTC,
    Echo.received.clear()
    plain = name + "-plain"
    save(base, flow(plain, nodes(plain)))
    old, old_task = start(plain)
    save(base, flow(plain, nodes(plain), zone=east), revision=1)
    done = go_on(old_task)
    reads(done, plain, utc, utc_shown, old_task)
    Echo.received.clear()
    again_task = waiting(call(base, f"/api/runs/{old}/replay", method="POST", status=202)["run_id"])
    reads(go_on(again_task), plain, utc, utc_shown, again_task)
    # and one started with a zone keeps it when a later revision names none.
    Echo.received.clear()
    kept = name + "-kept"
    save(base, flow(kept, nodes(kept), zone=there))
    old, old_task = start(kept)
    save(base, flow(kept, nodes(kept)), revision=1)
    reads(go_on(old_task), kept, there, there_shown, old_task)
    Echo.received.clear()
    new, new_task = start(kept)
    reads(go_on(new_task), kept, utc, utc_shown, new_task)


def previews(base):
    def preview(template, **more):
        return call(base, "/api/expressions/preview", method="POST", payload={"template": template, **more})

    save(base, flow("p168-preview", zone=ZONE))
    there = preview("{{$now}}|{{$today}}", workflow_id="p168-preview")
    check(there["rendered"].split("|")[0].endswith("-03:00") and not there["unresolved_tokens"], there)
    # No workflow, or one without the setting: UTC. A request does not bring its own clock.
    check(preview("{{$now}}")["rendered"].endswith("Z"))
    check(preview("{{$now}}", workflow_id="p168-plain")["rendered"].endswith("Z"))
    forged = preview("{{$now}}|[{{vars.$time_zone}}]", context={"vars": {"$time_zone": "Asia/Tokyo"}})
    check(forged["rendered"].split("|")[0].endswith("Z") and forged["rendered"].endswith("|[]"), forged)
    forged = preview("{{$now}}", workflow_id="p168-preview", context={"vars": {"$time_zone": "Asia/Tokyo"}})
    check(forged["rendered"].endswith("-03:00"), forged)
    # The picker lists variables, and the zone is not one.
    fields = json.dumps(call(base, "/api/workflows/p168-preview/nodes/mark/upstream-fields"))
    check("$time_zone" not in fields and "REGION" in fields, fields[:400])


def converted(base):
    def export(zone):
        document = {"name": "Zoned", "nodes": [
            {"name": "Start", "type": "n8n-nodes-base.manualTrigger", "parameters": {}},
            {"name": "Mark", "type": "n8n-nodes-base.set", "parameters": {
                "assignments": {"assignments": [{"name": "a", "value": "1", "type": "string"}]}}}],
            "connections": {"Start": {"main": [[{"node": "Mark", "type": "main", "index": 0}]]}}}
        if zone:
            document["settings"] = {"timezone": zone}
        return call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": document})

    result = export(ZONE)
    check(result["report"]["valid"] is True and result["workflow"]["time_zone"] == ZONE, result["report"])
    check("reads its clock in UTC" not in json.dumps(result["report"]["pending"]), result["report"]["pending"])
    check("time_zone" not in export(None)["workflow"])
    default = export("DEFAULT")
    check("time_zone" not in default["workflow"] and "time zone of its n8n instance" in json.dumps(default["report"]["pending"]),
          default["report"])
    unread = export("Nowhere/Missing")
    check("time_zone" not in unread["workflow"] and "cannot be read here" in json.dumps(unread["report"]["pending"]),
          unread["report"])
    # What was converted is saved with its zone.
    workflow = {**result["workflow"], "id": "p168-converted", "name": "p168-converted"}
    save(base, workflow)
    check(call(base, "/api/workflows/p168-converted")["workflow"]["time_zone"] == ZONE)


def main():
    saved = os.environ.get("REDDINGTON_AUTH_FILE")
    os.environ.pop("REDDINGTON_AUTH_FILE", None)
    try:
        peer = ThreadingHTTPServer(("127.0.0.1", 0), Echo)
        threading.Thread(target=peer.serve_forever, daemon=True).start()
        echo = f"http://127.0.0.1:{peer.server_address[1]}"
        with TemporaryDirectory() as tmp:
            with launch(test_binary(), Path(tmp) / "phase168.sqlite") as base:
                the_setting(base)
                schedules(base)
                clocks(base)
                pinned(base, echo, apart=False)
                previews(base)
                converted(base)
            # The same with the steps run by a worker in a process of its own.
            apart = Path(tmp) / "apart.sqlite"
            with launch(test_binary(), apart, worker_mode="external") as base:
                with launch(test_binary(), apart, command=("worker",), worker_mode="external"):
                    pinned(base, echo, apart=True)
        peer.shutdown()
    finally:
        if saved is not None:
            os.environ["REDDINGTON_AUTH_FILE"] = saved
    print(json.dumps({"studio_phase168_workflow_time_zone": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    sys.exit(main())
