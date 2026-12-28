"""A peer that stops reading its pipe times out without surviving the workflow."""
import os
import shlex
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, step
from test_mcp_stdio_cleanup import FIXTURE, assert_ended, cleanup, pids


def main():
    if not sys.platform.startswith("linux"):
        print("phase 204 process-state smoke requires Linux")
        return
    os.environ["REDDINGTON_MCP_STDIO"] = "1"
    try:
        with TemporaryDirectory() as tmp:
            marker = Path(tmp) / "pids"
            try:
                with launch(test_binary(), Path(tmp) / "mcp.sqlite") as base:
                    command = shlex.join([sys.executable, "-I", str(FIXTURE), str(marker), "unread"])
                    call(base, "/api/mcp-connectors", method="POST", status=201, payload={
                        "id": "p204-unread", "name": "Unread pipe", "transport": "stdio",
                        "command": command, "enabled": True})
                    node = {"id": "report", "kind": "mcp_tool", "retry": {"max_retries": 0, "backoff_ms": 10},
                            "mcp_tool": {"connector_id": "p204-unread", "tool_name": "report",
                                         "timeout_ms": 500, "arguments": {"value": "x" * 12000}}}
                    call(base, "/api/workflows", method="POST", status=201,
                         payload={"workflow": chain("p204-report", [node]), "expected_revision": None})
                    run = run_to_end(base, "p204-report", {})
                    assert run["state"] == "dead_letter", run["state"]
                    assert step(run, "report")["state"] == "dead_letter", step(run, "report")
                    assert_ended(marker)
                    assert len(pids(marker)) == 2
                    thread = call(base, "/api/chat/sessions", method="POST", status=201,
                                  payload={"mode": "workflow", "workflow_id": "p204-report", "title": "Unread pipe"})
                    turn = call(base, f"/api/chat/sessions/{thread['id']}/messages",
                                method="POST", payload={"content": "Run the report"})
                    linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
                    assert linked["state"] == "dead_letter", linked["state"]
                    assert_ended(marker)
                    assert len(pids(marker)) == 4
            finally:
                cleanup(marker)
    finally:
        os.environ.pop("REDDINGTON_MCP_STDIO", None)
    print("phase 204 graph and linked chat unread-pipe cleanup passed")


if __name__ == "__main__":
    main()
