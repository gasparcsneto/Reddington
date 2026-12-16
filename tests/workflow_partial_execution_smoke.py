"""Local authorization, idempotency, replay and isolation for partial workflow runs."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from effects_smoke import sink
from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from workflow_schedule_api_smoke import wait_run

PARTIAL = "/api/workflows/partial-fixture/partial-runs"


def document(result):
    return {"schema_version":5, "id":"partial-fixture", "name":"Partial fixture", "nodes":[
        {"id":"start","kind":"manual"},
        {"id":"gate","kind":"condition","predicate":{"op":"exists","path":["enabled"]}},
        {"id":"selected","kind":"set","fields":{"value":result}},
        {"id":"other","kind":"set","fields":{"value":"outside"}},
        {"id":"descendant","kind":"set","fields":{"value":"descendant"}},
    ], "edges":[
        {"from":"start","from_port":"main","to":"gate","to_port":"main"},
        {"from":"gate","from_port":"true","to":"selected","to_port":"main"},
        {"from":"gate","from_port":"false","to":"other","to_port":"main"},
        {"from":"selected","from_port":"main","to":"descendant","to_port":"main"},
    ]}


def main():
    with TemporaryDirectory(prefix="reddington-workflow-partial-") as directory, patch.dict(os.environ):
        root = Path(directory)
        db, authority, configuration = root / "run.sqlite", root / "auth.json", root / "effect-policy.json"
        tokens = auth_file(authority)
        socket = root / "effect.sock"
        configuration.write_text(json.dumps({"socket": str(socket), "replay_safe": True, "grants": [
            {"profile": "alpha", "workflow": "partial-fixture", "revision": 1,
             "tool": "local.reservation", "compensate": False},
        ]}))
        os.environ.update(REDDINGTON_AUTH_FILE=str(authority), REDDINGTON_EFFECTS_POLICY=str(configuration))
        binary = test_binary()
        requested = {"target": "selected", "revision": 1, "input": {"enabled": True, "typed": 1.0},
                     "idempotency_key": "shared"}
        with sink(socket) as peer, launch(binary, db) as base:
            operator = signin(base, "operator", tokens["operator"])
            profile = signin(base, "alpha", tokens["alpha"])
            call(base, "/api/workflows", token=operator, method="POST", status=201, payload={"workflow": document(314)})
            call(base, PARTIAL, method="POST", payload=requested, status=401)
            call(base, PARTIAL, token=profile, method="POST", payload=requested, status=403)
            call(base, PARTIAL, token=operator, method="POST", payload=requested | {"target": "absent"}, status=400)
            admitted = call(base, PARTIAL, token=operator, method="POST", payload=requested, status=202)
            original = admitted["run_id"]
            assert call(base, PARTIAL, token=operator, method="POST", payload=requested) == admitted | {"reused": True}
            call(base, PARTIAL, token=operator, method="POST", payload=requested | {"target": "other"}, status=409)
            common = {"workflow_id": "partial-fixture", "revision": 1, "input": requested["input"]}
            call(base, "/api/runs", token=operator, method="POST", payload=common | {"idempotency_key": "shared"}, status=409)
            result = wait_run(base, operator, original)
            assert result["partial"]["plan"]["nodes"] == ["gate", "selected", "start"]
            assert result["partial"]["target_state"] == "succeeded"
            assert result["output"] == {"selected": requested["input"] | {"value": 314}}
            assert type(result["output"]["selected"]["typed"]) is float
            summary = call(base, "/api/workflows/partial-fixture/runs", token=operator)
            assert [item["partial_target"] for item in summary if item["id"] == original] == ["selected"]
            skipped = call(base, PARTIAL, token=operator, method="POST", status=202,
                           payload={"revision": 1, "target": "selected", "input": {}})["run_id"]
            detail = wait_run(base, operator, skipped)
            assert (detail["state"], detail["partial"]["target_state"], detail["output"]) == ("succeeded", "skipped", {})
            whole = call(base, "/api/runs", token=operator, method="POST", payload=common, status=202)["run_id"]
            full = wait_run(base, operator, whole)
            assert "partial" not in full and full["output"]["descendant"]["value"] == "descendant"
            turn = call(base, "/api/agents/alpha/partial/turns", token=profile, method="POST",
                        payload={"request_key": "partial", "input": "Controlled scope check"})["id"]
            effect = {"run_id": original, "turn_id": turn, "request_key": "reservation", "reservation": "slot"}
            call(base, "/api/effects", token=operator, method="POST", payload=effect, status=403)
            accepted = call(base, "/api/effects", token=operator, method="POST", payload=effect | {"run_id": whole})
            assert accepted["state"] == "awaiting_approval" and not peer.received
            call(base, "/api/workflows", token=operator, method="POST", status=201,
                 payload={"workflow": document(999), "expected_revision": 1})
        with launch(binary, db) as base:
            operator = signin(base, "operator", tokens["operator"])
            replay = call(base, f"/api/runs/{original}/replay", token=operator, method="POST", status=202)["run_id"]
            repeated = wait_run(base, operator, replay)
            assert repeated["revision"] == 1 and repeated["replay_of"] == original
            assert repeated["partial"] == result["partial"] and repeated["output"] == result["output"]
    print(json.dumps({"workflow_partial_execution": "passed", "scope_idempotent": True,
                      "effect_isolation": True, "pinned_replay_after_restart": True}))


if __name__ == "__main__":
    main()
