"""Native calculator from a workflow agent and from its linked chat thread."""
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase38_hermes_agent_smoke import call, agent_flow, run_agent, tool


class Model(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        user = next(message["content"] for message in request["messages"] if message["role"] == "user")
        if not isinstance(user, str):
            user = json.dumps(user)
        system = next((message["content"] for message in request["messages"] if message["role"] == "system"), "")
        assert "calculator" in system, request
        if "SCENARIO invalid" in user:
            if "## Tool results so far" not in user:
                reply = tool("calculator", expression="1/0")
            else:
                assert "error" in user and "invalid or out-of-range arithmetic" in user, user
                reply = "calculation refused"
        elif "## Tool results so far" not in user:
            reply = tool("calculator", expression="2 + 4 * (3 - 1)")
        else:
            assert '"value":10.0' in user or '"value":10' in user, user
            reply = "calculated ten"
        body = json.dumps({"choices": [{"message": {"role": "assistant", "content": reply}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p96.sqlite") as base:
            call(base, "/api/model-providers", method="POST", status=201, payload={
                "id": "phase38-model", "name": "calculator stand-in", "kind": "openai_compatible",
                "classification": "standard", "locality": "local", "model_id": "scripted",
                "base_url": f"http://127.0.0.1:{mock.server_address[1]}/v1", "enabled": True})
            catalog = call(base, "/api/agent-tools")["tools"]
            assert any(tool["id"] == "calculator" and tool["effect"] == "read" for tool in catalog), catalog
            output, invoked, _ = run_agent(base, "p96-calc", "calc", ["calculator"])
            assert output["reply"] == "calculated ten", output
            assert len(invoked) == 1 and invoked[0]["tool_name"] == "calculator", invoked
            assert invoked[0]["output_summary_json"]["result"] == {"value": 10.0, "numeric_type": "binary64"}, invoked
            output, invoked, _ = run_agent(base, "p96-invalid", "invalid", ["calculator"])
            assert output["reply"] == "calculation refused", output
            assert len(invoked) == 1 and not invoked[0]["output_summary_json"]["ok"], invoked

            # Chat executes the same saved visual workflow; no second implementation.
            workflow = agent_flow("p96-chat", "calc", ["calculator"])
            workflow["nodes"][1]["agent"]["prompt"] = "SCENARIO calc {{input.prompt}}"
            call(base, "/api/workflows", method="POST", status=201,
                 payload={"expected_revision": None, "workflow": workflow})
            chat = call(base, "/api/chat/sessions", method="POST", status=201,
                        payload={"mode": "workflow", "workflow_id": "p96-chat", "title": "Calculator"})
            turn = call(base, f"/api/chat/sessions/{chat['id']}/messages", method="POST",
                        payload={"content": "Calculate the expression"})
            assistant = turn["assistant"]
            assert "calculated ten" in assistant["content"] and assistant["run_id"], turn
            trace = call(base, f"/api/runs/{assistant['run_id']}/agent-steps?node_id=worker")["steps"]
            invoked = [step for step in trace if step["output_summary_json"].get("invoked") is True]
            assert len(invoked) == 1 and invoked[0]["tool_name"] == "calculator", trace
            assert invoked[0]["output_summary_json"].get("ok"), invoked
            assert invoked[0]["output_summary_json"]["result"] == {"value": 10.0, "numeric_type": "binary64"}, invoked
    finally:
        mock.shutdown()
    print("phase 96 bounded agent calculator smoke passed")


if __name__ == "__main__":
    main()
