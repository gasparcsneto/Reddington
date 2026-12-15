"""Qualify authenticated preview, explicit confirmation, and durable bundle import."""

from hashlib import sha256
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from workflow_call_smoke import INPUT, child, parent
from workflow_schedule_api_smoke import wait_run

EXPORT = "/api/workflows/parent/revisions/1/bundle"
PREVIEW = "/api/workflow-bundles/adopt/preview"
IMPORT = "/api/workflow-bundles/adopt/import"


def bundle_request(base, path, *, token=None, data=None, confirmation=None, status=200):
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    if confirmation:
        headers["If-Match"] = f'"{confirmation}"'
    try:
        response = urlopen(Request(base + path, headers=headers, data=data), timeout=6)
    except HTTPError as error:
        response = error
    with response:
        assert response.status == status, (path, response.status, status)
        assert response.headers["Cache-Control"] == "no-store"
        return response.read()


def main():
    with TemporaryDirectory(prefix="reddington-workflow-portability-") as directory, patch.dict(os.environ):
        root = Path(directory)
        database, authority = root / "workflow.sqlite", root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        binary = test_binary()
        with launch(binary, database) as base:
            operator = signin(base, "operator", tokens["operator"])
            profile = signin(base, "alpha", tokens["alpha"])
            for document in (child(314), parent(1)):
                call(base, "/api/workflows", token=operator, method="POST", status=201,
                     payload={"workflow": document})
            bundle_request(base, EXPORT, status=401)
            bundle_request(base, EXPORT, token=profile, status=403)
            contents = bundle_request(base, EXPORT, token=operator)
            source = json.loads(contents)
            assert source["root"] == {"id": "parent", "revision": 1}
            assert [entry["id"] for entry in source["documents"]] == ["child", "parent"]
            assert all(sha256(entry["json"].encode()).hexdigest() == entry["sha256"]
                       for entry in source["documents"])
            bundle_request(base, PREVIEW, token=profile, data=contents, status=403)
            bundle_request(base, IMPORT, token=profile, data=contents, status=403)
            bundle_request(base, PREVIEW, token=operator, data=contents + b" " * (280 * 1024))
            bundle_request(base, PREVIEW, token=operator, data=b" " * (2 * 1024 * 1024 + 1), status=413)
            plan = json.loads(bundle_request(base, PREVIEW, token=operator, data=contents))
            assert plan["root_id"] == "adopt-02" and plan["sha256"] == sha256(contents).hexdigest()
            call(base, "/api/workflows/adopt-02", token=operator, status=404)
            bundle_request(base, IMPORT, token=operator, data=contents, status=400)
            for endpoint, payload in [(IMPORT, contents + b"\n"), (IMPORT.replace("adopt", "other"), contents)]:
                bundle_request(base, endpoint, token=operator, data=payload,
                               confirmation=plan["confirmation"], status=409)
            first = json.loads(bundle_request(base, IMPORT, token=operator, data=contents,
                                              confirmation=plan["confirmation"], status=201))
            assert first == {"plan": plan, "reused": False}
        with launch(binary, database) as base:
            operator = signin(base, "operator", tokens["operator"])
            receipt = json.loads(bundle_request(base, IMPORT, token=operator, data=contents,
                                                confirmation=plan["confirmation"], status=200))
            assert receipt == {"plan": plan, "reused": True}
            replaced = call(base, "/api/workflows", token=operator, method="POST", status=201,
                            payload={"workflow": child(999), "expected_revision": 1})
            assert replaced["revision"] == 2
            with launch(binary, database, ("worker",)):
                run_id = call(base, "/api/runs", token=operator, method="POST", status=202,
                              payload={"workflow_id": plan["root_id"], "revision": 1, "input": INPUT})["run_id"]
                view = wait_run(base, operator, run_id)
                result = view["output"]["call"]["outputs"]["leaf"]
                assert view["state"] == "succeeded" and view["revision"] == 1
                assert result == INPUT | {"value": 314} and type(result["typed"]) is float
    print(json.dumps({"workflow_portability": "passed", "typed_roundtrip": True,
                      "operator_only": True, "durable_import_reused": True, "child_value": 314}))


if __name__ == "__main__":
    main()
