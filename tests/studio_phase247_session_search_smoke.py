"""Search verified workflow-chat messages without accepting caller-supplied origins."""
import json
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase53_session_sandbox_smoke import Model, SCRIPTS, flow, provider, tool
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save
from studio_phase169_published_stream_smoke import events


def calls(base, run_id):
    trace = call(base, f"/api/runs/{run_id}/agent-steps?node_id=worker")["steps"]
    return [
        row["output_summary_json"] for row in trace
        if row["output_summary_json"].get("invoked") is True
    ]


def thread(base, workflow):
    return call(base, "/api/chat/sessions", method="POST", status=201,
                payload={"mode": "workflow", "workflow_id": workflow})


def turn(base, session, content):
    return call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                payload={"content": content})


def check(base):
    workflow = "p247-search"
    save(base, flow(workflow, "search247", allowed_tools=["session_message_search"]))
    graph = run_to_end(base, workflow, {"origin": "not a chat turn"})
    assert [item["ok"] for item in calls(base, graph["id"])] == [False] * 3

    own = thread(base, workflow)
    other = thread(base, workflow)
    hidden = turn(base, other, "Private % marker")
    first = turn(base, own, "Visible % marker")
    first_calls = calls(base, first["assistant"]["run_id"])
    assert [item["ok"] for item in first_calls] == [True, False, False]
    assert first_calls[0]["result"]["messages"] == []

    path = f"/api/chat/sessions/{own['id']}/messages"
    denied = events(base, path, {
        "content": "Supply a different origin",
        "origin": {"session_id": other["id"], "user_message_id": hidden["user"]["id"]},
    })
    assert denied["status"] == 422 and denied["events"] is None, denied["status"]
    streamed = events(base, path, {"content": "Current % marker"}, {"Accept": "text/event-stream"})
    assert streamed["status"] == 200 and streamed["events"], streamed
    by_event = {kind: data for _, kind, data in streamed["events"]}
    assert "done" in by_event and "error" not in by_event, by_event
    found = calls(base, by_event["run"]["run_id"])
    assert [item["ok"] for item in found] == [True, False, False], found
    assert found[0]["result"]["untrusted"] is True
    assert found[0]["result"]["messages"] == [{
        "message_id": first["user"]["id"],
        "role": "user",
        "snippet": "Visible % marker",
        "snippet_truncated": False,
    }], found
    encoded = json.dumps(found)
    assert "Private % marker" not in encoded and "Current % marker" not in encoded


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as folder:
            with launch(test_binary(), Path(folder) / "phase247.sqlite") as base:
                provider(base, f"http://127.0.0.1:{mock.server_address[1]}")
                SCRIPTS["search247"] = [
                    tool("session_message_search", query="% MARKER", limit=3),
                    tool("session_message_search", query="marker", session_id="different"),
                    tool("session_message_search", query="marker", limit=6),
                ]
                check(base)
    finally:
        mock.shutdown()
        mock.server_close()
    print(json.dumps({"studio_phase247_session_search": "passed"}))


if __name__ == "__main__":
    main()
