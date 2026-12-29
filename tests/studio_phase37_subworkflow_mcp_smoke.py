"""Exercise real subworkflow child runs and real MCP tools/call over HTTP and stdio."""

import json
import os
import sqlite3
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

TOKEN = "phase37-mcp-bearer-value"
SEEN = {"auth": [], "calls": [], "sessions": []}


class Handler(BaseHTTPRequestHandler):
    """OpenAI-compatible chat stub at /v1 and a streamable-HTTP MCP server at /mcp."""

    def log_message(self, format, *args):
        return

    def send_json(self, payload, headers=()):
        body = json.dumps(payload).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        for name, value in headers:
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        if self.path.startswith("/v1"):
            prompt = json.dumps(request.get("messages"))
            self.send_json({"choices": [{"message": {"role": "assistant", "content": f"child model saw {len(prompt)} bytes"}}]})
            return
        SEEN["auth"].append(self.headers.get("Authorization"))
        method = request.get("method")
        if "id" not in request:
            self.send_response(202)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if method == "initialize":
            self.send_json({"jsonrpc": "2.0", "id": request["id"], "result": {
                "protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": "http-demo", "version": "9"}}}, [("Mcp-Session-Id", "session-37")])
            return
        SEEN["sessions"].append(self.headers.get("Mcp-Session-Id"))
        if method == "tools/list":
            result = {"tools": [
                {"name": "lookup", "description": "Look a topic up", "inputSchema": {"type": "object"}},
                {"name": "explode", "description": "Always fails", "inputSchema": {"type": "object"}},
                {"name": "stall", "description": "Never answers in time", "inputSchema": {"type": "object"}}]}
        elif method == "tools/call":
            params = request["params"]
            SEEN["calls"].append(params)
            if params["name"] == "stall":
                time.sleep(3)
                return
            if params["name"] == "explode":
                result = {"content": [{"type": "text", "text": "tool exploded"}], "isError": True}
            else:
                topic = params["arguments"].get("topic")
                result = {"content": [{"type": "text", "text": f"facts about {topic}"}],
                          "structuredContent": {"topic": topic, "limit": params["arguments"].get("limit")},
                          "isError": False}
        else:
            self.send_json({"jsonrpc": "2.0", "id": request["id"], "error": {"code": -32601, "message": "unknown"}})
            return
        # Answer tools/call as an SSE stream to cover the streamable transport.
        if method == "tools/call":
            body = f"event: message\ndata: {json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result})}\n\n".encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        self.send_json({"jsonrpc": "2.0", "id": request["id"], "result": result})


def call(base, path, *, method="GET", payload=None, status=200):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=30)
    except HTTPError as error:
        response = error
    with response:
        raw = response.read()
        assert response.status == status, (path, response.status, status, raw)
        return json.loads(raw) if raw else None


def publish(base, workflow):
    return call(base, "/api/workflows", method="POST", status=201,
                payload={"expected_revision": None, "workflow": workflow})


def start(base, workflow_id, payload):
    return call(base, "/api/runs", method="POST", status=202,
                payload={"workflow_id": workflow_id, "input": payload})["run_id"]


def wait_run(base, run_id, states=("succeeded", "dead_letter", "cancelled"), timeout=30):
    deadline = time.time() + timeout
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in states:
            return run
        time.sleep(0.05)
    raise AssertionError(f"run {run_id} did not settle: {run}")


def steps(run):
    return {step["node_id"]: step for step in run["steps"]}


def flow(workflow_id, nodes, edges):
    return {"schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
            "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}}, *nodes],
            "edges": [{"from": a, "from_port": "main", "to": b, "to_port": "main"} for a, b in edges]}


def mcp_node(node_id, connector, tool=None, **extra):
    binding = {"connector_id": connector, **({"tool_name": tool} if tool else {}), **extra}
    return {"id": node_id, "kind": "mcp_tool", "mcp_tool": binding}


