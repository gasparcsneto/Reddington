"""Kill a worker after a local MCP effect and verify the next lease fences it."""

from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import signal
import sqlite3
import sys
from tempfile import TemporaryDirectory
import threading
import time

from server_harness import launch, test_binary
from studio_phase52_run_ceilings_smoke import call, chain, save
from studio_phase183_thread_title_smoke import provider, thread


@contextmanager
def fixture():
    reached = threading.Event()
    release = threading.Event()

    class Local(BaseHTTPRequestHandler):
        count = 0
        model_calls = 0
        input_bytes = 0
        output_bytes = 0

        def log_message(self, *_):
            pass

        def reply(self, payload=None, status=200):
            data = json.dumps(payload).encode() if payload is not None else b""
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            try:
                self.end_headers()
                self.wfile.write(data)
            except (BrokenPipeError, ConnectionResetError):
                pass

        def do_POST(self):
            payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            if self.path != "/mcp":
                type(self).model_calls += 1
                messages = payload["messages"]
                type(self).input_bytes += sum(len(item["content"].encode()) for item in messages)
                prompt = messages[-1]["content"]
                answer = "Counted." if "Tool results so far" in prompt else json.dumps({
                    "tool": "mcp_call", "arguments": {
                        "connector_id": "local-counter", "tool": "increment",
                        "arguments": {"note": "request-data-excluded-from-receipt"},
                    },
                })
                type(self).output_bytes += len(answer.encode())
                self.reply({"choices": [{"message": {"content": answer}}]})
                return
            if "id" not in payload:
                self.reply(status=202)
                return
            method = payload["method"]
            if method == "initialize":
                result = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                          "serverInfo": {"name": "local-fixture", "version": "1"}}
            elif method == "tools/list":
                result = {"tools": [{"name": "increment", "inputSchema": {"type": "object"}}]}
            else:
                assert method == "tools/call" and payload["params"]["name"] == "increment"
                type(self).count += 1
                reached.set()
                release.wait(25)
                result = {"content": [{"type": "text", "text": "Counted."}], "isError": False}
            self.reply({"jsonrpc": "2.0", "id": payload["id"], "result": result})

    server = ThreadingHTTPServer(("127.0.0.1", 0), Local)
    worker = threading.Thread(target=server.serve_forever, daemon=True)
    worker.start()
    try:
        yield Local, f"http://127.0.0.1:{server.server_port}", reached, release
    finally:
        release.set()
        server.shutdown()
        worker.join()
        server.server_close()


def run_ends(base, run_id):
    deadline = time.monotonic() + 18
    while time.monotonic() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"dead_letter", "succeeded"}:
            return run
        time.sleep(0.04)
    raise AssertionError("recovered run did not settle")


def receipts(database):
    with sqlite3.connect(database) as sqlite:
        return sqlite.execute(
            "SELECT operation_id,workspace_id,workflow_id,revision,agent_id,tool,state FROM mcp_effect_receipts"
        ).fetchall()


def setup(base, endpoint, agent=True):
    flow = "durable-mcp"
    call(base, "/api/mcp-connectors", method="POST", status=201, payload={
        "id": "local-counter", "name": "Local counter", "transport": "http",
        "endpoint": endpoint + "/mcp", "tags": [], "enabled": True,
    })
    if agent:
        provider(base, "effects-fixture", endpoint + "/v1")
        node = {"id": "worker", "kind": "agent", "agent": {
            "provider_id": "effects-fixture", "harness": "openai_compatible",
            "prompt": "Count exactly once in the fixture.", "allowed_tools": ["mcp_call"],
        }}
    else:
        node = {"id": "worker", "kind": "mcp_tool", "mcp_tool": {
            "connector_id": "local-counter", "tool_name": "increment",
        }}
    save(base, chain(flow, [node]))
    return flow


def exercise(database, baseline=False, agent=True):
    with fixture() as (counter, endpoint, reached, release):
        with launch(test_binary(), database, include_pid=True) as (base, pid):
            flow = setup(base, endpoint, agent=agent)
            run_id = call(base, "/api/runs", method="POST", status=202,
                          payload={"workflow_id": flow, "input": {}})["run_id"]
            assert reached.wait(15), "the fake MCP endpoint was never invoked"
            assert counter.count == 1
            if not baseline:
                before = receipts(database)
                assert len(before) == 1 and before[0][1:] == (
                    "default", flow, 1, "worker" if agent else None, "mcp_call", "started"), before
            os.kill(pid, signal.SIGKILL)
        release.set()
        # The crash is real. Advancing the persisted deadline only avoids
        # waiting the full lease in the smoke test.
        with sqlite3.connect(database) as sqlite:
            updated = sqlite.execute(
                "UPDATE steps SET deadline_ms=0 WHERE run_id=? AND node_id='worker' AND state='leased'",
                (run_id,),
            )
            assert updated.rowcount == 1
        started = time.monotonic()
        with launch(test_binary(), database) as base:
            result = run_ends(base, run_id)
        recovery_ms = round(1000 * (time.monotonic() - started), 1)
        if baseline:
            assert result["state"] == "succeeded" and counter.count == 2, (result["state"], counter.count)
        else:
            assert result["state"] == "dead_letter" and counter.count == 1, (result["state"], counter.count)
            after = receipts(database)
            assert after == [(*before[0][:-1], "indeterminate")], after
            assert "operator reconciliation required" in json.dumps(result["steps"])
            with sqlite3.connect(database) as sqlite:
                fields = {row[1] for row in sqlite.execute("PRAGMA table_info(mcp_effect_receipts)")}
                assert not {"input", "arguments", "secret", "result_payload"} & fields
        return {"scenario": "crash-after-synthetic-effect", "baseline": baseline,
                "origin": "agent" if agent else "workflow",
                "effect_dispatches": counter.count, "model_calls": counter.model_calls,
                "input_bytes": counter.input_bytes, "output_bytes": counter.output_bytes,
                "recovery_ms": recovery_ms, "state": result["state"]}


def linked_chat(database):
    with fixture() as (counter, endpoint, _, release), launch(test_binary(), database) as base:
        flow = setup(base, endpoint)
        release.set()
        session = thread(base, mode="workflow", workflow_id=flow, provider_id=None)
        reply = call(base, f"/api/chat/sessions/{session}/messages", method="POST",
                     payload={"content": "Invoke the saved workflow."})
        assert reply["assistant"]["content"] == "Counted."
        rows = receipts(database)
        assert counter.count == 1 and len(rows) == 1 and rows[0][-1] == "acknowledged"


if __name__ == "__main__":
    with TemporaryDirectory() as folder:
        root = Path(folder)
        baseline = "--baseline" in sys.argv
        print(json.dumps(exercise(root / "receipts.sqlite", baseline)))
        if not baseline:
            print(json.dumps(exercise(root / "workflow.sqlite", agent=False)))
            linked_chat(root / "chat.sqlite")
            print(json.dumps({"studio_phase201_mcp_effect_linked_chat": "passed"}))
