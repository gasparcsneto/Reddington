"""Publish a two-page form and exercise real local workflow admission."""

import json
import os
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase52_run_ceilings_smoke import call, chain, save, step
from studio_phase163_published_idempotency_smoke import post, publish, republish, run, runs_of
from studio_phase174_form_fields_smoke import ended, form, refused, start, task_of


SLUG = "p241-appointment"
SCHEMA = {
    "type": "object",
    "properties": {
        "prompt": {"type": "string", "title": "Visitor"},
        "hour": {"type": "string", "title": "Arrival time", "format": "time"},
        "party": {"type": "integer", "title": "Party size"},
        "outdoors": {"type": "boolean", "title": "Outdoor seat"},
    },
    "required": ["prompt", "hour"],
    "x-reddington-pages": [
        {"title": "About you", "fields": ["prompt"]},
        {"title": "Visit", "fields": ["hour", "party", "outdoors"]},
    ],
}
ANSWER = {"prompt": "Ada", "hour": "09:15:30", "party": 2, "outdoors": False}


def setup(base):
    save(base, chain(SLUG, [{"id": "receipt", "kind": "set", "fields": {"checked": True}}]))
    publish(base, SLUG, input_schema=SCHEMA)


def publication_and_submissions(base, database):
    for invalid in (
        {**SCHEMA, "fields": [{"name": "other"}]},
        {**SCHEMA, "required": ["unknown"]},
        {**SCHEMA, "properties": {**SCHEMA["properties"], "hour": {"type": "object"}}},
        {**SCHEMA, "x-reddington-pages": [{"title": "Duplicate", "fields": ["prompt"]}] * 2},
        {**SCHEMA, "x-reddington-pages": [{"title": "Forgot a field", "fields": ["hour", "party"]},
                                        {"title": "Now", "fields": ["prompt"]}]},
    ):
        status, _, _ = post(base, f"/api/workflows/{SLUG}/publish", {
            "slug": SLUG, "title": "Invalid wizard", "mode": "form", "input_schema": invalid,
        })
        assert status == 400, (status, invalid)
    for invalid in (
        {"hour": "01:00"}, {"prompt": "Ada"}, {**ANSWER, "hour": "24:00"},
        {**ANSWER, "hour": "00:12:60"}, {**ANSWER, "hour": "12:30Z"},
        {**ANSWER, "party": 2.5}, {**ANSWER, "party": 9007199254740992},
        {**ANSWER, "outdoors": "false"}, {**ANSWER, "extra": "Do not admit"},
    ):
        run(base, SLUG, invalid, status=400)
    assert runs_of(database, SLUG) == 0
    accepted, replayed = run(base, SLUG, ANSWER, "appointment-1")
    assert accepted["status"] == "succeeded" and replayed is None, accepted
    first = accepted["run_id"]
    stored = step(ended(base, first), "start")["output"]
    assert {name: stored[name] for name in ANSWER} == ANSWER, stored
    assert "input" not in stored, stored
    changed = {**SCHEMA, "required": [*SCHEMA["required"], "party"]}
    partyless = {"prompt": "Grace", "hour": "10:00"}
    original, _ = run(base, SLUG, partyless, "appointment-2")
    republish(base, SLUG, input_schema=changed)
    run(base, SLUG, partyless, "appointment-3", status=400)
    again, replayed = run(base, SLUG, partyless, "appointment-2")
    assert again["run_id"] == original["run_id"] and replayed == "true", (again, replayed)
    assert runs_of(database, SLUG) == 2


def save_native_form(base):
    flow = "p241-native"
    fields = [{"key": "departure", "label": "Departure", "field_type": "time", "required": True},
              {"key": "arrival", "label": "Arrival", "field_type": "time", "default_value": "09:00"}]
    save(base, chain(flow, [form(fields)]))
    return flow, fields


def native_time(base):
    flow, fields = save_native_form(base)
    bad_default = {**fields[1], "default_value": "25:15"}
    call(base, "/api/workflows", method="POST", status=400,
         payload={"workflow": chain(flow, [form([bad_default])])})
    current = start(base, flow)
    pending = task_of(base, current)
    refused(base, pending, {"departure": "7:00"}, "field departure must be a time")
    refused(base, pending, {"departure": None}, "missing required field departure")
    call(base, f"/api/human-tasks/{pending['id']}/respond", method="POST",
         payload={"decision": "submit", "values": {"departure": "00:05:10"}})
    assert step(ended(base, current), "ask")["output"]["values"] == {
        "departure": "00:05:10", "arrival": "09:00",
    }


def main():
    binary = test_binary()
    with TemporaryDirectory() as folder:
        database = Path(folder) / "forms.sqlite"
        with launch(binary, database) as base:
            setup(base)
            if "--browser" in sys.argv:
                with launch(binary, Path(folder) / "studio.sqlite") as studio:
                    save_native_form(studio)
                    subprocess.run(
                        ["node", str(Path(__file__).parent / "e2e" / "phase241_paged_forms.cjs")],
                        timeout=70, check=True, env={**os.environ, "REDDINGTON_PHASE241": json.dumps({
                            "base": base, "slug": SLUG, "studio": studio,
                        })},
                    )
                assert runs_of(database, SLUG) == 1
            else:
                publication_and_submissions(base, database)
                native_time(base)
    print(json.dumps({"studio_phase241_paged_forms": "passed", "browser": "--browser" in sys.argv}))


if __name__ == "__main__":
    main()
