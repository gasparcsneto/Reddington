"""Verify authenticated, bounded draft summaries against the real SQLite store."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from workflow_draft_api_smoke import publish, save
from workflow_partial_execution_smoke import document

CATALOG = "/api/workflow-drafts"
MARKER = "synthetic-catalog-node-content"


def make_draft(base, operator, workflow, name=None):
    graph = document(7)
    graph.update(id=workflow, name=name or workflow)
    graph["nodes"][-1]["fields"] = {"sample": MARKER}
    save(base, operator, graph)
    return graph


def main():
    with TemporaryDirectory(prefix="reddington-draft-catalog-") as scratch, patch.dict(os.environ):
        root = Path(scratch)
        authority = root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        with launch(test_binary(), root / "drafts.sqlite") as base:
            operator = signin(base, "operator", tokens["operator"])
            profile = signin(base, "alpha", tokens["alpha"])
            call(base, CATALOG, status=401)
            call(base, CATALOG, token=profile, status=403)
            assert call(base, CATALOG, token=operator) == {"items": [], "next_after": None}

            make_draft(base, operator, "a")
            upper = make_draft(base, operator, "B", "ç" * 125)
            make_draft(base, operator, "z")
            published_only = document(3) | {"id": "published-only"}
            call(base, "/api/workflows", token=operator, method="POST",
                 payload={"workflow": published_only}, status=201)
            first = call(base, CATALOG + "?limit=2", token=operator)
            assert [item["workflow_id"] for item in first["items"]] == ["B", "a"]
            assert first["next_after"] == "a"
            upper_summary = first["items"][0]
            assert upper_summary == {"workflow_id": "B", "name": "ç" * 120, "generation": 1,
                                     "base_revision": None, "published_revision": None,
                                     "generation_publication": None}
            assert MARKER not in json.dumps(first)
            make_draft(base, operator, "A")
            make_draft(base, operator, "m")
            rest = call(base, CATALOG + "?after=a&limit=2", token=operator)
            assert [item["workflow_id"] for item in rest["items"]] == ["m", "z"]
            assert rest["next_after"] is None

            upper["name"] = "Revised"
            assert save(base, operator, upper, generation=1)["generation"] == 2
            assert publish(base, operator, "B", 2)["revision"] == 1
            call(base, "/api/workflows", token=operator, method="POST",
                 payload={"workflow": upper, "expected_revision": 1}, status=201)
            page = call(base, CATALOG + "?after=A&limit=1", token=operator)
            assert page["items"] == [{"workflow_id": "B", "name": "Revised", "generation": 2,
                                     "base_revision": None, "published_revision": 2,
                                     "generation_publication": 1}]
            assert page["next_after"] == "B"

            for query in ("after=", "after=a&after=z", "extra=1", "limit=51", "limit=0", "after=.."):
                call(base, CATALOG + "?" + query, token=operator, status=400)
            access = call(base, "/api/workflows", token=operator)
            assert {entry["id"] for entry in access} == {"published-only", "B"}
    print(json.dumps({"authenticated_operator": True, "stable_cursor": True,
                      "published_catalog_isolated": True, "metadata_only": True}))


if __name__ == "__main__":
    main()
