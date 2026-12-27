"""Pinned routine permission conflicts fail before submitting a real workflow."""
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import wait_run
from workspace_api_smoke import call


def graph(mode, value):
    return {"schema_version": 26, "id": "p98-routine-flow", "name": "Pinned permission",
            "permission_mode": mode,
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                {"id": "write", "kind": "memory", "memory": {
                    "operation": "write", "namespace": "p98", "scope": "workspace",
                    "key": "proof", "value": value}},
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "write", "to_port": "main"}]}


def create(base, name, mode, revision=1):
    return call(base, "/api/routines", method="POST", status=201, payload={
        "id": name, "name": name, "workflow_id": "p98-routine-flow", "revision": revision,
        "trigger": {"trigger_type": "manual"}, "permission_mode": mode,
        "enabled": True, "input": {}})


def run(base, name, status=200):
    return call(base, f"/api/routines/{name}/run", method="POST", status=status, payload={"input": {}})


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p98.sqlite") as base:
        first = call(base, "/api/workflows", method="POST", status=201, payload={
            "workflow": graph("full_access", "pinned revision"), "expected_revision": None})
        second = call(base, "/api/workflows", method="POST", status=201, payload={
            "workflow": graph("auto", "latest revision"), "expected_revision": first["revision"]})
        assert (first["revision"], second["revision"]) == (1, 2)

        create(base, "p98-blocked", "manual")
        blocked = run(base, "p98-blocked", status=409)
        assert "Pinned workflow revision 1" in blocked["message"], blocked
        history = call(base, "/api/routines/p98-blocked/runs")
        assert len(history) == 1 and history[0]["status"] == "blocked", history
        assert history[0]["run_id"] is None and history[0]["finished_ms"], history
        assert "full_access" in history[0]["summary"] and "manual" in history[0]["summary"], history
        call(base, "/api/workspace-memory/workspace:p98:proof", status=404)

        create(base, "p98-plan", "plan")
        planned = run(base, "p98-plan")
        assert planned["history"]["dry_run"] and planned.get("run_id") is None, planned
        call(base, "/api/workspace-memory/workspace:p98:proof", status=404)

        create(base, "p98-matching", "full_access")
        admitted = run(base, "p98-matching")
        result = wait_run(base, admitted["run_id"])
        assert result["state"] == "succeeded" and result["revision"] == 1, result
        memory = call(base, "/api/workspace-memory/workspace:p98:proof")
        assert memory["value"] == "pinned revision", memory
        latest = call(base, "/api/workflows/p98-routine-flow")
        assert latest["revision"] == 2 and latest["workflow"]["permission_mode"] == "auto", latest
    print("phase 98 pinned routine permission smoke passed")


if __name__ == "__main__":
    main()
