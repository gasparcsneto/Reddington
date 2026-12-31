"""Check saved scalar join inputs against a running Studio and Chromium."""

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
from studio_phase175_wait_resume_smoke import save, start
from studio_phase238_partial_run_smoke import post
from studio_phase242_routed_partial_runs_smoke import steps


ROUTED = "partial-join-routed"
FIRST = "partial-join-first"


def edge(source, target, input_port="main", output_port="main"):
    return {"from": source, "from_port": output_port, "to": target, "to_port": input_port}


def fixture(workflow, *, routed):
    document = chain(workflow, [
        {"id": "left", "kind": "set", "fields": {"side": "left"}},
        {"id": "right", "kind": "set", "fields": {"side": "right"}},
        {"id": "joined", "kind": "join", "inputs": ["right", "left"], "join_first_produced": not routed},
        {"id": "target", "kind": "set", "fields": {"checked": True}},
    ], schema=32)
    document["edges"] = [
        edge("left", "joined", "left"), edge("right", "joined", "right"), edge("joined", "target"),
    ]
    if routed:
        document["nodes"].append({
            "id": "gate", "kind": "condition", "predicate": {"op": "exists", "path": ["trigger", "type"]},
        })
        document["edges"] += [
            edge("start", "gate"), edge("gate", "left", output_port="true"),
            edge("gate", "right", output_port="false"),
        ]
    else:
        document["edges"] += [edge("start", "left"), edge("start", "right")]
    for index, node in enumerate(document["nodes"]):
        node["position"] = {"x": 80 + index % 4 * 220, "y": 120 + index // 4 * 180}
    return document


def qualified_route(base, owner):
    document = fixture(ROUTED, routed=True)
    save(base, document, owner)
    source = start(base, ROUTED, {"seed": 17}, owner)
    original = steps(base, source, owner)
    entries = original["joined"]["output"]["inputs"]
    assert [(entry["port"], entry["state"]) for entry in entries] == [("right", "skipped"), ("left", "produced")]
    assert entries[1]["value"]["side"] == "left"

    plan = post(base, owner, source, "preview")
    assert plan == {
        "target": "target", "reusable": ["start", "gate", "left", "joined"],
        "recompute": [], "blocked": [], "skipped": ["right"],
    }, plan
    admitted = post(base, owner, source, "run", idempotency_key="joined-route", result=202)
    reused = steps(base, admitted["run_id"], owner)
    assert reused["joined"]["restored"] and reused["joined"]["attempt"] == 0, reused
    assert reused["right"]["state"] == "skipped" and reused["right"]["attempt"] == 0, reused
    assert reused["target"]["output"]["inputs"] == entries, reused

    # A join can itself be the selected step. Its named inputs are restored,
    # then the existing runtime constructs the result from those inputs.
    admitted = post(base, owner, source, "run", target="joined", idempotency_key="execute-join", result=202)
    ran_join = steps(base, admitted["run_id"], owner)
    assert ran_join["joined"]["attempt"] == 1 and ran_join["joined"]["output"]["inputs"] == entries
    assert ran_join["target"]["attempt"] == 0

    # Editing the selected input invalidates the previous join while the
    # original branch choice remains usable.
    document["nodes"][1]["fields"]["side"] = "updated"
    save(base, document, owner, expected_revision=1)
    plan = post(base, owner, source, "preview", revision=2)
    assert plan["reusable"] == ["start", "gate"]
    assert plan["recompute"] == ["left", "joined"] and plan["skipped"] == ["right"], plan
    admitted = post(base, owner, source, "run", revision=2, idempotency_key="recompute-join", result=202)
    refreshed = steps(base, admitted["run_id"], owner)
    assert refreshed["joined"]["attempt"] == 1
    assert refreshed["target"]["output"]["inputs"][1]["value"]["side"] == "updated"

    # Replacing the formerly inactive input with an unsupported runtime node
    # cannot make that node reusable when a revised gate might select it.
    document["nodes"][2] = {"id": "right", "kind": "wait", "wait_ms": 15}
    document["nodes"][-1]["predicate"]["path"] = ["value-not-supplied"]
    save(base, document, owner, expected_revision=2)
    plan = post(base, owner, source, "preview", revision=3)
    assert plan["blocked"] == ["right"] and "skipped" not in plan, plan
    post(base, owner, source, "run", revision=3, idempotency_key="blocked-join", result=409)


def qualified_first(base, owner):
    document = fixture(FIRST, routed=False)
    save(base, document, owner)
    source = start(base, FIRST, {}, owner)
    original = steps(base, source, owner)
    assert original["joined"]["output"]["side"] == "right", original
    plan = post(base, owner, source, "preview")
    assert plan["reusable"] == ["start", "left", "right", "joined"] and not plan["blocked"], plan
    admitted = post(base, owner, source, "run", idempotency_key="ordered-join", result=202)
    recovered = steps(base, admitted["run_id"], owner)
    assert recovered["joined"]["restored"] and recovered["target"]["output"]["side"] == "right"

    document["nodes"][3]["inputs"].reverse()
    save(base, document, owner, expected_revision=1)
    plan = post(base, owner, source, "preview", revision=2)
    assert plan["reusable"] == ["start", "left", "right"] and plan["recompute"] == ["joined"], plan
    admitted = post(base, owner, source, "run", revision=2, idempotency_key="reorder-join", result=202)
    reordered = steps(base, admitted["run_id"], owner)
    assert reordered["joined"]["attempt"] == 1 and reordered["target"]["output"]["side"] == "left"


def browser(base, owner, credential):
    save(base, fixture(ROUTED, routed=True), owner)
    session = call(base, "/api/chat/sessions", token=owner, method="POST", status=201,
                   payload={"title": "Join inputs", "mode": "workflow", "workflow_id": ROUTED})
    session = session.get("session", session)
    response = call(base, f"/api/chat/sessions/{session['id']}/messages", token=owner, method="POST",
                    payload={"content": "Run the join workflow."})
    config = {"base": base, "auth": credential, "thread": session["id"], "assistant": response["assistant"]["id"],
              "reuse": "start, gate, left, joined", "restored": "joined", "skipped": "right"}
    subprocess.run(["node", str(Path(__file__).parent / "e2e" / "phase238_partial_run.cjs")],
                   check=True, timeout=105, env={**os.environ, "REDDINGTON_PHASE238": json.dumps(config)})


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    options = parser.parse_args()
    with TemporaryDirectory() as folder, patch.dict(os.environ):
        root = Path(folder)
        authority = root / "authority.json"
        credential = auth_file(authority)["operator"]
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        with launch(test_binary(), root / "runs.sqlite") as base:
            owner = signin(base, "operator", credential)
            if options.browser:
                browser(base, owner, credential)
            else:
                qualified_route(base, owner)
                qualified_first(base, owner)
    print(json.dumps({"studio_phase245_partial_joins": "passed", "browser": options.browser}))


if __name__ == "__main__":
    main()
