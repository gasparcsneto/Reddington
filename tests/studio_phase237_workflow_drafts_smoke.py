"""Exercise draft persistence without publishing a workflow revision."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
import json
import os
from pathlib import Path
import secrets
import subprocess
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import chain, hook, webhook

WORKFLOW = "p237-workflow"
DRAFT = f"/api/workflow-drafts/{WORKFLOW}"


def update(document, name, *, base=1, expected=None):
    return {"document": {**document, "name": name}, "base_revision": base,
            "expected_generation": expected}


def contend(url, session, document, label):
    request = Request(url + DRAFT, json.dumps(update(document, label, expected=1)).encode(),
                      headers={"Content-Type": "application/json", "Authorization": f"Bearer {session}"},
                      method="PUT")
    try:
        response = urlopen(request, timeout=8)
    except HTTPError as error:
        response = error
    with response:
        return response.status


def setup_authority(authority):
    generated = auth_file(authority)
    members = json.loads(authority.read_text())
    for member, role in (("editor", "editor"), ("reader", "viewer")):
        generated[member] = secrets.token_hex(32)
        members.append({"id": member, "role": role, "profile": None,
                        "token_sha256": sha256(generated[member].encode()).hexdigest()})
    authority.write_text(json.dumps(members))
    return generated


def check_publication(base, owner):
    path = "p237-live-revision"
    document = chain(
        path, [{"id": "state", "kind": "set", "fields": {"status": "original"}}],
        schema=32, trigger=webhook(path),
    )
    def register(revision, status=200):
        return call(base, "/api/triggers/sync", token=owner, method="POST", status=status,
                    payload={"workflow_id": path, "publication_revision": revision})

    def fire():
        result = hook(base, path, {"value": 7})
        assert result["status"] == 200, result["status"]
        body = json.loads(result["body"])
        return call(base, f"/api/runs/{body['run_id']}", token=owner)

    call(base, "/api/workflows", token=owner, method="POST", status=201,
         payload={"workflow": document})
    test_draft = {"workflow_id": path, "node_id": "start"}
    paused_test = call(base, "/api/triggers/tests", token=owner, method="POST", payload=test_draft)
    assert paused_test["enabled"] is False, paused_test
    assert hook(base, path, {})["status"] == 409
    result = register(1)["triggers"]
    assert len(result) == 1 and result[0]["publication_revision"] == 1 and result[0]["enabled"], result
    unchanged = call(base, "/api/triggers/tests", token=owner, method="POST", payload=test_draft)
    assert unchanged["id"] == result[0]["id"] and unchanged["enabled"] is True, unchanged
    original = fire()
    assert original["revision"] == 1, original
    document["nodes"][1]["fields"]["status"] = "edited"
    call(base, "/api/workflows", token=owner, method="POST", status=201,
         payload={"workflow": document, "expected_revision": 1})
    assert fire()["revision"] == 1
    register(1, status=409)
    assert register(2)["triggers"][0]["publication_revision"] == 2
    assert fire()["revision"] == 2
    call(base, f"/api/triggers/publications/{path}", token=owner, method="DELETE", status=409,
         payload={"publication_revision": 1})
    call(base, f"/api/triggers/publications/{path}", token=owner, method="DELETE", status=204,
         payload={"publication_revision": 2})
    paused = hook(base, path, {"value": 7})
    assert paused["status"] == 409, paused["status"]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder, patch.dict(os.environ):
        root = Path(folder)
        authority = root / "members.json"
        accounts = setup_authority(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        database = root / "drafts.sqlite"
        binary = test_binary()
        original = chain(WORKFLOW, [{"id": "kept", "kind": "set", "fields": {"marker": "published"}}], schema=32)
        for index, node in enumerate(original["nodes"]):
            node["position"] = {"x": 100 + 320 * index, "y": 180}
        with launch(binary, database) as base:
            owner = signin(base, "operator", accounts["operator"])
            editor = signin(base, "editor", accounts["editor"])
            viewer = signin(base, "reader", accounts["reader"])
            call(base, "/api/workflows", token=owner, method="POST", status=201, payload={"workflow": original})
            call(base, "/api/workspaces", token=owner, method="POST", status=201,
                 payload={"id": "different", "name": "Different"})
            call(base, DRAFT, method="PUT", payload=update(original, "Denied"), status=401)
            call(base, DRAFT, token=viewer, method="PUT", payload=update(original, "Denied"), status=403)
            call(base, "/api/workflow-drafts", token=viewer, status=403)
            call(base, DRAFT + "?workspace_id=different", token=owner, method="PUT",
                 payload=update(original, "Wrong workspace"), status=404)
            protected = {**original, "fields": {"password": "synthetic"}}
            call(base, DRAFT, token=owner, method="PUT", payload=update(protected, "Protected"), status=400)
            working = {**original, "edges": []}
            first = call(base, DRAFT, token=owner, method="PUT", payload=update(working, "Working"))
            assert first["generation"] == 1
            again = call(base, DRAFT, token=owner, method="PUT", payload=update(working, "Working"))
            assert again == first
            call(base, DRAFT, token=editor, status=404)
            second = call(base, DRAFT, token=editor, method="PUT", payload=update(original, "Personal draft"))
            assert second["generation"] == 1
            with ThreadPoolExecutor(max_workers=2) as pool:
                outcomes = list(pool.map(lambda name: contend(base, owner, working, name), ("A", "B")))
            assert sorted(outcomes) == [200, 409], outcomes
            saved = call(base, f"/api/workflows/{WORKFLOW}", token=owner)
            assert saved["revision"] == 1 and saved["workflow"]["name"] == original["name"]
        with launch(binary, database) as base:
            owner = signin(base, "operator", accounts["operator"])
            editor = signin(base, "editor", accounts["editor"])
            personal = call(base, DRAFT, token=editor)
            assert personal["document"]["name"] == "Personal draft"
            call(base, DRAFT, token=editor, method="DELETE", payload={"expected_generation": 1}, status=204)
            restored = call(base, DRAFT, token=owner)
            name = restored["document"]["name"]
            assert restored["generation"] == 2 and restored["document"]["edges"] == [] and name in ("A", "B")
            assert restored["current_revision"] == 1 and restored["saved_document"]["name"] == original["name"]
            call(base, "/api/workflows", token=owner, method="POST", status=201,
                 payload={"workflow": {**original, "name": "Current saved revision"}, "expected_revision": 1})
            stale = call(base, DRAFT, token=owner)
            assert stale["base_revision"] == 1 and stale["current_revision"] == 2 and stale["saved_document"] is None
            call(base, DRAFT, token=owner, method="PUT", status=409,
                 payload=update(original, "Cannot overwrite newer baseline", expected=2))
            listed = call(base, "/api/workflow-drafts", token=owner)
            assert len(listed) == 1 and listed[0]["generation"] == 2
            call(base, DRAFT, token=owner, method="DELETE", payload={"expected_generation": 1}, status=409)
            call(base, DRAFT, token=owner, method="DELETE", payload={"expected_generation": 2}, status=204)
            if args.browser:
                script = Path(__file__).parent / "e2e" / "phase237_workflow_drafts.cjs"
                environment = {**os.environ, "REDDINGTON_PHASE237": json.dumps(
                    {"base": base, "auth": accounts["operator"], "workflow": WORKFLOW})}
                subprocess.run(["node", str(script)], check=True, timeout=100, env=environment)
        with launch(binary, root / "publication.sqlite") as base:
            owner = signin(base, "operator", accounts["operator"])
            check_publication(base, owner)
    print(json.dumps({"studio_phase237_workflow_drafts": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
