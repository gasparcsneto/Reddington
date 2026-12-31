"""Reuse compatible scalar branch decisions without reopening another route."""

import argparse
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import chain
from studio_phase175_wait_resume_smoke import ended, save, start
from studio_phase238_partial_run_smoke import post


WORKFLOW = "partial-routed"


def edge(source, port, target):
    return {"from": source, "from_port": port, "to": target, "to_port": "main"}


def fixture():
    document = chain(WORKFLOW, [
        {"id": "gate", "kind": "condition", "predicate": {"op": "exists", "path": ["trigger", "type"]}},
        {"id": "choice", "kind": "switch", "switch": {"rules": [
            {"branch": "rush", "path": ["trigger", "type"], "op": "equals", "value": "manual"},
        ]}},
        {"id": "target", "kind": "set", "fields": {"selected": "rush"}},
        {"id": "fallback", "kind": "set", "fields": {"selected": "default"}},
        {"id": "other", "kind": "set", "fields": {"selected": "missing"}},
    ], schema=32)
    document["edges"] = [edge("start", "main", "gate"), edge("gate", "true", "choice"),
                         edge("choice", "rush", "target"), edge("choice", "default", "fallback"),
                         edge("gate", "false", "other")]
    for index, node in enumerate(document["nodes"]):
        node["position"] = {"x": 70 + index % 4 * 220, "y": 150 + index // 4 * 160}
    return document


def steps(base, run, owner):
    result = ended(base, run, owner)
    assert result["state"] == "succeeded", result
    return {item["node_id"]: item for item in result["steps"]}


def qualification(base, owner):
    document = fixture()
    save(base, document, owner)
    source = start(base, WORKFLOW, {"order": 42}, owner)
    original = steps(base, source, owner)
    assert original["gate"]["chosen_port"] == "true" and original["choice"]["chosen_port"] == "rush"
    assert original["fallback"]["attempt"] == original["other"]["attempt"] == 0

    plan = post(base, owner, source, "preview")
    assert plan == {"target": "target", "reusable": ["start", "gate", "choice"], "blocked": [], "recompute": []}, plan
    for wrong in ("fallback", "other"):
        plan = post(base, owner, source, "preview", target=wrong)
        assert plan["blocked"] == [wrong], plan
        post(base, owner, source, "run", target=wrong, idempotency_key=f"wrong-{wrong}", result=409)

    document["nodes"][4]["fields"]["other_change"] = True
    save(base, document, owner, expected_revision=1)
    admitted = post(base, owner, source, "run", revision=2, idempotency_key="selected-route", result=202)
    routed = steps(base, admitted["run_id"], owner)
    for node, port in (("gate", "true"), ("choice", "rush")):
        assert routed[node]["restored"] and routed[node]["attempt"] == 0 and routed[node]["chosen_port"] == port, routed[node]
    assert routed["target"]["attempt"] == 1 and routed["target"]["output"]["selected"] == "rush", routed
    assert routed["fallback"]["attempt"] == routed["other"]["attempt"] == 0, routed

    document["nodes"][2]["switch"]["rules"][0]["value"] = "webhook"
    save(base, document, owner, expected_revision=2)
    revised = post(base, owner, source, "preview", revision=3, target="fallback")
    assert revised == {"target": "fallback", "reusable": ["start", "gate"], "blocked": [], "recompute": ["choice"]}, revised
    admitted = post(base, owner, source, "run", revision=3, target="fallback", idempotency_key="changed-choice", result=202)
    routed = steps(base, admitted["run_id"], owner)
    assert routed["choice"]["attempt"] == 1 and routed["choice"]["chosen_port"] == "default", routed
    assert routed["fallback"]["output"]["selected"] == "default" and routed["target"]["attempt"] == 0, routed


def web(base, owner, credential):
    save(base, fixture(), owner)
    session = call(base, "/api/chat/sessions", token=owner, method="POST", status=201,
                   payload={"title": "Routed workflow", "mode": "workflow", "workflow_id": WORKFLOW})
    session = session.get("session", session)
    response = call(base, f"/api/chat/sessions/{session['id']}/messages", token=owner, method="POST",
                    payload={"content": "Check the manual workflow route."})
    subprocess.run(["node", str(Path(__file__).parent / "e2e" / "phase238_partial_run.cjs")],
                   timeout=105, check=True, env={**os.environ, "REDDINGTON_PHASE238": json.dumps({
                       "base": base, "auth": credential, "thread": session["id"], "assistant": response["assistant"]["id"],
                       "routed": True, "reuse": "start, gate, choice", "restored": "choice",
                   })})


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    options = parser.parse_args()
    with TemporaryDirectory() as folder, patch.dict(os.environ):
        root = Path(folder)
        authority = root / "authority.json"
        operator = auth_file(authority)["operator"]
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        with launch(test_binary(), root / "runs.sqlite") as base:
            owner = signin(base, "operator", operator)
            if options.browser:
                web(base, owner, operator)
            else:
                qualification(base, owner)
    print(json.dumps({"studio_phase242_routed_partial_runs": "passed", "browser": options.browser}))


if __name__ == "__main__":
    main()
