"""Preserve Execute Once only for an imported Switch with equivalent routes."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, step


def imported_source(*, all_matches=False, always=False):
    rule = {
        "conditions": {
            "options": {"caseSensitive": True, "typeValidation": "strict"},
            "combinator": "and",
            "conditions": [{
                "leftValue": "={{ $json.class }}", "rightValue": "urgent",
                "operator": {"type": "string", "operation": "equals"},
            }],
        },
    }
    return {
        "name": "Imported item switch", "nodes": [
            {"name": "Start", "type": "n8n-nodes-base.manualTrigger", "parameters": {}},
            {"name": "Route", "type": "n8n-nodes-base.switch",
             "executeOnce": True, "alwaysOutputData": always, "parameters": {
                 "rules": {"values": [rule]}, "options": {
                     "fallbackOutput": "extra", "allMatchingOutputs": all_matches,
                 },
             }},
            *[{"name": name, "type": "n8n-nodes-base.set", "parameters": {
                "assignments": {"assignments": [{"name": "side", "type": "string", "value": name}]},
            }} for name in ("Fast", "Other")],
        ],
        "connections": {
            "Start": {"main": [[{"node": "Route", "index": 0}]]},
            "Route": {"main": [[{"node": "Fast", "index": 0}], [{"node": "Other", "index": 0}]]},
        },
    }


def imported(base):
    route = "/api/integrations/n8n/convert"
    result = call(base, route, method="POST", payload={"workflow": imported_source(), "save": True})
    flow, saved = result["workflow"], result["saved"]
    assert flow["permission_mode"] == "plan" and flow["item_mode"], result["report"]
    switch = next(node for node in flow["nodes"] if node["kind"] == "switch")
    assert switch["execute_once"] is True
    key = saved["workflow_id"]
    call(base, f"/api/workflows/{key}/permission-mode", method="PUT", payload={
        "permission_mode": "auto", "expected_revision": saved["revision"],
    })
    logged = run_to_end(base, key, {"items": [{"class": "normal"}, {"class": "urgent"}]})
    assert step(logged, "fast")["state"] == "skipped"
    assert logged["output"]["other"]["items"][0]["json"]["side"] == "Other"

    case_insensitive = imported_source()
    rules = case_insensitive["nodes"][1]["parameters"]["rules"]["values"]
    rules[0]["conditions"]["options"]["caseSensitive"] = False
    loose = imported_source()
    loose["nodes"][1]["parameters"]["rules"]["values"][0]["conditions"]["options"]["typeValidation"] = "loose"
    mapped_fallback = imported_source()
    mapped_fallback["nodes"][1]["parameters"]["options"]["fallbackOutput"] = "0"
    for source in (
        imported_source(all_matches=True), imported_source(always=True),
        case_insensitive, loose, mapped_fallback,
    ):
        review = call(base, route, method="POST", payload={"workflow": source})
        assert not review["workflow"].get("item_mode")
        assert "Execute Once" in json.dumps(review["report"]["pending"]), review["report"]


if __name__ == "__main__":
    with TemporaryDirectory() as directory:
        with launch(test_binary(), Path(directory) / "switch-import.sqlite") as base:
            imported(base)
    print(json.dumps({"studio_phase220_item_switch_import": "passed"}))
