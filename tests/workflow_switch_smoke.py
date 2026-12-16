"""Qualify named routes across operator API, partial execution, bundles and a restart."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from test_workflow_switch_contract import fixture
from workflow_call_smoke import document
from workflow_portability_smoke import IMPORT, PREVIEW, bundle_request
from workflow_schedule_api_smoke import wait_run

INPUT = {"score": 95, "typed": 1.0}
PARTIAL = "/api/workflows/routing/partial-runs"


def publish(base, operator, workflow, expected_revision=None):
    return call(base, "/api/workflows", token=operator, method="POST", status=201, payload={
        "workflow": workflow, "expected_revision": expected_revision,
    })


def verify_events(base, operator, run):
    events = call(base, f"/api/runs/{run}/events", token=operator)
    route, = [event for event in events if event["kind"] == "step.route_selected"]
    assert route["node_id"] == "gate" and route["route"] == "critical"
    assert "branch" not in route
    assert "score" not in route and "output" not in route
    skipped, = [event for event in events if event["kind"] == "step.skipped" and event["node_id"] == "review"]
    assert skipped["decision"] == "gate"


def main():
    with TemporaryDirectory(prefix="reddington-workflow-switch-") as directory, patch.dict(os.environ):
        root = Path(directory)
        authority = root / "auth.json"
        database = root / "run.sqlite"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        binary = test_binary()
        with launch(binary, database) as base:
            operator = signin(base, "operator", tokens["operator"])
            profile = signin(base, "alpha", tokens["alpha"])
            switches = fixture()
            assert publish(base, operator, switches)["revision"] == 1
            parent = document("route-parent", "Pinned Switch", {
                "id": "call", "kind": "call", "workflow_id": "routing", "revision": 1,
            }, 9)
            publish(base, operator, parent)

            requested = {"revision": 1, "target": "review", "input": INPUT, "idempotency_key": "named-scope"}
            call(base, PARTIAL, token=profile, method="POST", payload=requested, status=403)
            accepted = call(base, PARTIAL, token=operator, method="POST", payload=requested, status=202)
            run = accepted["run_id"]
            partial = wait_run(base, operator, run)
            assert partial["partial"]["plan"]["edges"][1] == {
                "from": "gate", "from_route": "review", "to": "review", "to_port": "main",
            }
            assert partial["partial"]["target_state"] == "skipped" and partial["output"] == {}
            gate, = [step for step in partial["steps"] if step["node_id"] == "gate"]
            assert gate["chosen_route"] == "critical" and "chosen_port" not in gate
            assert type(gate["output"]["typed"]) is float
            verify_events(base, operator, run)

            exported = bundle_request(base, "/api/workflows/route-parent/revisions/1/bundle", token=operator)
            payloads = {entry["id"]: json.loads(entry["json"]) for entry in json.loads(exported)["documents"]}
            assert payloads["routing"]["schema_version"] == 9
            assert payloads["routing"]["edges"][1]["from_route"] == "critical"
            preview = json.loads(bundle_request(base, PREVIEW, token=operator, data=exported))
            imported = json.loads(bundle_request(base, IMPORT, token=operator, data=exported,
                                                 confirmation=preview["confirmation"], status=201))
            assert not imported["reused"]
            switches["nodes"][1]["routes"].reverse()
            assert publish(base, operator, switches, 1)["revision"] == 2
        with launch(binary, database, worker_mode="external") as base, launch(binary, database, ("worker",)):
            operator = signin(base, "operator", tokens["operator"])
            for workflow in ("route-parent", preview["root_id"]):
                admitted = call(base, "/api/runs", token=operator, method="POST", status=202,
                                payload={"workflow_id": workflow, "revision": 1, "input": INPUT})
                view = wait_run(base, operator, admitted["run_id"])
                leaves = view["output"]["call"]["outputs"]
                assert leaves["audit"] == INPUT | {"bucket": "audit"}
                assert leaves["join"]["inputs"][0]["state"] == "skipped"
                assert type(leaves["audit"]["typed"]) is float
                nested, = [step["child_run"] for step in view["steps"] if step["node_id"] == "call"]
                verify_events(base, operator, nested)
            replay = call(base, f"/api/runs/{run}/replay", token=operator, method="POST", status=202)["run_id"]
            after = wait_run(base, operator, replay)
            assert after["partial"] == partial["partial"] and after["revision"] == 1 and after["replay_of"] == run
    print(json.dumps({"workflow_switch": "passed", "ir": 9, "pinned_bundle": True, "external_worker": True,
                      "partial_replay_after_restart": True}))


if __name__ == "__main__":
    main()
