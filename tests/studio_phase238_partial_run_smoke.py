"""Check partial execution against retained runs in a real local Studio."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import chain
from studio_phase175_wait_resume_smoke import ended, save, start

WORKFLOW = "partial-provenance"


def branch_doc():
    document = chain(WORKFLOW, [
        {"id": "prep", "kind": "set", "fields": {"label": "old"}},
        {"id": "target", "kind": "set", "fields": {"verified": True}},
        {"id": "sibling", "kind": "set", "fields": {"unrelated": True}},
    ], schema=32)
    document["edges"][-1]["from"] = "start"
    for index, node in enumerate(document["nodes"]):
        node["position"] = {"x": 100 + 320 * min(index, 2), "y": 350 if index == 3 else 160}
    return document


def post(base, owner, source, subpath, *, revision=1, target="target",
         result=200, workspace="default", **parameters):
    return call(base, f"/api/runs/{source}/partial-{subpath}?workspace_id={workspace}",
                token=owner, method="POST", status=result,
                payload={"revision": revision, "target": target, **parameters})


def contract(base, owner, profile, database):
    document = branch_doc()
    save(base, document, owner)
    source = start(base, WORKFLOW, {"order": 42}, owner)
    assert ended(base, source, owner)["state"] == "succeeded"
    step_plan = post(base, owner, source, "preview")
    assert step_plan == {"target": "target", "reusable": ["start", "prep"], "recompute": [], "blocked": []}
    assert post(base, owner, source, "preview", input={"order": 44})["recompute"] == ["start", "prep"]
    post(base, owner, source, "run", input={"order": 44}, idempotency_key="no-saved-input", result=409)
    post(base, owner, source, "preview", target="missing", result=400)
    post(base, profile, source, "preview", result=403)
    post(base, None, source, "preview", result=401)
    call(base, "/api/workspaces", token=owner, method="POST", status=201,
         payload={"id": "different", "name": "Different"})
    post(base, owner, source, "preview", workspace="different", result=404)
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("UPDATE workflows SET workspace_id='different' WHERE id=?", (WORKFLOW,))
    post(base, owner, source, "preview", workspace="different", result=404)
    post(base, owner, source, "preview", result=404)
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("UPDATE workflows SET workspace_id='default' WHERE id=?", (WORKFLOW,))

    def execute(_):
        return post(base, owner, source, "run", idempotency_key="same-operation", result=202)

    with ThreadPoolExecutor(max_workers=2) as pool:
        first, second = pool.map(execute, range(2))
    assert first["run_id"] == second["run_id"]
    assert {first["reused"], second["reused"]} == {False, True}
    retained = first["run_id"]
    call(base, f"/api/runs/{retained}/replay", token=owner, method="POST", status=409)
    post(base, owner, source, "run", target="sibling", idempotency_key="same-operation", result=409)
    post(base, owner, retained, "preview", result=404)
    return document, source, retained


def changed_revision(base, owner, document, source, database):
    document["nodes"][1]["position"]["y"] += 40
    document["nodes"][1]["notes"] = "Edited on the board"
    document["nodes"][1]["notes_in_flow"] = True
    save(base, document, owner, expected_revision=1)
    assert post(base, owner, source, "preview", revision=2)["reusable"] == ["start", "prep"]
    document["nodes"][1]["fields"]["label"] = "edited"
    save(base, document, owner, expected_revision=2)
    assert post(base, owner, source, "preview", revision=3) == {
        "target": "target", "reusable": ["start"], "recompute": ["prep"], "blocked": [],
    }
    result = post(base, owner, source, "run", revision=3, idempotency_key="changed-plan", result=202)
    view = ended(base, result["run_id"], owner)
    steps = {step["node_id"]: step for step in view["steps"]}
    assert view["revision"] == 3 and view["replay_of"] == source and view["stop_after"] == "target"
    assert steps["start"]["restored"] and steps["start"]["not_run"] and steps["start"]["attempt"] == 0
    assert steps["prep"]["attempt"] == 1 and not steps["prep"].get("restored")
    output = steps["target"]["output"]
    assert {key: output[key] for key in ("label", "verified", "order")} == {
        "label": "edited", "verified": True, "order": 42,
    }
    assert output["trigger"]["type"] == "manual"
    assert steps["sibling"]["not_run"] and steps["sibling"]["attempt"] == 0
    document["nodes"][1] = {"id": "prep", "kind": "wait", "wait_ms": 60000}
    save(base, document, owner, expected_revision=3)
    blocked = post(base, owner, source, "preview", revision=4)
    assert blocked == {"target": "target", "reusable": ["start"], "recompute": [], "blocked": ["prep"]}
    post(base, owner, source, "run", revision=4, idempotency_key="blocked-wait", result=409)
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("INSERT INTO events(run_id,kind,time_ms) VALUES(?,'run.expired',1)", (source,))
    post(base, owner, source, "preview", revision=3, result=409)
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("UPDATE runs SET reuse_workspace_id=NULL WHERE id=?", (source,))
    post(base, owner, source, "preview", revision=3, result=404)


def browser(base, owner, credential, document):
    document["nodes"][1] = branch_doc()["nodes"][1]
    save(base, document, owner, expected_revision=4)
    session = call(base, "/api/chat/sessions", token=owner, method="POST", status=201,
                   payload={"title": "Partial execution", "mode": "workflow", "workflow_id": WORKFLOW})
    session = session.get("session", session)
    reply = call(base, f"/api/chat/sessions/{session['id']}/messages", token=owner, method="POST",
                 payload={"content": "Verify the saved graph."})["assistant"]
    env = {**os.environ, "REDDINGTON_PHASE238": json.dumps({
        "base": base, "auth": credential, "thread": session["id"], "assistant": reply["id"],
    })}
    subprocess.run(["node", str(Path(__file__).parent / "e2e" / "phase238_partial_run.cjs")],
                   env=env, check=True, timeout=100)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder, patch.dict(os.environ):
        root = Path(folder)
        database = root / "runs.sqlite"
        authority = root / "authority.json"
        accounts = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        with launch(test_binary(), database) as base:
            owner = signin(base, "operator", accounts["operator"])
            profile = signin(base, "alpha", accounts["alpha"])
            document, source, retained = contract(base, owner, profile, database)
        with launch(test_binary(), database) as base:
            owner = signin(base, "operator", accounts["operator"])
            prior = ended(base, retained, owner)
            assert prior["state"] == "succeeded" and prior["used_saved_inputs"]
            assert next(step for step in prior["steps"] if step["node_id"] == "prep")["restored"]
            assert post(base, owner, source, "run", idempotency_key="same-operation", result=202)["run_id"] == retained
            changed_revision(base, owner, document, source, database)
            if args.browser:
                browser(base, owner, accounts["operator"], document)
    print(json.dumps({"studio_phase238_partial_run": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
