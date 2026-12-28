"""Message search uses trusted workflow-chat provenance, never model-supplied scope."""
import json
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase53_session_sandbox_smoke import Model, SCRIPTS, flow, provider, tool
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save


def calls(base, run_id):
    trace = call(base, f"/api/runs/{run_id}/agent-steps?node_id=worker")["steps"]
    return [row["output_summary_json"] for row in trace
            if row["output_summary_json"].get("invoked") is True]


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as folder:
            with launch(test_binary(), Path(folder) / "phase178.sqlite") as base:
                provider(base, f"http://127.0.0.1:{mock.server_address[1]}")
                SCRIPTS["search178"] = [
                    tool("session_message_search", query="% MARKER", limit=3),
                    tool("session_message_search", query="marker", session_id="other"),
                    tool("session_message_search", query="marker", limit=6),
                ]
                save(base, flow("p178-search", "search178",
                                allowed_tools=["session_message_search"]))
                graph = run_to_end(base, "p178-search", {})
                assert [item["ok"] for item in calls(base, graph["id"])] == [False] * 3

                def thread():
                    return call(base, "/api/chat/sessions", method="POST", status=201,
                                payload={"mode": "workflow", "workflow_id": "p178-search"})

                def turn(session, content):
                    return call(base, f"/api/chat/sessions/{session['id']}/messages",
                                method="POST", payload={"content": content})

                own = thread()
                other = thread()
                first = turn(own, "Visible % marker")
                first_calls = calls(base, first["assistant"]["run_id"])
                assert [item["ok"] for item in first_calls] == [True, False, False]
                assert first_calls[0]["result"]["messages"] == []
                turn(other, "Private % marker")
                second = turn(own, "Current % marker")
                found = calls(base, second["assistant"]["run_id"])
                assert [item["ok"] for item in found] == [True, False, False], found
                assert found[0]["result"]["messages"] == [{
                    "message_id": first["user"]["id"],
                    "role": "user",
                    "snippet": "Visible % marker",
                    "snippet_truncated": False,
                }], found
                assert "Private % marker" not in json.dumps(found)
                assert "Current % marker" not in json.dumps(found)
    finally:
        mock.shutdown()
        mock.server_close()
    print(json.dumps({"studio_phase178_message_search": "passed"}))


if __name__ == "__main__":
    main()
