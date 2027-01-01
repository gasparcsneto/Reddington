"""Exercise saved views, removal and replay from a frozen history selection."""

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

from identity_smoke import call, signin
from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import chain, transform
from studio_phase175_wait_resume_smoke import after, ended, save, start
from studio_phase202_http_dispatch_receipts_smoke import lab, receipts
from studio_phase237_workflow_drafts_smoke import setup_authority

PRESETS = "/api/run-history/presets"
ACTIONS = "/api/run-history/actions"


def users(base, identities):
    return {name: signin(base, name, identities[name]) for name in ("operator", "editor", "reader")}


def create(base, owner, key, kind, status=202, **selection):
    return call(base, ACTIONS, token=owner, method="POST", status=status,
                payload={"request_key": key, "kind": kind, **selection})


def advance(base, owner, action_id):
    return call(base, f"{ACTIONS}/{action_id}", token=owner, method="POST", payload={})


def verify_presets(base, actors):
    owner, editor, viewer = (actors[name] for name in ("operator", "editor", "reader"))
    path = PRESETS + "/own-view"
    config = {"name": "Failures", "filters": "status=failed&workflow_id=history-failure",
              "expected_generation": None}
    stored = call(base, path, token=owner, method="PUT", payload=config)
    assert stored["generation"] == 1 and stored["filters"]["status"] == "failed"
    call(base, path, token=owner, method="PUT", payload=config, status=409)
    call(base, PRESETS, token=viewer, status=403)
    assert call(base, PRESETS, token=editor) == []
    assert call(base, PRESETS + "?workspace_id=another", token=owner) == []
    call(base, path, token=editor, method="DELETE", payload={"expected_generation": 1}, status=404)
    call(base, path, token=owner, method="PUT", status=400,
         payload={**config, "filters": "workspace_id=another"})
    call(base, path, token=owner, method="PUT", status=400,
         payload={**config, "filters": "before=15"})
    assert call(base, path, token=owner, method="PUT",
                payload={**config, "name": "Failures only", "expected_generation": 1})["generation"] == 2


def succeeded(base, owner, value):
    run = start(base, "history-success", {"value": value}, owner)
    assert ended(base, run, owner)["state"] == "succeeded"
    return run


def failed(base, owner, value):
    run = start(base, "history-failure", {"value": value}, owner)
    assert ended(base, run, owner)["state"] == "dead_letter"
    return run


def prepare_actions(base, actors, database):
    owner = actors["operator"]
    call(base, "/api/workspaces", token=owner, method="POST", status=201,
         payload={"id": "another", "name": "Another"})
    save(base, chain("history-success", [after()], schema=32), owner)
    save(base, chain("history-failure", [transform("fail", operation="stop_error", template="Synthetic failure")],
                     schema=32), owner)
    verify_presets(base, actors)
    save(base, chain("all", [after()], schema=32), owner)
    exact = start(base, "all", {}, owner)
    ended(base, exact, owner)
    call(base, ACTIONS, token=actors["editor"], status=403)

    ordinary, second, guarded = [succeeded(base, owner, value) for value in range(3)]
    exact_view = call(base, "/api/runs/history?workflow_id=all", token=owner)
    assert [entry["run_id"] for entry in exact_view] == [exact]
    call(base, ACTIONS + "?workspace_id=another", token=owner, method="POST", status=404,
         payload={"request_key": "cross", "kind": "remove", "run_ids": [ordinary]})
    call(base, f"/api/runs/{ordinary}/annotation", token=owner, method="PATCH",
         payload={"note": "Synthetic annotation", "tags": ["checked"]})
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("""
            INSERT INTO workflow_dispatch_receipts(operation_id,run_id,node_id,workflow_id,workspace_id,
                revision,epoch,attempt,position,tool,state,started_ms)
            VALUES('synthetic-review',?,'after','history-success','default',1,1,1,1,
                'http_request','indeterminate',1)
        """, (guarded,))
    removal = create(base, owner, "prune-selection", "remove", run_ids=[ordinary, second, guarded])
    assert removal["total"] == 3 and removal["pending"] == 3
    assert create(base, owner, "prune-selection", "remove",
                  run_ids=[guarded, second, ordinary])["id"] == removal["id"]
    create(base, owner, "prune-selection", "remove", status=409, run_ids=[ordinary])

    failures = [failed(base, owner, n) for n in range(43)]
    selection = create(base, owner, "failed-snapshot", "replay",
                       filters="workflow_id=history-failure&status=failed")
    assert selection["total"] == 43 and selection["pending"] == 43
    late = failed(base, owner, 44)
    assert late not in failures
    return removal["id"], (ordinary, second, guarded), selection["id"], failures, late


