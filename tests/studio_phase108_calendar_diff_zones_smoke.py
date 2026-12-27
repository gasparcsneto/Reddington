"""Calendar month/year differences follow the selected clock; elapsed units do not."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform

ZONE = "America/New_York"
START = "2026-03-07T15:00:00Z"
END = "2026-04-07T14:00:00Z"


def diff(node_id, unit, zone=None, reverse=False):
    fields = {"operation": "date_diff", "unit": unit, "output_field": node_id,
              "value_path": ["end" if reverse else "begin"],
              "other_path": ["begin" if reverse else "end"]}
    if zone:
        fields["utc_offset"] = zone
    return transform(node_id, **fields)


def main():
    with TemporaryDirectory() as tmp, launch(test_binary(), Path(tmp) / "date-diff.sqlite") as base:
        nodes = [diff("months", "month", ZONE), diff("back", "month", ZONE, True),
                 diff("plain", "month"), diff("fixed", "month", "-05:00"),
                 diff("hours", "hour", ZONE), diff("days", "day", ZONE)]
        save(base, chain("calendar-diff", nodes, schema=28))
        run = run_to_end(base, "calendar-diff", {"begin": START, "end": END})
        assert run["state"] == "succeeded", run
        out = step(run, "days")["output"]
        assert out["months"] == 1 and out["back"] == -1, out
        assert out["plain"] == 0 and out["fixed"] == 0, out
        assert out["hours"] == 743 and abs(out["days"] - 743 / 24) < 1e-9, out
        early = run_to_end(base, "calendar-diff", {"begin": START, "end": "2026-04-07T13:59:59Z"})
        assert step(early, "months")["output"]["months"] == 0, early
        # Linked chat uses the same calendar operation through the durable workflow.
        save(base, chain("calendar-chat", [
            {"id": "dates", "kind": "set", "fields": {"begin": START, "end": END}},
            diff("months", "month", ZONE),
            transform("answer", operation="template", template="Months: {{input.months}}", output_field="reply"),
        ], schema=28))
        chat = call(base, "/api/chat/sessions", method="POST", status=201,
                    payload={"mode": "workflow", "workflow_id": "calendar-chat", "title": "Calendar"})
        turn = call(base, f"/api/chat/sessions/{chat['id']}/messages", method="POST",
                    payload={"content": "Compare dates"})
        assert turn["assistant"]["content"] == "Months: 1", turn
        # A single-unit n8n calendar difference includes the actual configured zone.
        export = {"name": "Calendar diff", "settings": {"timezone": ZONE}, "nodes": [
            {"name": "Go", "type": "n8n-nodes-base.manualTrigger", "parameters": {}},
            {"name": "When", "type": "n8n-nodes-base.dateTime", "parameters": {
                "operation": "getTimeBetweenDates", "startDate": "={{ $json.begin }}",
                "endDate": "={{ $json.end }}", "units": ["month"]}},
        ], "connections": {"Go": {"main": [[{"node": "When", "type": "main", "index": 0}]]}}}
        converted = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": export})
        binding = next(n["transform"] for n in converted["workflow"]["nodes"] if n["kind"] == "transform")
        assert binding["operation"] == "date_diff" and binding["utc_offset"] == ZONE, binding
        assert converted["report"]["valid"], converted
    print(json.dumps({"calendar_diff_zones": "passed"}))


if __name__ == "__main__":
    main()
