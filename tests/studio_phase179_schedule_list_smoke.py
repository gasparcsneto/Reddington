"""Native schedule metadata is read-only and scoped to the current workflow."""
import json
import sqlite3
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase53_session_sandbox_smoke import Model, SCRIPTS, flow, provider, tool
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save


def verify(base, run_id, trigger_id):
    trace = call(base, f"/api/runs/{run_id}/agent-steps?node_id=worker")["steps"]
    calls = [row["output_summary_json"] for row in trace
             if row["output_summary_json"].get("invoked") is True]
    assert [item["ok"] for item in calls] == [True, True, False, False], calls
    expected = [
        {"source": "routine", "id": "visible-routine", "schedule": "@every 1m",
         "enabled": False, "next_ms": None, "last_ms": None},
        {"source": "trigger", "id": trigger_id, "schedule": "interval:60",
         "enabled": False, "next_ms": None, "last_ms": None},
    ]
    result = calls[0]["result"]
    assert result["scope"] == "current_workflow_studio_schedules"
    assert result["schedules"] == expected and result["truncated"] is False, result
    assert calls[1]["result"]["schedules"] == expected[:1]
    assert calls[1]["result"]["truncated"] is True
    assert "private-input" not in json.dumps(calls)
    assert "other-routine" not in json.dumps(calls)


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as folder:
            path = Path(folder) / "phase179.sqlite"
            with launch(test_binary(), path) as base:
                provider(base, f"http://127.0.0.1:{mock.server_address[1]}")
                SCRIPTS["schedule179"] = [
                    tool("schedule_list", limit=5),
                    tool("schedule_list", limit=1),
                    tool("schedule_list", workflow_id="other"),
                    tool("schedule_list", limit=11),
                ]
                save(base, flow("p179-flow", "schedule179", allowed_tools=["schedule_list"]))
                save(base, flow("p179-other", "schedule179", allowed_tools=["schedule_list"]))
                trigger = call(base, "/api/triggers", method="POST", status=201, payload={
                    "workflow_id": "p179-flow", "node_id": "start",
                    "trigger_type": "schedule", "schedule_expr": "interval:60", "enabled": False,
                })
                for name, workflow in [("visible-routine", "p179-flow"), ("other-routine", "p179-other")]:
                    call(base, "/api/routines", method="POST", status=201, payload={
                        "id": name, "name": name, "workflow_id": workflow,
                        "trigger": {"trigger_type": "schedule", "schedule": "@every 1m"},
                        "permission_mode": "full_access", "input": {"data": "private-input"},
                        "enabled": False,
                    })
                graph = run_to_end(base, "p179-flow", {})
                verify(base, graph["id"], trigger["id"])
                thread = call(base, "/api/chat/sessions", method="POST", status=201,
                              payload={"mode": "workflow", "workflow_id": "p179-flow"})
                turn = call(base, f"/api/chat/sessions/{thread['id']}/messages",
                            method="POST", payload={"content": "List schedules"})
                verify(base, turn["assistant"]["run_id"], trigger["id"])
                with sqlite3.connect(path) as db:
                    assert db.execute("SELECT enabled,next_run_at,last_triggered_at FROM trigger_registrations "
                                      "WHERE id=?", (trigger["id"],)).fetchone() == (0, None, None)
                    assert db.execute("SELECT enabled,next_ms,last_run_ms FROM workspace_routines "
                                      "WHERE id='visible-routine'").fetchone() == (0, None, None)
                    assert db.execute("SELECT COUNT(*) FROM runs").fetchone() == (2,)
    finally:
        mock.shutdown()
        mock.server_close()
    print(json.dumps({"studio_phase179_schedule_list": "passed"}))


if __name__ == "__main__":
    main()