def verify_actions_after_restart(base, actors, database, prepared):
    owner = actors["operator"]
    removal, removed, replay, failures, late = prepared
    ordinary, second, guarded = removed
    presets = call(base, PRESETS, token=owner)
    assert [row["name"] for row in presets] == ["Failures only"]
    assert presets[0]["generation"] == 2
    wrong_scope = f"{ACTIONS}/{removal}?workspace_id=another"
    call(base, wrong_scope, token=owner, status=404)
    call(base, f"{ACTIONS}/{removal}", token=actors["editor"], method="POST", status=403, payload={})
    with closing(sqlite3.connect(database)) as db, db:
        db.execute(f"""
            CREATE TRIGGER reject_second_removal BEFORE INSERT ON run_history_removed
            WHEN NEW.run_id={second}
            BEGIN SELECT RAISE(ABORT,'synthetic interrupted action'); END;
        """)
    call(base, f"{ACTIONS}/{removal}", token=owner, method="POST", payload={}, status=500)
    assert call(base, f"{ACTIONS}/{removal}", token=owner)["pending"] == 3
    rolled_back = call(base, f"/api/runs/{ordinary}", token=owner)
    assert "expired_ms" not in rolled_back and rolled_back["input"] == {"value": 0}
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("DROP TRIGGER reject_second_removal")
    deletion = advance(base, owner, removal)
    assert deletion["done"] == 2 and deletion["refused"] == 1 and deletion["pending"] == 0
    assert deletion["issues"] == [{"run_id": guarded, "reason": "unresolved external effects"}]
    assert advance(base, owner, removal) == deletion
    kept = call(base, "/api/runs/history?workflow_id=history-success", token=owner)
    assert [row["run_id"] for row in kept] == [guarded]
    view = call(base, f"/api/runs/{ordinary}", token=owner)
    assert view["expired_ms"] and view["input"] == {} and view["output"] == {}
    call(base, f"/api/runs/{ordinary}/replay", token=owner, method="POST", status=409)
    events = call(base, f"/api/runs/{second}/events", token=owner)
    assert sum(event["kind"] == "run.history_removed" for event in events) == 1
    with closing(sqlite3.connect(database)) as db:
        assert db.execute("SELECT note FROM run_annotations WHERE run_id=?", (ordinary,)).fetchone() is None
        assert db.execute("SELECT state FROM workflow_dispatch_receipts WHERE run_id=?", (guarded,)).fetchone() == ("indeterminate",)

    with ThreadPoolExecutor(max_workers=2) as pool:
        outcomes = list(pool.map(lambda _: advance(base, owner, replay), range(2)))
    assert sorted(result["done"] for result in outcomes) == [12, 24], outcomes
    progress = outcomes[0]
    for _ in range(5):
        progress = advance(base, owner, replay)
        if progress["pending"] == 0:
            break
    assert progress["done"] == len(failures) and progress["refused"] == 0 and progress["pending"] == 0
    assert advance(base, owner, replay) == progress
    with closing(sqlite3.connect(database)) as db:
        origins = db.execute("SELECT replay_of,COUNT(*) FROM runs WHERE replay_of IS NOT NULL GROUP BY replay_of ORDER BY replay_of").fetchall()
    assert origins == [(run, 1) for run in failures] and all(run != late for run, _ in origins), origins

    expires = create(base, owner, "old-confirmation", "remove", run_ids=[guarded])
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("UPDATE run_history_actions SET created_ms=1 WHERE id=?", (expires["id"],))
    call(base, f"{ACTIONS}/{expires['id']}", token=owner, method="POST", status=409, payload={})


