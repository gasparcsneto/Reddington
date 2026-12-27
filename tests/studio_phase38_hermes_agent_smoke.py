"""Exercise the agent tool loop: files, shell, web, MCP, memory, and skill versions."""

import json
import os
import re
import sqlite3
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

SECRET = "sk-phase38secretvalue0123456789abcd"
SEEN = {"system": [], "prompts": []}


def tool(tool_id, /, **arguments):
    return json.dumps({"tool": tool_id, "arguments": arguments})


SCRIPTS = {
    "files": [
        tool("fs_write", path="notes/plan.txt", content="ship the tool loop"),
        "```json\n" + tool("fs_read", path="notes/plan.txt") + "\n```",
        tool("fs_list", path="notes"),
        tool("fs_read", path="../outside.txt"),
        "files done",
    ],
    "shell": [tool("shell_run", command="echo hello-$((40+2)) > out.txt; cat out.txt; echo \"key=${PHASE38_HOST_SECRET:-unset}\""), "shell done"],
    "remember": [
        tool("memory_write", key="tone", value="always answer in haiku"),
        tool("memory_write", key="leak", value=SECRET),
        tool("memory_search", query="haiku"),
        "memory saved",
    ],
    "forget": [tool("memory_delete", key="tone"), tool("memory_read", key="tone"), "memory cleared"],
    "skills": [
        tool("skill_create", id="phase38-brief", name="Brief", description="Write briefs", prompt_template="Write a brief."),
        tool("skill_update", id="phase38-brief", prompt_template="Write a SHORT brief.", note="tighter"),
        tool("skill_rollback", id="phase38-brief", version=1),
        tool("skill_read", id="phase38-brief"),
        "skills done",
    ],
    "reach": [
        tool("mcp_list", connector_id="phase38-mcp"),
        tool("mcp_call", connector_id="phase38-mcp", tool="lookup", arguments={"topic": "agents"}),
        tool("web_fetch", url="{base}/page", mode="text"),
        "reach done",
    ],
    "spin": [tool("fs_list", path=".")] * 40,
    "denied": [tool("shell_run", command="id"), tool("fs_write", path="nope.txt", content="x"), "denied done"],
}


class Handler(BaseHTTPRequestHandler):
    """Scripted OpenAI-compatible model, an MCP server at /mcp and a page at /page."""

    def log_message(self, format, *args):
        return

    def send_body(self, body, content_type="application/json"):
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.send_body(b"<html><head><title>Agents</title></head><body><p>Tool loops are real.</p></body></html>",
                       "text/html")

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        if self.path.startswith("/mcp"):
            if "id" not in request:
                self.send_response(202)
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            method = request["method"]
            if method == "initialize":
                result = {"protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": {"name": "p38", "version": "1"}}
            elif method == "tools/list":
                result = {"tools": [{"name": "lookup", "description": "Look up", "inputSchema": {"type": "object"}}]}
            else:
                topic = request["params"]["arguments"].get("topic")
                result = {"content": [{"type": "text", "text": f"mcp facts about {topic}"}], "isError": False}
            self.send_body(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}).encode())
            return
        messages = request["messages"]
        system = next((m["content"] for m in messages if m["role"] == "system"), "")
        user = next(m["content"] for m in messages if m["role"] == "user")
        user = user if isinstance(user, str) else json.dumps(user)
        SEEN["system"].append(system)
        SEEN["prompts"].append(user)
        scenario = re.search(r"SCENARIO (\w+)", user)
        if scenario and scenario.group(1) == "recall":
            reply = "recalled: " + ("yes" if "tone: always answer in haiku" in system else "no")
        elif scenario and scenario.group(1) in SCRIPTS:
            done = len(re.findall(r"^\[\d+\] ", user, re.M))
            script = SCRIPTS[scenario.group(1)]
            reply = script[min(done, len(script) - 1)].replace("{base}", f"http://127.0.0.1:{self.server.server_address[1]}")
        else:
            reply = "plain answer"
        self.send_body(json.dumps({"choices": [{"message": {"role": "assistant", "content": reply}}]}).encode())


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


def agent_flow(workflow_id, scenario, tools, mode="full_access", **extra):
    return {
        "schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": mode,
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "worker", "kind": "agent", "agent": {
                "provider_id": "phase38-model", "harness": "openai_compatible",
                "prompt": f"SCENARIO {scenario}", "output_field": "reply",
                "allowed_tools": tools, **extra}},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "worker", "to_port": "main"}],
    }