def main():
    binary = test_binary()
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    mock_base = f"http://127.0.0.1:{mock.server_address[1]}"
    stdio_server = Path(__file__).parent / "fixtures" / "mcp_stdio_echo.py"
    os.environ.update({"REDDINGTON_MCP_STDIO": "1", "PHASE37_MCP_TOKEN": TOKEN, "PHASE37_STDIO_TOKEN": TOKEN})
    try:
        with TemporaryDirectory() as tmp, launch(binary, Path(tmp) / "phase37.sqlite") as base:
            call(base, "/api/model-providers", method="POST", status=201, payload={
                "id": "phase37-model", "name": "phase37", "kind": "openai_compatible",
                "classification": "standard", "locality": "local", "model_id": "child-standard",
                "base_url": f"{mock_base}/v1", "enabled": True})
            call(base, "/api/mcp-connectors", method="POST", status=201, payload={
                "id": "phase37-http", "name": "HTTP demo", "transport": "http",
                "endpoint": f"{mock_base}/mcp", "api_key_env": "PHASE37_MCP_TOKEN", "tags": [], "enabled": True})
            call(base, "/api/mcp-connectors", method="POST", status=201, payload={
                "id": "phase37-stdio", "name": "Stdio echo", "transport": "stdio",
                "command": f"{sys.executable} {stdio_server}", "api_key_env": "PHASE37_STDIO_TOKEN",
                "tags": [], "enabled": True})

            # Live tools/list discovery for the node editor, over both transports.
            found = call(base, "/api/mcp-connectors/phase37-http/tools", method="POST", payload={})
            assert [tool["name"] for tool in found["tools"]] == ["lookup", "explode", "stall"], found
            assert found["server"]["name"] == "http-demo", found
            assert TOKEN not in json.dumps(found), found
            found = call(base, "/api/mcp-connectors/phase37-stdio/tools", method="POST", payload={})
            assert found["tools"][0]["name"] == "shout", found

            # mcp_tool really calls tools/call: bearer from env, session header, templated arguments.
            publish(base, flow("phase37-mcp", [
                mcp_node("lookup", "phase37-http", "lookup",
                         arguments={"topic": "{{input.topic}}"}, arguments_path=["options"]),
                mcp_node("shout", "phase37-stdio", "shout", arguments={"text": "{{input.mcp_text}}"}),
                mcp_node("soft", "phase37-http", "explode"),
                mcp_node("list", "phase37-stdio"),
            ], [("start", "lookup"), ("lookup", "shout"), ("shout", "soft"), ("soft", "list")]))
            run = wait_run(base, start(base, "phase37-mcp", {"topic": "rust", "options": {"limit": 2}}))
            assert run["state"] == "succeeded", run
            done = steps(run)
            lookup = done["lookup"]["output"]
            assert lookup["mcp_status"] == "called" and lookup["mcp_text"] == "facts about rust", lookup
            assert lookup["mcp_structured"] == {"topic": "rust", "limit": 2}, lookup
            assert lookup["mcp_arguments"] == {"topic": "rust", "limit": 2}, lookup
            assert lookup["mcp_server"]["name"] == "http-demo" and lookup["mcp_is_error"] is False, lookup
            shout = done["shout"]["output"]
            assert shout["mcp_text"] == "FACTS ABOUT RUST", shout
            assert shout["mcp_structured"] == {"length": 16, "authorized": True}, shout
            soft = done["soft"]["output"]
            assert soft["mcp_is_error"] is True and soft["mcp_text"] == "tool exploded", soft
            assert done["list"]["output"]["mcp_tools"][0]["name"] == "shout", done["list"]
            assert set(SEEN["auth"]) == {f"Bearer {TOKEN}"}, SEEN["auth"]
            assert set(SEEN["sessions"]) == {"session-37"}, SEEN["sessions"]
            assert SEEN["calls"][0] == {"name": "lookup", "arguments": {"limit": 2, "topic": "rust"}}, SEEN["calls"]
            assert TOKEN not in json.dumps(run), "secret leaked into the run view"

            # Tool errors and timeouts dead-letter the run when the node asks for it.
            publish(base, flow("phase37-mcp-strict", [mcp_node("strict", "phase37-http", "explode", fail_on_error=True)],
                               [("start", "strict")]))
            strict = wait_run(base, start(base, "phase37-mcp-strict", {}))
            assert strict["state"] == "dead_letter" and steps(strict)["strict"]["failure"] == "invalid_output", strict
            publish(base, flow("phase37-mcp-stall", [mcp_node("stall", "phase37-http", "stall", timeout_ms=400)],
                               [("start", "stall")]))
            began = time.monotonic()
            previous_calls = len(SEEN["calls"])
            stalled = wait_run(base, start(base, "phase37-mcp-stall", {}))
            failed = steps(stalled)["stall"]
            assert stalled["state"] == "dead_letter" and failed["attempt"] == 1, stalled
            assert failed["failure"].startswith("stopped: operator reconciliation required"), stalled
            assert len(SEEN["calls"]) == previous_calls + 1
            assert time.monotonic() - began < 20, "MCP timeout was not enforced"

            # Plan mode never reaches the MCP server.
            calls = len(SEEN["calls"])
            planned = flow("phase37-mcp-plan", [mcp_node("lookup", "phase37-http", "lookup")], [("start", "lookup")])
            planned["permission_mode"] = "plan"
            publish(base, planned)
            plan = call(base, "/api/workflows/phase37-mcp-plan/plan", method="POST", payload={})
            assert plan["dry_run"] is True and len(SEEN["calls"]) == calls, plan

            # Subworkflow: the child is a real run whose llm and mcp_tool nodes really execute.
            publish(base, flow("phase37-child", [
                {"id": "think", "kind": "llm", "model": {"provider_id": "phase37-model", "prompt": "Summarise {{input.topic}}."}},
                mcp_node("lookup", "phase37-http", "lookup", arguments={"topic": "{{input.topic}}"}),
            ], [("start", "think"), ("think", "lookup")]))
            publish(base, flow("phase37-parent", [
                {"id": "call", "kind": "subworkflow", "subworkflow": {
                    "workflow_id": "phase37-child", "input_map": {"topic": ["subject"]}, "max_depth": 2}},
                {"id": "after", "kind": "set", "fields": {"wrapped": "yes"}},
            ], [("start", "call"), ("call", "after")]))
            parent = wait_run(base, start(base, "phase37-parent", {"subject": "tokio"}))
            assert parent["state"] == "succeeded", parent
            after = steps(parent)["after"]["output"]
            assert after["reply"].startswith("child model saw "), after
            assert after["reply"] != "subworkflow local reply", after
            assert after["mcp_text"] == "facts about tokio" and after["subject"] == "tokio", after
            trace = parent["subworkflow_traces"][0]
            assert trace["status"] == "succeeded" and trace["depth"] == 1, trace
            assert [step["id"] for step in trace["steps"]] == ["lookup", "start", "think"], trace
            child = call(base, f"/api/runs/{trace['child_run_id']}")
            assert child["workflow_id"] == "phase37-child" and child["state"] == "succeeded", child
            assert child["input"] == {"topic": "tokio"}, child
            assert after["subworkflow_run_id"] == child["id"], after

            # human_input inside a child pauses the child; answering it resumes the parent.
            publish(base, flow("phase37-ask", [{"id": "ask", "kind": "human_input", "human_input": {
                "title": "Approve the child?", "instructions": "Answer to continue.",
                "fields": [{"key": "approved", "label": "Approved"}]}}], [("start", "ask")]))
            publish(base, flow("phase37-ask-parent", [
                {"id": "call", "kind": "subworkflow", "subworkflow": {"workflow_id": "phase37-ask", "max_depth": 2}},
            ], [("start", "call")]))
            asking = start(base, "phase37-ask-parent", {})
            deadline = time.time() + 15
            task = None
            while task is None and time.time() < deadline:
                pending = call(base, "/api/human-tasks?status=pending")
                tasks = pending["tasks"] if isinstance(pending, dict) else pending
                task = next((item for item in tasks if item.get("title") == "Approve the child?"), None)
                time.sleep(0.05)
            assert task is not None, "child human task never appeared"
            assert call(base, f"/api/runs/{asking}")["state"] == "running"
            call(base, f"/api/human-tasks/{task['id']}/respond", method="POST", payload={"decision": "approve", "values": {"approved": "yes"}})
            answered = wait_run(base, asking)
            assert answered["state"] == "succeeded", answered
            assert "yes" in json.dumps(steps(answered)["call"]["output"]), answered
            assert steps(answered)["call"]["output"]["decision"] == "approve", answered

            # A failing child fails the parent step; cancelling the parent cancels the child.
            publish(base, flow("phase37-bad-parent", [
                {"id": "call", "kind": "subworkflow", "subworkflow": {"workflow_id": "phase37-mcp-strict", "max_depth": 2}},
            ], [("start", "call")]))
            bad = wait_run(base, start(base, "phase37-bad-parent", {}))
            assert bad["state"] == "dead_letter" and bad["subworkflow_traces"][0]["status"] == "failed", bad
            waiting = start(base, "phase37-ask-parent", {})
            deadline = time.time() + 15
            child_id = None
            while child_id is None and time.time() < deadline:
                pending = call(base, "/api/human-tasks?status=pending")
                tasks = pending["tasks"] if isinstance(pending, dict) else pending
                child_id = next((item["run_id"] for item in tasks if item.get("title") == "Approve the child?"), None)
                time.sleep(0.05)
            assert child_id is not None, "child run never paused"
            call(base, f"/api/runs/{waiting}/cancel", method="POST", payload={})
            assert wait_run(base, child_id)["state"] == "cancelled"

            # Cycles are refused instead of recursing.
            publish(base, flow("phase37-loop-a", [
                {"id": "call", "kind": "subworkflow", "subworkflow": {"workflow_id": "phase37-loop-b", "max_depth": 8}},
            ], [("start", "call")]))
            publish(base, flow("phase37-loop-b", [
                {"id": "call", "kind": "subworkflow", "subworkflow": {"workflow_id": "phase37-loop-a", "max_depth": 8}},
            ], [("start", "call")]))
            assert wait_run(base, start(base, "phase37-loop-a", {}))["state"] == "dead_letter"

            version = sqlite3.connect(Path(tmp) / "phase37.sqlite").execute("PRAGMA user_version").fetchone()[0]
            assert version == 72, version
    finally:
        mock.shutdown()
    print(json.dumps({"studio_phase37_subworkflow_mcp": "passed"}))


if __name__ == "__main__":
    main()
