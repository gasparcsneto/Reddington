"""Killing the MCP transport helper during a graph or chat leaves no peer alive."""
import concurrent.futures
import os
import shlex
import signal
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, step, wait_run
from test_mcp_stdio_cleanup import FIXTURE, alive, assert_ended, cleanup, pids, process_identity


def kill_helper(marker, previous):
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        recorded = pids(marker)
        if len(recorded) == previous + 2:
            break
        time.sleep(.02)
    else:
        raise AssertionError("MCP fixture never started")
    peer, child = recorded[-2:]
    assert alive(peer) and alive(child)
    guard = os.getpgid(peer[0])
    assert guard != peer[0] and os.getpgid(child[0]) == guard
    guard_identity = process_identity(guard)
    fields = Path(f"/proc/{guard}/stat").read_text().rsplit(") ", 1)[1].split()
    helper = int(fields[1])
    helper_identity = process_identity(helper)
    argv = Path(f"/proc/{helper}/cmdline").read_bytes().split(b"\0")
    assert b"-I" in argv and any(arg.endswith(b"/integrations/mcp_call.py") for arg in argv), argv
    assert alive(helper_identity) and alive(guard_identity)
    os.kill(helper, signal.SIGKILL)
    assert_ended(marker)
    deadline = time.monotonic() + 2
    while time.monotonic() < deadline and alive(guard_identity):
        time.sleep(.02)
    assert not alive(guard_identity), "guardian still executing"


def main():
    if not sys.platform.startswith("linux"):
        print("phase 205 process-state smoke requires Linux")
        return
    os.environ["REDDINGTON_MCP_STDIO"] = "1"
    try:
        with TemporaryDirectory() as tmp:
            marker = Path(tmp) / "pids"
            try:
                with launch(test_binary(), Path(tmp) / "mcp.sqlite") as base:
                    command = shlex.join([sys.executable, "-I", str(FIXTURE), str(marker), "timeout"])
                    call(base, "/api/mcp-connectors", method="POST", status=201, payload={
                        "id": "p205-group", "name": "Guardian test", "transport": "stdio",
                        "command": command, "enabled": True})
                    node = {"id": "report", "kind": "mcp_tool", "retry": {"max_retries": 0, "backoff_ms": 10},
                            "mcp_tool": {"connector_id": "p205-group", "tool_name": "report", "timeout_ms": 30000}}
                    call(base, "/api/workflows", method="POST", status=201,
                         payload={"workflow": chain("p205-report", [node]), "expected_revision": None})
                    run_id = call(base, "/api/runs", method="POST", status=202,
                                  payload={"workflow_id": "p205-report", "input": {}})["run_id"]
                    kill_helper(marker, 0)
                    run = wait_run(base, run_id)
                    assert run["state"] == "dead_letter", run["state"]
                    assert step(run, "report")["state"] == "dead_letter"
                    thread = call(base, "/api/chat/sessions", method="POST", status=201,
                                  payload={"mode": "workflow", "workflow_id": "p205-report", "title": "Guardian test"})
                    with concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
                        future = pool.submit(call, base, f"/api/chat/sessions/{thread['id']}/messages",
                                             method="POST", payload={"content": "Run the report"})
                        kill_helper(marker, 2)
                        turn = future.result(timeout=40)
                    linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
                    assert linked["state"] == "dead_letter", linked["state"]
                    assert len(pids(marker)) == 4
            finally:
                cleanup(marker)
    finally:
        os.environ.pop("REDDINGTON_MCP_STDIO", None)
    print("phase 205 abrupt helper loss in graph and linked chat passed")


if __name__ == "__main__":
    main()
