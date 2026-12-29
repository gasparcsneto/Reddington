"""A real graph and linked chat leave no executing MCP process in the peer group."""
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
        print("phase 203 process-state smoke requires Linux")
        return
    os.environ["REDDINGTON_MCP_STDIO"] = "1"
    try:
        with TemporaryDirectory() as tmp:
            marker = Path(tmp) / "pids"
            try:
                with launch(test_binary(), Path(tmp) / "mcp.sqlite") as base:
                    command = shlex.join([sys.executable, "-I", str(FIXTURE), str(marker)])
                    call(base, "/api/mcp-connectors", method="POST", status=201, payload={
                        "id": "p203-group", "name": "Group test", "transport": "stdio",
                        "command": command, "enabled": True})
                    checked = call(base, "/api/mcp-connectors/p203-group/check", method="POST", payload={})
                    assert checked["ok"] and checked["tools"] == 1, checked
                    assert_ended(marker)
                    assert len(pids(marker)) == 2
                    node = {"id": "report", "kind": "mcp_tool", "retry": {"max_retries": 0, "backoff_ms": 10},
                            "mcp_tool": {"connector_id": "p203-group", "tool_name": "report"}}
                    call(base, "/api/workflows", method="POST", status=201,
                         payload={"workflow": chain("p203-report", [node]), "expected_revision": None})
                    run = run_to_end(base, "p203-report", {})
                    assert run["state"] == "succeeded", run
                    assert step(run, "report")["output"]["mcp_structured"] == {"completed": True}
                    assert_ended(marker)
                    assert len(pids(marker)) == 4
                    thread = call(base, "/api/chat/sessions", method="POST", status=201,
                                  payload={"mode": "workflow", "workflow_id": "p203-report", "title": "Group test"})
                    turn = call(base, f"/api/chat/sessions/{thread['id']}/messages",
                                method="POST", payload={"content": "Run the report"})
                    linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
                    assert linked["state"] == "succeeded", linked
                    assert step(linked, "report")["output"]["mcp_structured"] == {"completed": True}
                    assert_ended(marker)
                    assert len(pids(marker)) == 6
            finally:
                cleanup(marker)
    finally:
        os.environ.pop("REDDINGTON_MCP_STDIO", None)
    print("phase 203 connector check, graph and linked chat process cleanup passed")


if __name__ == "__main__":
    main()
