"""Check authenticated v2 dispatch over HTTP when the local sandbox is available."""

import argparse
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from time import monotonic, sleep
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary


def submit(base, operator, document_id):
    return call(base, "/api/runs", token=operator, method="POST",
                payload={"workflow_id": document_id}, status=202)["run_id"]


def proposal_route(base, operator, run):
    path = f"/api/runs/{run}/steps/preview/mcp-approval"
    deadline = monotonic() + 4
    while monotonic() < deadline:
        view = call(base, f"/api/runs/{run}", token=operator)
        if any(step["state"] == "awaiting_approval" for step in view["steps"]):
            return path
        sleep(.02)
    raise AssertionError("worker did not reach the MCP approval checkpoint")


def approve(base, operator, route, status=201, digest=None):
    proposal = call(base, route, token=operator)
    return call(base, route, token=operator, method="POST", status=status, payload={
        "proposal_sha256": digest or proposal["proposal_sha256"],
        "expected_generation": proposal["generation"],
    })


def dispatch(base, operator, route, generation, status=200):
    return call(base, route.replace("mcp-approval", "mcp-dispatch"), token=operator,
                method="POST", payload={"generation": generation}, status=status)


def active_suite(base, tokens, operator, document):
    profile = signin(base, "alpha", tokens["alpha"])
    call(base, "/api/mcp/workflow", token=profile, status=403)
    call(base, "/api/workflows", token=operator, method="POST", status=201,
         payload={"workflow": document})
    run = submit(base, operator, document["id"])
    route = proposal_route(base, operator, run)
    call(base, route, status=401)
    call(base, route, token=profile, status=403)
    dispatch(base, profile, route, 0, status=403)
    dispatch(base, operator, route, 0, status=409)
    approve(base, operator, route, status=409, digest="0" * 64)
    first = approve(base, operator, route)["generation"]

    call(base, "/api/session", token=operator, method="DELETE")
    dispatch(base, operator, route, first, status=401)
    operator = signin(base, "operator", tokens["operator"])
    dispatch(base, operator, route, first, status=403)
    second = approve(base, operator, route)["generation"]
    assert second == first + 1
    dispatch(base, operator, route, first, status=409)
    dispatch(base, operator, route, second)
    dispatch(base, operator, route, second, status=409)
    result = call(base, f"/api/runs/{run}", token=operator)
    assert result["state"] == "succeeded"
    assert result["output"]["preview"] == {"preview": "áβ💡", "truncated": True}
    events = call(base, f"/api/runs/{run}/events", token=operator)
    reserved = [event for event in events if event["kind"] == "step.mcp_reserved"]
    assert len(reserved) == 1 and reserved[0]["approval_generation"] == second
    assert reserved[0]["operator"] == "operator"
    assert document["nodes"][1]["mcp"]["arguments"]["text"] not in json.dumps(events, ensure_ascii=False)
    assert "login_scope" not in json.dumps(events)

    replay = call(base, f"/api/runs/{run}/replay", token=operator,
                  method="POST", payload={}, status=202)["run_id"]
    route = proposal_route(base, operator, replay)
    gen = approve(base, operator, route)["generation"]
    call(base, f"/api/runs/{replay}/cancel", token=operator, method="POST", payload={})
    dispatch(base, operator, route, gen, status=409)
    assert not any(event["kind"] == "step.mcp_reserved"
                   for event in call(base, f"/api/runs/{replay}/events", token=operator))

    # Several runs at once take the same supervised way as one: the operator's sign-in replays.
    many = call(base, "/api/runs/replay", token=operator, method="POST", payload={"run_ids": [replay, 987654]})
    assert [item["run_id"] for item in many["replayed"]] == [replay], many
    assert [(item["run_id"], item["error"]) for item in many["refused"]] == [(987654, "not_found")], many
    again = many["replayed"][0]["new_run_id"]
    proposal_route(base, operator, again)  # it stops at the same approval checkpoint
    call(base, f"/api/runs/{again}/cancel", token=operator, method="POST", payload={})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--require-sandbox", action="store_true", help="Require successful Bubblewrap dispatch")
    opts = parser.parse_args()
    document = json.loads((Path(__file__).with_name("fixtures") / "workflow-mcp-v2.json").read_text())
    binary = test_binary()
    with TemporaryDirectory(prefix="reddington-workflow-mcp-") as tmp, patch.dict(os.environ):
        root = Path(tmp)
        auth = root / "auth.json"
        tokens = auth_file(auth)
        # The standalone bridge is configurable. A v2 workflow must ignore its mutable source.
        unrelated = root / "integrations"
        unrelated.mkdir()
        (unrelated / "mcp_pure.py").write_text("raise RuntimeError('unreviewed bridge')\n")
        os.environ.update(REDDINGTON_AUTH_FILE=str(auth), REDDINGTON_MCP_PREVIEW_ROOT=str(root))
        os.environ["REDDINGTON_MCP_WORKFLOW"] = "1"
        database = root / "db.sqlite"
        with launch(binary, database) as base:
            operator = signin(base, "operator", tokens["operator"])
            configuration = call(base, "/api/mcp/workflow", token=operator)
            if configuration is None:
                call(base, "/api/workflows", token=operator, method="POST", status=403,
                     payload={"workflow": document})
                dispatch(base, operator, "/api/runs/1/steps/preview/mcp-approval", 0, status=403)
                assert not opts.require_sandbox, "Bubblewrap isolation did not become available"
            else:
                assert configuration["fixture_sha256"] == document["nodes"][1]["mcp"]["fixture_sha256"]
                active_suite(base, tokens, operator, document)

        os.environ["REDDINGTON_MCP_WORKFLOW"] = "0"
        with launch(binary, database) as base:
            operator = signin(base, "operator", tokens["operator"])
            assert call(base, "/api/mcp/workflow", token=operator) is None
            dispatch(base, operator, "/api/runs/1/steps/preview/mcp-approval", 1, status=403)
            if configuration:
                call(base, "/api/runs", token=operator, method="POST",
                     payload={"workflow_id": document["id"]}, status=403)

    outcome = "real Bubblewrap preview and authenticated workflow" if configuration else "sandbox unavailable, dispatch denied"
    print("MCP workflow smoke passed — " + outcome + ".")


if __name__ == "__main__":
    main()
