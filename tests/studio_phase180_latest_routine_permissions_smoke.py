"""Latest-revision routines never republish shared workflow permissions."""
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import wait_run
from studio_phase98_pinned_routine_permissions_smoke import create, graph, run
from workspace_api_smoke import call


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p180.sqlite") as base:
        first = call(base, "/api/workflows", method="POST", status=201, payload={
            "workflow": graph("manual", "initial revision"), "expected_revision": None})
        create(base, "p180-blocked", "full_access", revision=None)
        denied = run(base, "p180-blocked", status=409)
        assert "Latest workflow revision 1" in denied["message"], denied
        history = call(base, "/api/routines/p180-blocked/runs")
        assert len(history) == 1 and history[0]["status"] == "blocked", history
        assert history[0]["run_id"] is None and history[0]["finished_ms"], history
        assert "manual" in history[0]["summary"] and "full_access" in history[0]["summary"], history
        call(base, "/api/workspace-memory/workspace:p98:proof", status=404)
        latest = call(base, "/api/workflows/p98-routine-flow")
        assert latest["revision"] == first["revision"] == 1
        assert latest["workflow"]["permission_mode"] == "manual"

        create(base, "p180-plan", "plan", revision=None)
        plan = run(base, "p180-plan")
        assert plan["history"]["dry_run"] and plan.get("run_id") is None
        call(base, "/api/workspace-memory/workspace:p98:proof", status=404)

        second = call(base, "/api/workflows", method="POST", status=201, payload={
            "workflow": graph("full_access", "explicit revision"), "expected_revision": 1})
        assert second["revision"] == 2
        admitted = run(base, "p180-blocked")
        result = wait_run(base, admitted["run_id"])
        assert result["state"] == "succeeded" and result["revision"] == 2, result
        memory = call(base, "/api/workspace-memory/workspace:p98:proof")
        assert memory["value"] == "explicit revision", memory

        create(base, "p180-narrower", "manual", revision=None)
        run(base, "p180-narrower", status=409)
        latest = call(base, "/api/workflows/p98-routine-flow")
        assert latest["revision"] == 2 and latest["workflow"]["permission_mode"] == "full_access", latest
    print("phase 180 latest routine permission smoke passed")


if __name__ == "__main__":
    main()