def verify_bulk_loop_replay(base, owner, database, peer, dispatched):
    loop = {"id": "each", "kind": "loop", "loop": {
        "items_path": "values", "mode": "sequential", "action_kind": "template",
        "template": "{{item}}",
    }}
    stop = transform("fail", operation="stop_error", template="Synthetic failure")
    workflow = chain("history-template-loop", [loop, stop], schema=32)
    save(base, workflow, owner)
    originals = [start(base, workflow["id"], {"values": [1, 2]}, owner) for _ in range(2)]
    for run in originals:
        assert ended(base, run, owner)["state"] == "dead_letter"

    loop["loop"]["mode"] = "parallel"
    save(base, workflow, owner, expected_revision=1)
    parallel = start(base, workflow["id"], {"values": [3, 4]}, owner)
    assert ended(base, parallel, owner)["state"] == "dead_letter"

    external = []
    for route, expected_receipt in (("file", "acknowledged"), ("history-post", "indeterminate")):
        http = {"id": "send", "kind": "http", "http": {
            "method": "POST", "url": f"{peer}/{route}", "timeout_ms": 2500, "allow_private_hosts": True,
        }}
        flow = chain(f"history-{route}", [http, stop], schema=32)
        save(base, flow, owner)
        run = start(base, flow["id"], token=owner)
        assert ended(base, run, owner)["state"] == "dead_letter"
        assert [row[-1] for row in receipts(database, run)] == [expected_receipt]
        external.append(run)
    assert dispatched == {"/file": [1], "/history-post": [1]}, dispatched

    safe, guarded = originals
    action = create(base, owner, "bulk-loop-selection", "replay",
                    run_ids=[safe, guarded, parallel, *external])
    assert action["pending"] == 5
    # Evidence can appear after the preview. Test the durable authorization at
    # confirmation, including an old receipt on a graph that looks safe today.
    with closing(sqlite3.connect(database)) as db, db:
        db.executemany("""
            INSERT INTO workflow_dispatch_receipts(operation_id,run_id,node_id,workflow_id,workspace_id,
                revision,epoch,attempt,position,tool,state,started_ms)
            VALUES(?,?,'each','history-template-loop','default',1,1,1,1,'http_request',?,1)
        """, [("prior-not-sent", safe, "not_sent"), ("prior-started", guarded, "started")])
    result = advance(base, owner, action["id"])
    assert result["done"] == 1 and result["refused"] == 4 and result["pending"] == 0, result
    problems = {item["run_id"]: item["reason"] for item in result["issues"]}
    assert problems.pop(parallel) == "bulk replay requires a local workflow without effects", problems
    assert problems == {run: "prior effects need reconciliation" for run in [guarded, *external]}
    assert advance(base, owner, action["id"]) == result
    with closing(sqlite3.connect(database)) as db:
        replays = db.execute("SELECT id,replay_of,revision FROM runs WHERE replay_of IS NOT NULL").fetchall()
    assert len(replays) == 1 and replays[0][1:] == (safe, 1), replays
    view = ended(base, replays[0][0], owner)
    assert view["state"] == "dead_letter"
    items = next(step["output"] for step in view["steps"] if step["node_id"] == "each")["results"]
    assert [item["output"] for item in items] == [1, 2], items
    assert dispatched == {"/file": [1], "/history-post": [1]}, dispatched


def browser_test(base, owner, actor_pass):
    save(base, chain("history-browser", [after()], schema=32), owner)
    run_id = start(base, "history-browser", {"value": 23}, owner)
    assert ended(base, run_id, owner)["state"] == "succeeded"
    env = {**os.environ, "REDDINGTON_PHASE240": json.dumps({"base": base, "auth": actor_pass, "run": run_id})}
    script = Path(__file__).parent / "e2e" / "phase240_history_operations.cjs"
    subprocess.run(["node", str(script)], check=True, env=env, timeout=100)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    opts = parser.parse_args()
    with TemporaryDirectory() as folder, patch.dict(os.environ):
        root = Path(folder)
        authority = root / "members.json"
        identities = setup_authority(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        db = root / "history.sqlite"
        binary = test_binary()
        with launch(binary, db) as base:
            results = prepare_actions(base, users(base, identities), db)
        with launch(binary, db) as base:
            verify_actions_after_restart(base, users(base, identities), db, results)
        replay_db = root / "loop-replay.sqlite"
        with lab() as (peer, dispatched, _held, _release), launch(binary, replay_db) as base:
            verify_bulk_loop_replay(base, signin(base, "operator", identities["operator"]),
                                    replay_db, peer, dispatched)
        if opts.browser:
            with launch(binary, root / "browser.sqlite") as base:
                actor_pass = identities["operator"]
                browser_test(base, signin(base, "operator", actor_pass), actor_pass)
    print(json.dumps({"studio_phase240_history_operations": "passed", "browser": opts.browser}))


if __name__ == "__main__":
    main()
