"""Read only the effects that belong to this workspace, from API, Canvas and Chat."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
from unittest.mock import patch

from server_harness import launch, test_binary
from studio_phase41_access_roles_smoke import call as authorized, new_member
from studio_phase52_run_ceilings_smoke import call, chain, run_to_end, save
from studio_phase183_thread_title_smoke import thread
from studio_phase202_http_dispatch_receipts_smoke import lab


def path_for(run_id, workspace="default"):
    return f"/api/runs/{run_id}/dispatch-receipts?workspace_id={workspace}"


def fixture(base, peer, pages):
    flow = "receipt-inspector"
    binding = {"url": f"{peer}/file", "method": "POST", "allow_private_hosts": True}
    if pages > 1:
        binding["pagination"] = {"mode": "page_number", "param": "page", "max_pages": pages,
                                 "items_path": "data"}
    save(base, chain(flow, [{"id": "write", "kind": "http", "http": binding}]))
    run = run_to_end(base, flow)
    assert run["state"] == "succeeded", run
    return flow, run["id"]


def read_receipts(base, database, flow, run_id):
    path = path_for(run_id)
    first = call(base, path + "&node_id=write")
    assert len(first["receipts"]) == 25 and [entry["position"] for entry in first["receipts"]] == list(range(27, 2, -1)), first
    tail = call(base, path + "&node_id=write&before=" + str(first["next_before"]))
    assert [entry["position"] for entry in tail["receipts"]] == [2, 1] and tail["next_before"] is None, tail
    for item in first["receipts"] + tail["receipts"]:
        assert item == {"operation_id": item["operation_id"], "node_id": "write", "kind": "http_request",
                        "attempt": 1, "position": item["position"], "connector": None,
                        "target": "POST", "state": "acknowledged"}, item
    assert call(base, path + "&node_id=start") == {"receipts": [], "next_before": None}
    call(base, path + "&before=0", status=400)
    call(base, path_for(run_id + 20000), status=404)
    call(base, path_for(run_id, "elsewhere"), status=404)
    call(base, "/api/workspaces", method="POST", status=201,
         payload={"id": "elsewhere", "name": "Elsewhere"})
    with sqlite3.connect(database) as db:
        db.execute("UPDATE workflows SET workspace_id='elsewhere' WHERE id=?", (flow,))
    call(base, path, status=404)
    assert call(base, path_for(run_id, "elsewhere")) == {"receipts": [], "next_before": None}
    with sqlite3.connect(database) as db:
        db.execute("UPDATE workflows SET workspace_id='default' WHERE id=?", (flow,))
    assert call(base, path)["receipts"] == first["receipts"]


def check_roles(binary, database, folder, run_id):
    config = folder / "members.json"
    members = [(role, *new_member(binary, role, role)) for role in ("owner", "editor", "viewer")]
    config.touch(mode=0o600)
    config.write_text(json.dumps([entry for _, entry, _ in members]))
    with patch.dict(os.environ, {"REDDINGTON_AUTH_FILE": str(config)}), launch(binary, database) as base:
        authorized(base, path_for(run_id), status=401)
        for role, _, token in members:
            login = authorized(base, "/api/session", method="POST", payload={"id": role, "token": token})["token"]
            authorized(base, path_for(run_id), token=login, status=200 if role == "owner" else 403)


def browser(base, flow, first):
    call(base, "/api/workspaces", method="POST", status=201,
         payload={"id": "elsewhere", "name": "Elsewhere"})
    session = thread(base, mode="workflow", workflow_id=flow, provider_id=None)
    reply = call(base, f"/api/chat/sessions/{session}/messages", method="POST",
                 payload={"content": "Run the saved workflow."})["assistant"]
    receipt = call(base, path_for(reply["run_id"]))["receipts"][0]
    config = {"base": base, "first": first, "thread": session, "message": reply["id"],
              "chat_receipt": receipt["operation_id"]}
    subprocess.run(["node", str(Path(__file__).parent / "e2e" / "phase203_dispatch_receipts.cjs")],
                   check=True, timeout=60, env={**os.environ, "REDDINGTON_PHASE203": json.dumps(config)})


def main():
    binary = test_binary()
    with TemporaryDirectory() as folder, patch.dict(os.environ), lab() as (peer, _, _, _):
        os.environ.pop("REDDINGTON_AUTH_FILE", None)
        root = Path(folder)
        database = root / "dispatch-receipts.sqlite"
        with launch(binary, database) as base:
            check_browser = "--browser" in sys.argv
            flow, run_id = fixture(base, peer, 1 if check_browser else 27)
            if check_browser:
                browser(base, flow, run_id)
                print(json.dumps({"studio_phase203_dispatch_receipts_browser": "passed"}))
                return
            read_receipts(base, database, flow, run_id)
        check_roles(binary, database, root, run_id)
    print(json.dumps({"studio_phase203_dispatch_receipts": "passed"}))


if __name__ == "__main__":
    main()
