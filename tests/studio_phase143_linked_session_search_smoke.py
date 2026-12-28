"""Native session search exposes only literal title matches for the run's workflow."""
import json
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase53_session_sandbox_smoke import Model, SCRIPTS, flow, provider, tool
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save


def script():
    return [
        tool("session_search", query="%", limit=5),
        tool("session_search", query="focus", limit=1),
        tool("session_search", query="focus", workspace_id="other"),
        tool("session_search", query="focus", limit=21),
    ]


def verify(base, run, match_id):
    assert run["state"] == "succeeded", run
    trace = call(base, f"/api/runs/{run['id']}/agent-steps?node_id=worker")["steps"]
    calls = [row["output_summary_json"] for row in trace if row["output_summary_json"].get("invoked") is True]
    assert [item["ok"] for item in calls] == [True, True, False, False], calls
    found = calls[0]["result"]["sessions"]
    assert len(found) == 1 and found[0]["id"] == match_id, found
    assert set(found[0]) == {"id", "title", "updated_at"}
    assert found[0]["title"] == "Focus % literal"
    assert calls[0]["result"]["scope"] == "latest_500_linked_titles"
    assert len(calls[1]["result"]["sessions"]) == 1
    encoded = json.dumps(calls)
    assert "Other workflow" not in encoded and "Direct conversation" not in encoded


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as folder:
            with launch(test_binary(), Path(folder) / "phase143.sqlite") as base:
                provider(base, f"http://127.0.0.1:{mock.server_address[1]}")
                SCRIPTS["search143"] = script()
                save(base, flow("p143-search", "search143", allowed_tools=["session_search"]))
                save(base, flow("p143-other", "search143", allowed_tools=["session_search"]))
                def linked(workflow, title):
                    return call(base, "/api/chat/sessions", method="POST", status=201, payload={
                        "mode": "workflow", "workflow_id": workflow, "title": title,
                    })
                match = linked("p143-search", "Focus % literal")
                linked("p143-search", "Focus ordinary")
                linked("p143-other", "Focus % Other workflow")
                call(base, "/api/chat/sessions", method="POST", status=201, payload={
                    "mode": "direct_model", "provider_id": "p53-model", "title": "Focus % Direct conversation",
                })
                verify(base, run_to_end(base, "p143-search", {}), match["id"])
                thread = linked("p143-search", "Search test")
                turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                            payload={"content": "Use the title search"})
                run = call(base, f"/api/runs/{turn['assistant']['run_id']}")
                verify(base, run, match["id"])
    finally:
        mock.shutdown()
        mock.server_close()
    print(json.dumps({"studio_phase143_linked_session_search": "passed"}))


if __name__ == "__main__":
    main()
