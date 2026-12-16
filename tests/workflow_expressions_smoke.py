"""Verify IR v8 preview and durable workflow output through authenticated HTTP."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from workflow_schedule_api_smoke import wait_run

PREVIEW = "/api/workflow-expressions/preview"


def literal(value):
    return {"op": "literal", "value": value}


def field(*segments):
    return {"op": "input", "path": [
        {"key": segment} if isinstance(segment, str) else {"index": segment}
        for segment in segments
    ]}


def workflow(assignments):
    return {
        "schema_version": 8, "id": "calculation", "name": "Transform fixture",
        "nodes": [{"id": "start", "kind": "manual"},
                  {"id": "calculate", "kind": "transform", "assignments": assignments}],
        "edges": [{"from": "start", "from_port": "main", "to": "calculate", "to_port": "main"}],
    }


def main():
    with TemporaryDirectory(prefix="reddington-workflow-expressions-") as directory, patch.dict(os.environ):
        root = Path(directory)
        database, authority = root / "workflow.sqlite", root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        definitions = {
            "subtotal": literal(100),
            "total": {"op": "add", "left": field("subtotal"), "right": literal(3)},
            "typed": field("items", 0, "price"),
            "copy": field("large"),
            "fallback": {"op": "default", "value": field("missing"), "fallback": literal(None)},
        }
        inputs = {"subtotal": 2, "items": [{"price": 1.0}], "large": 9007199254740993}
        preview = {"assignments": definitions, "input": inputs}
        binary = test_binary()
        with launch(binary, database) as base:
            operator = signin(base, "operator", tokens["operator"])
            profile = signin(base, "alpha", tokens["alpha"])
            call(base, PREVIEW, method="POST", payload=preview, status=401)
            call(base, PREVIEW, method="POST", token=profile, payload=preview, status=403)
            result = call(base, PREVIEW, method="POST", token=operator, payload=preview)["output"]
            assert result == inputs | {"subtotal": 100, "total": 5, "typed": 1.0,
                                       "copy": 9007199254740993, "fallback": None}
            assert type(result["typed"]) is float
            invalid = {"assignments": {"oops": field("missing")}, "input": {"note": "private fixture"}}
            failed = call(base, PREVIEW, method="POST", token=operator, payload=invalid, status=422)
            assert failed["error"] == "expression_missing"
            assert "private fixture" not in json.dumps(failed)
            assert call(base, "/api/workflows", token=operator) == []
            published = call(base, "/api/workflows", method="POST", token=operator, status=201,
                             payload={"workflow": workflow(definitions)})
            assert published["revision"] == 1
            queued = call(base, "/api/runs", method="POST", token=operator, status=202,
                          payload={"workflow_id": "calculation", "revision": 1, "input": inputs})
            original = queued["run_id"]
            visible = wait_run(base, operator, original)
            assert visible["state"] == "succeeded" and visible["output"]["calculate"] == result
            assert type(visible["output"]["calculate"]["typed"]) is float
            call(base, "/api/workflows", method="POST", token=operator, status=201,
                 payload={"workflow": workflow({"total": literal(999)}), "expected_revision": 1})
        with launch(binary, database) as base:
            operator = signin(base, "operator", tokens["operator"])
            replay = call(base, f"/api/runs/{original}/replay", method="POST", token=operator, status=202)["run_id"]
            replayed = wait_run(base, operator, replay)
            assert replayed["revision"] == 1 and replayed["replay_of"] == original
            assert replayed["output"]["calculate"] == result
    print(json.dumps({"workflow_expressions": "passed", "ir_version": 8, "actual_preview_equals_checkpoint": True,
                      "typed_float": True, "operator_only": True, "pinned_replay_after_restart": True}))


if __name__ == "__main__":
    main()
