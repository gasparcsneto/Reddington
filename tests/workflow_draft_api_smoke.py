"""Exercise separate draft editing and authenticated publication on loopback."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from workflow_partial_execution_smoke import document


def draft_path(workflow):
    return f"/api/workflows/{workflow}/draft"


def save(base, token, spec, generation=None, revision=None, status=200, path=None):
    return call(base, path or draft_path(spec["id"]), token=token, method="PUT",
                payload={"workflow": spec, "expected_generation": generation, "base_revision": revision},
                status=status)


def publish(base, token, workflow, generation, revision=None, status=200):
    return call(base, draft_path(workflow) + "/publish", token=token, method="POST", status=status,
                payload={"generation": generation, "expected_revision": revision})


def main():
    with TemporaryDirectory(prefix="reddington-workflow-draft-api-") as scratch, patch.dict(os.environ):
        root = Path(scratch)
        path = root / "authority.json"
        tokens = auth_file(path)
        os.environ["REDDINGTON_AUTH_FILE"] = str(path)
        binary = test_binary()
        db = root / "store.sqlite"
        first = document(11)
        workflow = first["id"]
        draft = draft_path(workflow)
        live = f"/api/workflows/{workflow}"
        with launch(binary, db) as base:
            operator = signin(base, "operator", tokens["operator"])
            alpha = signin(base, "alpha", tokens["alpha"])
            call(base, draft, status=401)
            save(base, alpha, first, status=403)
            publish(base, alpha, workflow, 1, status=403)
            save(base, operator, first, status=400, path=draft_path("another-workflow"))
            save(base, operator, first | {"name": "x" * 300_000}, status=413)
            incomplete = first | {"nodes": [], "edges": []}
            assert save(base, operator, incomplete)["generation"] == 1
            assert call(base, draft, token=operator)["workflow"] == incomplete
            call(base, live, token=operator, status=404)
            call(base, "/api/runs", token=operator, method="POST", status=404,
                 payload={"workflow_id": workflow, "input": {}})
            publish(base, operator, workflow, 1, status=400)
            save(base, operator, first, status=409)
            assert save(base, operator, first, generation=1)["generation"] == 2
            assert publish(base, operator, workflow, 2)["revision"] == 1

            assert save(base, operator, document(12), generation=2, revision=1)["generation"] == 3
            newer = document(13)
            assert call(base, "/api/workflows", token=operator, method="POST", status=201,
                        payload={"workflow": newer, "expected_revision": 1})["revision"] == 2
            publish(base, operator, workflow, 3, revision=1, status=409)
            assert save(base, operator, document(14), generation=3, revision=2)["generation"] == 4
            assert publish(base, operator, workflow, 4, revision=2)["revision"] == 3

            protected = first | {"id": "protected-draft", "schema_version": 2}
            assert save(base, operator, protected)["generation"] == 1
            publish(base, operator, protected["id"], 1, status=400)
            call(base, "/api/workflows/protected-draft", token=operator, status=404)

        with launch(binary, db) as base:
            operator = signin(base, "operator", tokens["operator"])
            assert publish(base, operator, workflow, 2)["revision"] == 1
            assert call(base, live, token=operator)["revision"] == 3
            assert call(base, draft, token=operator)["generation"] == 4
            call(base, "/api/session", token=operator, method="DELETE")
            call(base, draft, token=operator, status=401)
    print(json.dumps({"draft_api": "passed", "authenticated_operator": True,
                      "guarded_publication": True, "preceding_revision_recovery": True}))


if __name__ == "__main__":
    main()
