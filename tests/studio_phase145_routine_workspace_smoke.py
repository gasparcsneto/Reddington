"""Reject cross-workspace routine links and historical mismatches."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, save, wait_run


def count_runs(path):
    with sqlite3.connect(path) as db:
        return db.execute("SELECT COUNT(*) FROM runs").fetchone()[0]


def main():
    with TemporaryDirectory() as folder:
        path = Path(folder) / "phase145.sqlite"
        with launch(test_binary(), path) as base:
            call(base, "/api/workspaces", method="POST", status=201, payload={
                "id": "other-space", "name": "Other space",
            })
            save(base, chain("p145-flow", [{"id": "answer", "kind": "set", "fields": {"done": True}}]))
            draft = {"name": "Routine scope", "workflow_id": "p145-flow",
                     "trigger": {"trigger_type": "webhook", "path": "p145-hook", "method": "POST"},
                     "permission_mode": "full_access", "input": {}}
            create = {**draft, "id": "p145-routine", "enabled": True}
            call(base, "/api/routines?workspace_id=other-space", method="POST", status=400, payload=create)
            call(base, "/api/routines", method="POST", status=201, payload=create)
            link = "/api/routines/p145-routine"
            result = call(base, link + "/run", method="POST", payload={"input": {}})
            assert wait_run(base, result["run_id"])["state"] == "succeeded"
            chat = call(base, "/api/chat/sessions", method="POST", status=201,
                        payload={"mode": "workflow", "workflow_id": "p145-flow"})
            turn = call(base, f"/api/chat/sessions/{chat['id']}/messages", method="POST",
                        payload={"content": "Run the linked workflow"})
            assert call(base, f"/api/runs/{turn['assistant']['run_id']}")["state"] == "succeeded"
            with sqlite3.connect(path) as db:
                db.execute("UPDATE workspace_routines SET workspace_id='other-space' WHERE id='p145-routine'")
            before = count_runs(path)
            call(base, link, method="PUT", status=400, payload=draft)
            call(base, link + "/plan", method="POST", status=400)
            call(base, link + "/run", method="POST", status=409, payload={"input": {}})
            call(base, "/hooks/routines/p145-hook", method="POST", status=409, payload={})
            assert count_runs(path) == before
            history = call(base, link + "/runs")
            blocked = [item for item in history if item["status"] == "blocked"]
            assert len(blocked) == 2 and all(item["run_id"] is None for item in blocked), history
            assert {item["trigger_source"] for item in blocked} == {"manual", "webhook"}
    print(json.dumps({"studio_phase145_routine_workspace": "passed"}))


if __name__ == "__main__":
    main()
