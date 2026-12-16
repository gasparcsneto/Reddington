"""Qualify bounded, authenticated execution inspection across workflow revisions."""

from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
import test_workflow_conditions_contract as legacy
from test_workflow_switch_contract import fixture
from workflow_call_smoke import document
from workflow_schedule_api_smoke import wait_run


def path(run, node):
    return f"/api/runs/{run}/steps/{node}/inspection"


def inspect(base, operator, run, node, query=""):
    return call(base, path(run, node) + query, token=operator)


def publish(base, operator, workflow, latest=None):
    return call(base, "/api/workflows", token=operator, method="POST", status=201,
                payload={"workflow": workflow, "expected_revision":latest})


def start(base, operator, workflow, data, *, target=None):
    if target is None:
        endpoint = "/api/runs"
        payload = {"workflow_id": workflow, "revision":1, "input":data}
    else:
        endpoint = f"/api/workflows/{workflow}/partial-runs"
        payload = {"target":target, "revision":1, "input":data}
    return call(base, endpoint, token=operator, method="POST", status=202, payload=payload)["run_id"]


def verify_gate(base, operator, run):
    view = inspect(base, operator, run, "gate", "?payload=output")
    assert view["output"] == "produced" and view["revision"] == 1
    assert view["checkpoint"] == {"score":95,"amount":1.0}
    assert type(view["checkpoint"]["amount"]) is float


def main():
    with TemporaryDirectory(prefix="reddington-node-inspection-") as directory, patch.dict(os.environ):
        root = Path(directory)
        database = root/"run.sqlite"
        authority = root/"auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        binary = test_binary()
        with launch(binary, database) as base:
            operator = signin(base, "operator", tokens["operator"])
            profile = signin(base, "alpha", tokens["alpha"])
            spec = fixture()
            publish(base, operator, spec)
            data = {"score":95,"amount":1.0}
            run = start(base, operator, "routing", data)
            wait_run(base, operator, run)
            call(base, path(run,"gate"), status=401)
            call(base, path(run,"gate"), token=profile, status=403)
            for suffix in ("?payload=input", "?payload=output&port=main", "?payload=input&port=main&port=other",
                           "?extra=output"):
                call(base, path(run,"gate")+suffix, token=operator, status=400)
            call(base, path(run,"missing"), token=operator, status=404)
            call(base, path(run,"join")+"?payload=input&port=absent", token=operator, status=404)
            join = inspect(base, operator, run, "join")
            assert "checkpoint" not in join
            assert [(item["port"],item["state"]) for item in join["inputs"]] == [("staff","skipped"),("express","produced")]
            chosen = inspect(base, operator, run, "join", "?payload=input&port=express")
            assert chosen["checkpoint"]["bucket"] == "urgent" and type(chosen["checkpoint"]["amount"]) is float
            skipped = inspect(base, operator, run, "join", "?payload=input&port=staff")
            assert "checkpoint" not in skipped and skipped["inputs"][0]["decision"] == "gate"
            assert inspect(base, operator, run, "urgent")["inputs"][0]["source"] == {
                "kind":"step","node":"gate","from_route":"critical",
            }
            root_input = inspect(base, operator, run, "start", "?payload=input&port=main")
            assert root_input["inputs"][0]["source"] == {"kind":"workflow_input"}
            verify_gate(base, operator, run)

            partial = start(base, operator, "routing", data, target="review")
            wait_run(base, operator, partial)
            assert inspect(base, operator, partial, "urgent")["state"] == "outside_projection"
            assert inspect(base, operator, partial, "review")["state"] == "skipped"
            verify_gate(base, operator, partial)
            spec["nodes"][1]["routes"].reverse()
            assert publish(base, operator, spec, 1)["revision"] == 2
            verify_gate(base, operator, run)

            legacy_document = legacy.fixture() | {"id":"legacy-inspection"}
            publish(base, operator, legacy_document)
            old = start(base, operator, "legacy-inspection", {"value":8})
            wait_run(base, operator, old)
            seen = inspect(base, operator, old, "yes", "?payload=input&port=main")
            assert seen["inputs"][0]["source"] == {"kind":"step","node":"test","from_port":"true"}
            assert seen["checkpoint"] == {"value":8}

            parent = document("parent-inspection", "Pinned inspection", {
                "id":"call","kind":"call","workflow_id":"routing","revision":1,
            }, 9)
            publish(base, operator, parent)
            full = start(base, operator, "parent-inspection", data)
            view = wait_run(base, operator, full)
            assert inspect(base,operator,full,"call","?payload=input&port=main")["checkpoint"] == data
            linked = inspect(base,operator,full,"call","?payload=output")["checkpoint"]
            assert linked["outputs"]["audit"]["bucket"] == "audit"
            child_run = next(step["child_run"] for step in view["steps"] if step["node_id"] == "call")
            verify_gate(base, operator, child_run)

            # Simulate a compacted tombstone and the protected IR tag in a disposable fixture.
            with closing(sqlite3.connect(database)) as fixture_db, fixture_db:
                finished = wait_run(base,operator,run)["finished_ms"]
                fixture_db.execute("UPDATE runs SET expired_ms=? WHERE id=?", (finished,run))
                fixture_db.execute("UPDATE revisions SET ir_version=2 WHERE workflow_id=?",
                                   ("legacy-inspection",))
            call(base, path(run,"gate")+"?payload=output",token=operator,status=410)
            call(base, path(old,"yes")+"?payload=input&port=main",token=operator,status=403)
        with launch(binary,database) as base:
            operator = signin(base,"operator",tokens["operator"])
            verify_gate(base,operator,partial)
            call(base,path(run,"gate"),token=operator,status=410)
    print(json.dumps({"workflow_node_inspection":"passed","one_checkpoint":True,"local_operator_only":True,
                      "pinned_provenance_after_restart":True,"protected_and_expired":True}))


if __name__ == "__main__":
    main()
