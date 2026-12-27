"""Attempt-local agent task list in visual workflows and linked chat."""
import json
import re
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase38_hermes_agent_smoke import agent_flow, call, tool
from studio_phase60_stop_and_respond_smoke import run_to_end, save, step

TASKS = [{"id": "read", "title": "Read the report", "status": "in_progress"},
         {"id": "write", "title": "Write observations", "status": "pending"}]
DONE = [{"id": "read", "title": "Read the report", "status": "completed"},
        {"id": "write", "title": "Write observations", "status": "in_progress"}]


class Model(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        prompt = next(m["content"] for m in req["messages"] if m["role"] == "user")
        if not isinstance(prompt, str):
            prompt = json.dumps(prompt)
        lines = re.findall(r"^\[\d+\] .+$", prompt, re.MULTILINE)
        stage = len(lines)
        result = None
        if lines:
            status, payload = lines[-1].split(" -> ", 1)[1].split(" ", 1)
            result = json.loads(payload)
        if stage == 0:
            reply = tool("todo_list")
        elif stage == 1:
            assert status == "ok" and result["items"] == [], result
            reply = tool("todo_write", items=TASKS)
        elif stage == 2:
            assert status == "ok" and result["items"] == TASKS, result
            reply = tool("todo_write", items=[TASKS[0], TASKS[0]])
        elif stage == 3:
            assert status == "error", result
            reply = tool("todo_list")
        elif stage == 4:
            assert status == "ok" and result["items"] == TASKS, result
            reply = tool("todo_write", items=DONE)
        else:
            assert stage == 5 and status == "ok" and result["items"] == DONE, result
            assert result["scope"] == "attempt" and result["source"] == "agent_reported", result
            reply = "todo list reviewed"
        body = json.dumps({"choices": [{"message": {"role": "assistant", "content": reply}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def verify_trace(base, run_id):
    trace = call(base, f"/api/runs/{run_id}/agent-steps?node_id=worker")["steps"]
    called = [item for item in trace if item["output_summary_json"].get("invoked") is True]
    assert [item["tool_name"] for item in called] == [
        "todo_list", "todo_write", "todo_write", "todo_list", "todo_write"], trace
    summaries = [item["output_summary_json"] for item in called]
    assert summaries[0]["result"]["items"] == []
    assert not summaries[2]["ok"]
    assert summaries[3]["result"]["items"] == TASKS
    assert summaries[4]["result"]["items"] == DONE
    assert summaries[4]["result"]["source"] == "agent_reported"


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as tmp, launch(test_binary(), Path(tmp) / "todo.sqlite") as base:
            call(base, "/api/model-providers", method="POST", status=201, payload={
                "id": "phase38-model", "name": "todo stand-in", "kind": "openai_compatible",
                "classification": "standard", "locality": "local", "model_id": "scripted",
                "base_url": f"http://127.0.0.1:{mock.server_address[1]}/v1", "enabled": True})
            catalog = {item["id"]: item for item in call(base, "/api/agent-tools")["tools"]}
            assert catalog["todo_list"]["effect"] == "read" and catalog["todo_write"]["effect"] == "write"
            workflow = agent_flow("p112-todo", "todo", ["todo_list", "todo_write"])
            save(base, workflow)
            for _ in range(2):
                run = run_to_end(base, workflow["id"], {})
                assert run["state"] == "succeeded", run
                assert step(run, "worker")["output"]["reply"] == "todo list reviewed"
                verify_trace(base, run["id"])
            chat = call(base, "/api/chat/sessions", method="POST", status=201,
                        payload={"mode": "workflow", "workflow_id": workflow["id"], "title": "Todo"})
            turn = call(base, f"/api/chat/sessions/{chat['id']}/messages", method="POST",
                        payload={"content": "Review the report"})
            assistant = turn["assistant"]
            assert "todo list reviewed" in assistant["content"] and assistant["run_id"], turn
            verify_trace(base, assistant["run_id"])
    finally:
        mock.shutdown()


if __name__ == "__main__":
    main()