def run_agent(base, workflow_id, scenario, tools, mode="full_access", expected_state="succeeded", **extra):
    call(base, "/api/workflows", method="POST", status=201, payload={
        "expected_revision": None, "workflow": agent_flow(workflow_id, scenario, tools, mode, **extra)})
    run_id = call(base, "/api/runs", method="POST", status=202,
                  payload={"workflow_id": workflow_id, "input": {}})["run_id"]
    deadline = time.time() + 40
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
            break
        time.sleep(0.05)
    assert run["state"] == expected_state, run
    output = next(step for step in run["steps"] if step["node_id"] == "worker").get("output")
    trace = call(base, f"/api/runs/{run_id}/agent-steps?node_id=worker")["steps"]
    invoked = [step for step in trace if step["output_summary_json"].get("invoked") is True]
    assert SECRET not in json.dumps([run, trace]), "secret leaked into the run or its trace"
    return output, invoked, trace


def main():
    binary = test_binary()
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    mock_base = f"http://127.0.0.1:{mock.server_address[1]}"
    try:
        with TemporaryDirectory() as tmp:
            workspace = Path(tmp) / "agent-workspace"
            workspace.mkdir()
            (Path(tmp) / "outside.txt").write_text("must stay unreadable")
            os.environ.update({
                "REDDINGTON_AGENT_WORKSPACE": str(workspace), "REDDINGTON_AGENT_SHELL": "1",
                "REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT": "1", "PHASE38_HOST_SECRET": SECRET})
            with launch(binary, Path(tmp) / "phase38.sqlite") as base:
                call(base, "/api/model-providers", method="POST", status=201, payload={
                    "id": "phase38-model", "name": "phase38", "kind": "openai_compatible",
                    "classification": "standard", "locality": "local", "model_id": "scripted",
                    "base_url": f"{mock_base}/v1", "enabled": True})
                call(base, "/api/mcp-connectors", method="POST", status=201, payload={
                    "id": "phase38-mcp", "name": "P38", "transport": "http",
                    "endpoint": f"{mock_base}/mcp", "tags": [], "enabled": True})

                catalog = call(base, "/api/agent-tools")
                ids = {item["id"] for item in catalog["tools"]}
                assert {"fs_read", "fs_write", "fs_list", "shell_run", "web_fetch", "mcp_call",
                        "memory_read", "memory_write", "memory_search", "memory_delete",
                        "skill_create", "skill_update", "skill_rollback"} <= ids, catalog
                assert catalog["workspace_configured"] and catalog["shell_enabled"], catalog

                # Files: real writes and reads inside the workspace, escapes refused.
                output, invoked, _ = run_agent(base, "p38-files", "files", ["fs_write", "fs_read", "fs_list"])
                assert output["reply"] == "files done", output
                assert [step["tool_name"] for step in invoked] == ["fs_write", "fs_read", "fs_list", "fs_read"], invoked
                assert (workspace / "notes" / "plan.txt").read_text() == "ship the tool loop"
                assert invoked[1]["output_summary_json"]["result"]["content"] == "ship the tool loop", invoked[1]
                assert invoked[1]["input_summary_json"]["arguments"] == {"path": "notes/plan.txt"}, invoked[1]
                assert invoked[2]["output_summary_json"]["result"]["entries"][0]["name"] == "plan.txt", invoked[2]
                escape = invoked[3]
                assert escape["status"] == "error" and escape["output_summary_json"]["ok"] is False, escape
                assert "must stay unreadable" not in json.dumps(invoked), invoked
                assert all(step["step_type"] == "tool_call" for step in invoked), invoked
                assert "[4] fs_read" in SEEN["prompts"][-1], SEEN["prompts"][-1]

                # Shell: runs in the workspace with a cleared environment.
                output, invoked, _ = run_agent(base, "p38-shell", "shell", ["shell_run"])
                result = invoked[0]["output_summary_json"]["result"]
                assert result["exit_code"] == 0 and "hello-42" in result["stdout"], result
                assert "key=unset" in result["stdout"], result
                assert (workspace / "out.txt").read_text().strip() == "hello-42"

                # Outside full_access the shell is refused; unlisted tools are never run.
                # A call that is turned down did not run, and the trace says so.
                output, invoked, trace = run_agent(base, "p38-denied", "denied", ["shell_run"], mode="auto")
                refused = [step["output_summary_json"] for step in trace
                           if step["step_type"] == "tool_call" and "ok" in step["output_summary_json"]]
                assert invoked == [] and len(refused) == 1, (invoked, refused)
                assert refused[0]["invoked"] is False and refused[0]["ok"] is False, refused
                assert "full_access" in refused[0]["result"]["error"], refused
                assert not (workspace / "nope.txt").exists()
                assert "fs_write" in output["reply"], output

                # Memory: written by the agent, injected into a later session, then deleted.
                _, invoked, _ = run_agent(base, "p38-remember", "remember", ["memory_write", "memory_search"])
                assert [step["output_summary_json"]["ok"] for step in invoked] == [True, False, True], invoked
                assert invoked[2]["output_summary_json"]["result"]["memories"][0]["key"] == "tone", invoked
                stored = call(base, "/api/agent-memory?agent_id=worker")["memories"]
                assert [(item["key"], item["value"]) for item in stored] == [("tone", "always answer in haiku")], stored
                output, invoked, _ = run_agent(base, "p38-recall", "recall", ["memory_read"])
                assert output["reply"] == "recalled: yes" and invoked == [], output
                _, invoked, _ = run_agent(base, "p38-forget", "forget", ["memory_delete", "memory_read"])
                assert invoked[0]["output_summary_json"]["result"] == {"deleted": True}, invoked
                assert invoked[1]["output_summary_json"]["result"] == {"found": False}, invoked
                assert call(base, "/api/agent-memory?agent_id=worker")["memories"] == []

                # Skills: created, evolved, and rolled back by the agent, with versions.
                _, invoked, _ = run_agent(base, "p38-skills", "skills",
                                          ["skill_create", "skill_update", "skill_rollback", "skill_read"])
                assert [step["output_summary_json"]["ok"] for step in invoked] == [True] * 4, invoked
                skill = call(base, "/api/studio-skills/phase38-brief")
                assert skill["prompt_template"] == "Write a brief.", skill
                versions = call(base, "/api/studio-skills/phase38-brief/versions")["versions"]
                assert [item["version"] for item in versions] == [3, 2, 1], versions
                assert versions[1]["snapshot"]["prompt_template"] == "Write a SHORT brief.", versions
                assert versions[1]["note"] == "tighter" and versions[0]["author"].startswith("agent:"), versions
                rolled = call(base, "/api/studio-skills/phase38-brief/rollback", method="POST", payload={"version": 2})
                assert rolled["skill"]["prompt_template"] == "Write a SHORT brief.", rolled
                assert rolled["version"]["version"] == 4, rolled
                call(base, "/api/studio-skills/phase38-brief/rollback", method="POST", payload={"version": 99}, status=404)

                # MCP bridge and web fetch.
                _, invoked, _ = run_agent(base, "p38-reach", "reach", ["mcp_list", "mcp_call", "web_fetch"])
                assert [step["step_type"] for step in invoked] == ["mcp_call", "mcp_call", "tool_call"], invoked
                assert invoked[0]["output_summary_json"]["result"]["mcp_tools"][0]["name"] == "lookup", invoked[0]
                assert invoked[1]["output_summary_json"]["result"]["mcp_text"] == "mcp facts about agents", invoked[1]
                assert "Tool loops are real." in json.dumps(invoked[2]["output_summary_json"]["result"]), invoked[2]

                # The loop is bounded.
                output, invoked, trace = run_agent(base, "p38-spin", "spin", ["fs_list"],
                                                    expected_state="dead_letter", max_tool_iterations=2)
                assert len(invoked) == 2 and output is None, (output, invoked)
                assert trace[-1]["step_type"] == "error" and trace[-1]["status"] == "error", trace

                # Agents without tools behave as before: one call, no tool protocol.
                before = len(SEEN["system"])
                output, invoked, trace = run_agent(base, "p38-plain", "none", [])
                assert output["reply"] == "plain answer" and invoked == [], output
                assert len(SEEN["system"]) == before + 1 and SEEN["system"][-1] == "", SEEN["system"][-1]

                call(base, "/api/workflows", method="POST", status=400, payload={"expected_revision": None,
                     "workflow": agent_flow("p38-bad", "spin", ["fs_list"], max_tool_iterations=99)})

            version = sqlite3.connect(Path(tmp) / "phase38.sqlite").execute("PRAGMA user_version").fetchone()[0]
            assert version == 72, version
    finally:
        mock.shutdown()
    print(json.dumps({"studio_phase38_hermes_agent": "passed"}))


if __name__ == "__main__":
    main()
