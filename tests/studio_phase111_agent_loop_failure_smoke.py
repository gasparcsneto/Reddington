"""Agent tool-loop interruption is failure, not a fabricated final answer."""
import json
import threading
from collections import Counter
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase38_hermes_agent_smoke import agent_flow, call, tool
from studio_phase60_stop_and_respond_smoke import run_to_end, save, step

STARTS = Counter()


class Model(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        prompt = next(m["content"] for m in req["messages"] if m["role"] == "user")
        if not isinstance(prompt, str):
            prompt = json.dumps(prompt)
        scenario = "broken" if "SCENARIO broken" in prompt else "spin" if "SCENARIO spin" in prompt else "ok"
        first = "## Tool results so far" not in prompt
        if first:
            STARTS[scenario] += 1
        if scenario == "broken" and not first:
            body = b'{"error":{"message":"fixture unavailable"}}'
            self.send_response(500)
        else:
            if scenario == "broken":
                reply = tool("memory_write", key="loop-receipt", value="written once")
            elif first or scenario == "spin":
                reply = tool("calculator", expression="2+3")
            else:
                reply = "calculated five"
            body = json.dumps({"choices": [{"message": {"role": "assistant", "content": reply}}]}).encode()
            self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def assert_failed(base, run, reason, calls):
    assert run["state"] == "dead_letter", run
    worker = step(run, "worker")
    assert worker["attempt"] == 1 and not worker.get("output"), worker
    assert worker["failure"].startswith("stopped:") and reason in worker["failure"], worker
    trace = call(base, f"/api/runs/{run['id']}/agent-steps?node_id=worker")["steps"]
    invoked = [item for item in trace if item["output_summary_json"].get("invoked") is True]
    assert len(invoked) == calls and all(item["output_summary_json"]["ok"] for item in invoked), trace
    assert trace[-1]["step_type"] == "error" and trace[-1]["status"] == "error", trace
    assert not any(item["step_type"] == "final_answer" for item in trace), trace


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as tmp, launch(test_binary(), Path(tmp) / "loop.sqlite") as base:
            call(base, "/api/model-providers", method="POST", status=201, payload={
                "id": "phase38-model", "name": "loop stand-in", "kind": "openai_compatible",
                "classification": "standard", "locality": "local", "model_id": "scripted",
                "base_url": f"http://127.0.0.1:{mock.server_address[1]}/v1", "enabled": True})
            broken = agent_flow("p111-broken", "broken", ["memory_write"])
            broken["nodes"][1]["retry"] = {"max_retries": 3, "backoff_ms": 1}
            save(base, broken)
            assert_failed(base, run_to_end(base, broken["id"], {}), "model failed", 1)
            assert STARTS["broken"] == 1, STARTS
            memory = call(base, "/api/agent-memory?agent_id=worker")["memories"]
            assert any(item["key"] == "loop-receipt" and item["value"] == "written once" for item in memory), memory
            spin = agent_flow("p111-spin", "spin", ["calculator"], max_tool_iterations=2)
            spin["nodes"][1]["retry"] = {"max_retries": 3, "backoff_ms": 1}
            save(base, spin)
            assert_failed(base, run_to_end(base, spin["id"], {}), "iteration or time limit", 2)
            assert STARTS["spin"] == 1, STARTS
            ok = agent_flow("p111-ok", "ok", ["calculator"])
            save(base, ok)
            completed = run_to_end(base, ok["id"], {})
            assert completed["state"] == "succeeded", completed
            assert step(completed, "worker")["output"]["reply"] == "calculated five"
            chat = call(base, "/api/chat/sessions", method="POST", status=201,
                        payload={"mode": "workflow", "workflow_id": spin["id"], "title": "Tool limit"})
            turn = call(base, f"/api/chat/sessions/{chat['id']}/messages", method="POST",
                        payload={"content": "Calculate but stop at the limit"})
            assistant = turn["assistant"]
            assert "dead_letter" in assistant["content"] and assistant["run_id"], turn
            assert_failed(base, call(base, f"/api/runs/{assistant['run_id']}"), "iteration or time limit", 2)
    finally:
        mock.shutdown()


if __name__ == "__main__":
    main()
