"""Date functions of template tokens on the clock of a time zone: `date_in`,
`date_add` with a zone, and the n8n converter writing the workflow's zone
after `$now`."""

import datetime
from pathlib import Path
from tempfile import TemporaryDirectory
from zoneinfo import ZoneInfo

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform

ORDER = {"created": "2026-03-09T14:05:00Z", "late": "2026-03-09T01:30:00Z", "before": "2026-03-07T15:00:00Z"}


def preview(base, template):
    return call(base, "/api/expressions/preview", method="POST",
                payload={"template": template, "context": {"input": ORDER}})


def check_previews(base):
    listed = call(base, "/api/expressions/functions")
    by_name = {item["name"]: item for item in listed["functions"]}
    assert len(by_name) == 39 and by_name["date_in"]["group"] == "Date", sorted(by_name)
    assert "time zone" in by_name["date_add"]["about"], by_name["date_add"]

    cases = {
        '{{input.created | date_in: "-03:00"}}': "2026-03-09T11:05:00-03:00",
        '{{input.created | date_in: "America/Sao_Paulo" | date: "dd/MM HH:mm"}}': "09/03 11:05",
        # The day in a zone is not always the day in UTC.
        '{{input.late | date: "yyyy-MM-dd"}}': "2026-03-09",
        '{{input.late | date_in: "America/Sao_Paulo" | date: "yyyy-MM-dd"}}': "2026-03-08",
        # New York moves its clock on 8 March 2026.
        '{{input.before | date_add: 1, "day", "America/New_York"}}': "2026-03-08T10:00:00-04:00",
        '{{input.before | date_add: 24, "hour", "America/New_York"}}': "2026-03-08T11:00:00-04:00",
        '{{input.before | date_add: 1, "day"}}': "2026-03-08T15:00:00Z",
    }
    for template, expected in cases.items():
        done = preview(base, template)
        assert done["rendered"] == expected and not done["unresolved_tokens"], (template, done)

    # A zone this machine does not know is not guessed: the token stays as written.
    for token in ['input.created | date_in: "Nowhere/Missing"', 'input.created | date_in',
                  'input.created | date_add: 1, "day", "Nowhere/Missing"']:
        done = preview(base, "{{" + token + "}}")
        assert done["unresolved_tokens"] == [token] and done["rendered"] == "{{" + token + "}}", done

    # The clock, read in a zone, is the hour that zone shows now.
    done = preview(base, '{{$now | date_in: "Asia/Tokyo" | date: "yyyy-MM-dd HH"}}|{{$now | date: "yyyy-MM-dd HH"}}')
    tokyo, utc = done["rendered"].split("|")
    now = datetime.datetime.now(datetime.timezone.utc)
    near = [(now + datetime.timedelta(minutes=delta)) for delta in (-1, 0)]
    assert utc in {moment.strftime("%Y-%m-%d %H") for moment in near}, (utc, now)
    assert tokyo in {moment.astimezone(ZoneInfo("Asia/Tokyo")).strftime("%Y-%m-%d %H") for moment in near}, (tokyo, now)


def check_run(base):
    save(base, chain("p83-zone", [
        transform("local", operation="template", output_field="local",
                  template='{{input.created | date_in: "America/Sao_Paulo" | date: "HH:mm"}} on '
                           '{{input.late | date_in: "America/Sao_Paulo" | date: "EEEE"}}'),
        transform("due", operation="template", output_field="due",
                  template='{{input.before | date_add: 1, "day", "America/New_York" | date: "yyyy-MM-dd HH:mm ZZ"}}'),
    ]))
    run = run_to_end(base, "p83-zone", ORDER)
    assert run["state"] == "succeeded", run
    assert step(run, "local")["output"]["local"] == "11:05 on Sunday", step(run, "local")
    assert step(run, "due")["output"]["due"] == "2026-03-08 10:00 -04:00", step(run, "due")


def check_converter(base):
    def n8n(kind, name, parameters):
        return {"name": name, "type": f"n8n-nodes-base.{kind}", "typeVersion": 2, "position": [0, 0], "parameters": parameters}

    def convert(workflow_id, zone):
        export = {"name": "Stamp", "nodes": [
            n8n("manualTrigger", "Go", {}),
            n8n("set", "Card", {"assignments": {"assignments": [
                {"name": "day", "value": "={{ $now.toFormat('yyyy-MM-dd HH') }}"},
                {"name": "sent", "value": "=Sent {{ $now }}"}]}})],
            "connections": {"Go": {"main": [[{"node": "Card", "type": "main", "index": 0}]]}}}
        if zone:
            export["settings"] = {"timezone": zone}
        done = call(base, "/api/integrations/n8n/convert", method="POST",
                    payload={"workflow": export, "save": True, "workflow_id": workflow_id})
        assert done["report"]["valid"] is True, done["report"]
        templates = {node["transform"]["output_field"]: node["transform"]["template"]
                     for node in done["workflow"]["nodes"] if node["kind"] == "transform"}
        return templates, " | ".join(item["reason"] for item in done["report"]["pending"])

    templates, reasons = convert("p83-tokyo", "Asia/Tokyo")
    assert templates == {"day": '{{$now | date_in: "Asia/Tokyo" | date: "yyyy-MM-dd HH"}}',
                         "sent": 'Sent {{$now | date_in: "Asia/Tokyo"}}'}, templates
    assert "read in the time zone of the n8n workflow" in reasons and "written in UTC here" not in reasons, reasons

    for workflow_id, zone in (("p83-none", None), ("p83-unknown", "Nowhere/Missing")):
        templates, reasons = convert(workflow_id, zone)
        assert templates["day"] == '{{$now | date: "yyyy-MM-dd HH"}}' and "written in UTC here" in reasons, (zone, templates, reasons)

    # The converted workflow, run: the stamp is the hour Tokyo shows.
    stored = call(base, "/api/workflows/p83-tokyo")["workflow"]
    stored["permission_mode"] = "full_access"
    stored["id"] = "p83-tokyo-run"
    save(base, stored)
    run = run_to_end(base, "p83-tokyo-run", {})
    assert run["state"] == "succeeded", run
    now = datetime.datetime.now(datetime.timezone.utc)
    near = {(now + datetime.timedelta(minutes=delta)).astimezone(ZoneInfo("Asia/Tokyo")).strftime("%Y-%m-%d %H")
            for delta in (-1, 0)}
    outputs = {key: value for item in run["steps"] for key, value in (item.get("output") or {}).items()}
    assert outputs["day"] in near, (outputs, near)
    assert outputs["sent"].startswith("Sent ") and outputs["sent"].endswith("+09:00"), outputs


def main():
    with TemporaryDirectory() as tmp:
        with launch(test_binary(), Path(tmp) / "phase83.sqlite") as base:
            check_previews(base)
            check_run(base)
            check_converter(base)
    print("phase 83 expression zone smoke passed")


if __name__ == "__main__":
    main()
