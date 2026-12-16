"""Verify authenticated and idempotent restoration of a published revision."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from workflow_draft_api_smoke import save
from workflow_partial_execution_smoke import document


def publish(base, token, workflow, revision=None):
    return call(base, "/api/workflows", token=token, method="POST", status=201,
                payload={"workflow": workflow, "expected_revision": revision})


def exercise(base, tokens):
    operator = signin(base, "operator", tokens["operator"])
    profile = signin(base, "alpha", tokens["alpha"])
    original = document(11)
    active = document(22)
    workflow = original["id"]
    path = f"/api/workflows/{workflow}"
    endpoint = path + "/draft/restore"
    request = {"request_key": "restore-once", "source_revision": 1, "expected_revision": 2,
               "expected_generation": None}

    def restore(token, changes=None, status=200):
        return call(base, endpoint, token=token, method="POST",
                    payload=request | (changes or {}), status=status)

    restore(None, status=401)
    restore(profile, status=403)
    publish(base, operator, original)
    publish(base, operator, active, 1)
    run = call(base, "/api/runs", token=operator, method="POST", status=202,
               payload={"workflow_id": workflow, "input": {"enabled": True}})
    assert run["revision"] == 2
    restore(operator, {"expected_revision": 1}, status=409)
    restore(operator, {"request_key": "../invalid"}, status=400)
    restore(operator, {"source_revision": 3}, status=404)
    restore(operator, {"unexpected": True}, status=422)
    call(base, endpoint, token=operator, method="POST", status=422,
         payload={key: value for key, value in request.items() if key != "expected_generation"})
    restore(operator, {"request_key": "x" * 300_000}, status=413)
    call(base, path + "/draft", token=operator, status=404)

    receipt = restore(operator)
    assert receipt == {"generation": 1, "source_revision": 1, "base_revision": 2}
    assert call(base, path + "/draft", token=operator)["workflow"] == original
    assert call(base, path, token=operator)["workflow"] == active
    assert call(base, f'/api/runs/{run["run_id"]}', token=operator)["revision"] == 2

    save(base, operator, document(33), generation=1, revision=2)
    assert restore(operator) == receipt
    assert call(base, path + "/draft", token=operator)["workflow"] == document(33)
    restore(operator, {"source_revision": 2}, status=409)
    restore(operator, {"request_key": "new-confirmation", "expected_generation": 1}, status=409)

    capability = call(base, "/api/mcp/workflow", token=operator)
    if capability is not None:
        protected = json.loads((Path(__file__).resolve().parent / "fixtures/workflow-mcp-v2.json").read_text())
        publish(base, operator, protected)
        call(base, f'/api/workflows/{protected["id"]}/draft/restore', token=operator, method="POST",
             payload=request | {"expected_revision": 1}, status=403)
    call(base, "/api/session", token=operator, method="DELETE")
    restore(operator, status=401)
    return capability is not None, endpoint, request, receipt


def main():
    with TemporaryDirectory(prefix="reddington-restore-api-") as scratch, patch.dict(os.environ):
        root = Path(scratch)
        authority = root / "auth.json"
        tokens = auth_file(authority)
        os.environ.update(REDDINGTON_AUTH_FILE=str(authority), REDDINGTON_MCP_WORKFLOW="1", TMPDIR=str(root))
        binary = test_binary()
        database = root / "workflow.sqlite"
        with launch(binary, database) as base:
            protected, endpoint, request, receipt = exercise(base, tokens)
        with launch(binary, database) as base:
            operator = signin(base, "operator", tokens["operator"])
            assert call(base, endpoint, token=operator, method="POST", payload=request) == receipt
            draft = call(base, endpoint.removesuffix("/restore"), token=operator)
            assert draft["generation"] == 2 and draft["workflow"] == document(33)
    print(json.dumps({"operator_only": True, "active_publication_preserved": True, "run_revision_preserved": True,
                      "durable_receipt": True, "conflict": True, "protected_fixture_checked": protected}))


if __name__ == "__main__":
    main()
