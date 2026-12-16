"""Verify pinned, authenticated revision comparisons through the operator API."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from workflow_draft_api_smoke import save
from workflow_partial_execution_smoke import document


def main():
    with TemporaryDirectory(prefix="reddington-compare-api-") as scratch, patch.dict(os.environ):
        root = Path(scratch)
        authority = root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        with launch(test_binary(), root / "workflow.sqlite") as base:
            operator = signin(base, "operator", tokens["operator"])
            profile = signin(base, "alpha", tokens["alpha"])
            original = document(7)
            workflow = original["id"]
            path = f"/api/workflows/{workflow}/draft/1/comparison/1"
            call(base, path, status=401)
            call(base, path, token=profile, status=403)
            call(base, path, token=operator, status=404)

            call(base, "/api/workflows", token=operator, method="POST",
                 payload={"workflow": original}, status=201)
            draft = document(12) | {"name": "Edited draft"}
            draft["nodes"][-1]["fields"]["sample"] = "synthetic private payload"
            save(base, operator, draft, revision=1)
            first = call(base, path + "?limit=2", token=operator)
            after = first["next_after"]
            assert first["generation"] == 1 and first["revision"] == 1 and after == 2
            assert first["items"][0] == {"kind": "workflow_field", "field": "name"}

            call(base, "/api/workflows", token=operator, method="POST",
                 payload={"workflow": document(15), "expected_revision": 1}, status=201)
            second = call(base, path + f"?after={after}&limit=2", token=operator)
            assert second["revision"] == 1 and second["next_after"] is None
            assert (first["items"] + second["items"]) == [
                {"kind": "workflow_field", "field": "name"},
                {"kind": "node_changed", "node": "descendant", "fields": ["fields"]},
                {"kind": "node_changed", "node": "selected", "fields": ["fields"]},
            ]
            assert "synthetic private payload" not in json.dumps(second)

            for query in ("after=", "after=1&after=2", "limit=0", "limit=51", "revision=2"):
                call(base, path + "?" + query, token=operator, status=400)
            call(base, path.rsplit("/", 1)[0] + "/90", token=operator, status=404)
            save(base, operator, draft, generation=1, revision=2)
            call(base, path + "?after=2", token=operator, status=409)
            call(base, "/api/session", token=operator, method="DELETE")
            call(base, path, token=operator, status=401)
    print(json.dumps({"operator_only": True, "pinned_revision": True, "stale_generation": 409,
                      "payload_metadata_only": True, "bounded_pages": True}))


if __name__ == "__main__":
    main()
