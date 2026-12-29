"""Kill a worker after a local MCP effect and verify the next lease fences it."""

from concurrent.futures import ThreadPoolExecutor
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
def fixture(continuation=None, write_path=None):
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
                if type(self).count and continuation:
                    answer = "Unverified success."
                    if write_path and type(self).model_calls == 2:
                        answer = json.dumps({
                            "tool": "fs_write", "arguments": {
                                "path": write_path, "content": "Unexpected second effect.",
                            },
                        })
                elif "Tool results so far" in prompt:
                    answer = "Counted."
                else:
                    answer = json.dumps({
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
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"dead_letter", "succeeded"}:
            return run
        time.sleep(0.04)
    raise AssertionError("recovered run did not settle")


def receipts(database):
    with sqlite3.connect(database) as sqlite:
        return sqlite.execute(
            """SELECT operation_id,workspace_id,workflow_id,revision,agent_id,tool,
                      connector_ref,tool_ref,state FROM mcp_effect_receipts"""
        ).fetchall()


def setup(base, endpoint, agent=True, with_file_tool=False):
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
        if with_file_tool:
            node["agent"]["allowed_tools"].append("fs_write")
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
                    "default", flow, 1, "worker" if agent else None, "mcp_call",
                    "local-counter", "increment", "started"), before
            os.kill(pid, signal.SIGKILL)
        release.set()
        expire_lease(database, run_id)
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


def expire_lease(database, run_id, pause_pid=None):
    # The crash is real. Advancing the persisted deadline only avoids
    # waiting the full lease in the smoke test.
    with sqlite3.connect(database) as sqlite:
        sqlite.execute("BEGIN IMMEDIATE")
        if pause_pid is not None:
            # Own the SQLite writer lock before pausing the worker. Otherwise
            # it can be frozen while its heartbeat holds that same lock.
            os.kill(pause_pid, signal.SIGSTOP)
            deadline = time.monotonic() + 5
            while True:
                stopped, status = os.waitpid(pause_pid, os.WUNTRACED | os.WNOHANG)
                if stopped:
                    assert os.WIFSTOPPED(status), "worker exited instead of stopping"
                    break
                assert time.monotonic() < deadline, "worker did not stop under the SQLite lock"
                time.sleep(0.01)
        updated = sqlite.execute(
            "UPDATE steps SET deadline_ms=0 WHERE run_id=? AND node_id='worker' AND state='leased'",
            (run_id,),
        )
        assert updated.rowcount == 1


def ambiguous_agent_call(database, scratch, scenario, continuation, review_baseline=False):
    filename = f"{scenario}-{continuation}.txt" if continuation == "write" else None
    unexpected_file = scratch / filename if filename else None
    with fixture(continuation, filename) as (counter, endpoint, reached, release):
        with launch(test_binary(), database, include_pid=True) as (base, pid):
            flow = setup(base, endpoint, with_file_tool=bool(filename))
            run_id = call(base, "/api/runs", method="POST", status=202,
                          payload={"workflow_id": flow, "input": {}})["run_id"]
            assert reached.wait(15), "MCP fixture was never invoked"
            if scenario == "crash":
                os.kill(pid, signal.SIGKILL)
            else:
                # Keep the reply outstanding through the real MCP timeout.
                result = run_ends(base, run_id)
        if scenario == "crash":
            release.set()
            expire_lease(database, run_id)
            with launch(test_binary(), database) as base:
                result = run_ends(base, run_id)
        assert counter.count == 1
        wrote = bool(unexpected_file and unexpected_file.exists())
        if review_baseline:
            assert result["state"] == "succeeded" and counter.model_calls > 1, result
            assert wrote == bool(filename), result
        else:
            rows = receipts(database)
            assert len(rows) == 1 and rows[0][-3:] == (
                "local-counter", "increment", "indeterminate"), rows
            failed = next(step for step in result["steps"] if step["node_id"] == "worker")
            assert rows[0][0] in failed["failure"] and "operator reconciliation required" in failed["failure"], result
            assert result["state"] == "dead_letter" and result["output"] == {}, result
            assert counter.model_calls == 1 and not wrote, result
        return {"ambiguous_agent_call": scenario, "proposed_followup": continuation,
                "state": result["state"], "model_calls": counter.model_calls, "wrote": wrote}


def check_ambiguous_agent_calls(root, review_baseline):
    scratch = root / "agent-workspace"
    scratch.mkdir()
    os.environ["REDDINGTON_AGENT_WORKSPACE"] = str(scratch)
    with ThreadPoolExecutor(max_workers=2) as pool:
        pending = [
            pool.submit(ambiguous_agent_call, root / f"{event}-{turn}.sqlite",
                        scratch, event, turn, review_baseline)
            for event in ("crash", "timeout") for turn in ("final", "write")
        ]
        for result in pending:
            print(json.dumps(result.result()))
    if not review_baseline:
        late_worker_reply(root, scratch)


def late_worker_reply(root, scratch):
    database = root / "late-reply.sqlite"
    filename = "late-worker-write.txt"
    log = root / "original-worker.log"
    binary = test_binary()
    with fixture("write", filename) as (counter, endpoint, reached, release):
        with launch(binary, database, worker_mode="external") as base, log.open("w") as stderr:
            with launch(binary, database, command=("worker",), worker_mode="external",
                        include_pid=True, stderr=stderr) as (_, pid):
                flow = setup(base, endpoint, with_file_tool=True)
                run_id = call(base, "/api/runs", method="POST", status=202,
                              payload={"workflow_id": flow, "input": {}})["run_id"]
                assert reached.wait(15), "original worker did not dispatch the effect"
                try:
                    expire_lease(database, run_id, pause_pid=pid)
                    with launch(binary, database, command=("worker",), worker_mode="external"):
                        run = run_ends(base, run_id)
                        assert run["state"] == "dead_letter", run
                        assert receipts(database)[0][-1] == "indeterminate"
                finally:
                    release.set()
                    os.kill(pid, signal.SIGCONT)
                # Wait for the original worker to handle the reply and try to
                # settle its now-stale step, rather than sampling right after resume.
                deadline = time.monotonic() + 8
                marker = "worker could not settle an incomplete agent tool loop"
                while time.monotonic() < deadline and marker not in log.read_text():
                    assert counter.model_calls == 1, "expired worker asked the model again"
                    time.sleep(0.03)
                assert marker in log.read_text(), "expired worker did not settle"
                assert receipts(database)[0][-1] == "acknowledged"
                assert counter.count == 1 and counter.model_calls == 1
                assert not (scratch / filename).exists()
    print(json.dumps({"late_worker_reply": "passed", "model_calls": 1, "wrote": False}))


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
        if "--review-baseline" in sys.argv:
            check_ambiguous_agent_calls(root, True)
        else:
            print(json.dumps(exercise(root / "receipts.sqlite", baseline)))
            if not baseline:
                print(json.dumps(exercise(root / "workflow.sqlite", agent=False)))
                linked_chat(root / "chat.sqlite")
                print(json.dumps({"studio_phase201_mcp_effect_linked_chat": "passed"}))
                check_ambiguous_agent_calls(root, False)
