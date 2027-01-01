"""Search verified workflow-chat messages without accepting caller-supplied origins."""
import json
import sqlite3
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase53_session_sandbox_smoke import Model, SCRIPTS, flow, provider, tool
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save
from studio_phase169_published_stream_smoke import events

SHARED = "shared_session_message_search"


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


def shared_search(base, database, port):
    target_flow, reader_flow = "p254-target", "p254-reader"
    save(base, flow(target_flow, "quiet254", allowed_tools=[]))
    reader = flow(reader_flow, "shared254", allowed_tools=[SHARED])
    revision = save(base, reader)["revision"]
    target, private = thread(base, target_flow), thread(base, target_flow)
    current = thread(base, reader_flow)
    visible = turn(base, target, "Visible % boundary")
    turn(base, private, "Private % boundary")
    turn(base, target, "Synthetic legacy phrase % boundary")
    with sqlite3.connect(database, timeout=15) as db:
        db.execute(
            "INSERT INTO workspace_variables VALUES (?,'default',?,?,?,1,1)",
            ("legacy254", "OLD_SECRET", "Synthetic legacy phrase", "synthetic"),
        )

    call(base, "/api/workspaces", method="POST", status=201,
         payload={"id": "p254-other", "name": "Other workspace"})
    call(base, "/api/workflows?workspace_id=p254-other", method="POST", status=201,
         payload={"workflow": flow("p254-outside", "quiet254", allowed_tools=[]), "expected_revision": None})
    outside = call(base, "/api/chat/sessions", method="POST", status=201, payload={
        "mode": "workflow", "workflow_id": "p254-outside", "workspace_id": "p254-other",
    })
    turn(base, outside, "Other workspace % boundary")

    def grant_path(session, workspace="default", item=None):
        suffix = f"/{item}" if item else ""
        return f"/api/chat/sessions/{session['id']}/search-grants{suffix}?workspace_id={workspace}"

    def grant(session=target, workspace="default", status=201, rev=None, workflow=reader_flow):
        return call(base, grant_path(session, workspace), method="POST", status=status, payload={
            "reader_workflow_id": workflow, "reader_revision": revision if rev is None else rev,
        })

    def search(session=current):
        asked = turn(base, session, "Discuss the prior boundary")
        found = calls(base, asked["assistant"]["run_id"])
        assert [item["ok"] for item in found] == [True, False, False], found
        assert found[0]["result"]["untrusted"] is True, found
        return found[0]["result"]["messages"]

    assert search() == []
    grant(target, workspace="p254-other", status=404)
    grant(outside, workspace="p254-other", status=404)
    grant(rev=revision + 900, status=404)
    grant(workflow=target_flow, status=400)
    call(base, grant_path(target).split("?")[0], status=400)
    approved = grant()
    assert grant() == approved
    assert call(base, grant_path(target))["grants"] == [approved]
    assert search() == [{
        "session_id": target["id"], "message_id": visible["user"]["id"], "role": "user",
        "snippet": "Visible % boundary", "snippet_truncated": False,
    }]
    call(base, grant_path(target, workspace="p254-other", item=approved["id"]), method="DELETE", status=404)
    call(base, grant_path(target, item=approved["id"]), method="DELETE", status=204)
    assert search() == []

    old = grant()
    updated = call(base, "/api/workflows", method="POST", status=201, payload={
        "workflow": {**reader, "name": "Updated reader"}, "expected_revision": revision,
    })
    revision = updated["revision"]
    assert old["reader_revision"] != revision
    assert search() == []
    grant()
    assert len(search()) == 1

    target_path = f"/api/chat/sessions/{target['id']}"
    call(base, target_path, method="PATCH", payload={"workflow_id": reader_flow})
    call(base, target_path, method="PATCH", payload={"workflow_id": target_flow})
    assert call(base, grant_path(target))["grants"] == []
    assert search() == []
    grant()
    # Regranting a relinked conversation does not certify its old scope.
    assert search() == []
    turn(base, target, "New % boundary")
    assert [hit["snippet"] for hit in search()] == ["New % boundary"]
    with sqlite3.connect(database, timeout=15) as db:
        db.execute("UPDATE workflows SET workspace_id='p254-other' WHERE id=?", (reader_flow,))
        db.execute("UPDATE workflows SET workspace_id='default' WHERE id=?", (reader_flow,))
    assert call(base, grant_path(target))["grants"] == []
    grant()
    assert [hit["snippet"] for hit in search()] == ["New % boundary"]
    call(base, target_path, method="DELETE", status=204)
    assert search() == []

    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": "p254-named-host", "name": "Named host", "kind": "openai_compatible",
        "classification": "standard", "locality": "local", "model_id": "scripted",
        "base_url": f"http://localhost:{port}/v1", "enabled": True,
    })
    # The primary model stays in loopback. An ineligible fallback prevents
    # the tool from being offered, even when that fallback is not invoked.
    save(base, flow("p254-fallback", "shared254", allowed_tools=[SHARED],
                    fallback_provider_id="p254-named-host"))
    fallback = turn(base, thread(base, "p254-fallback"), "Try the shared tool")
    assert calls(base, fallback["assistant"]["run_id"]) == []
    assert SHARED in fallback["assistant"]["content"], fallback["assistant"]


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as folder:
            database = Path(folder) / "phase247.sqlite"
            with launch(test_binary(), database) as base:
                provider(base, f"http://127.0.0.1:{mock.server_address[1]}")
                SCRIPTS["search247"] = [
                    tool("session_message_search", query="% MARKER", limit=3),
                    tool("session_message_search", query="marker", session_id="different"),
                    tool("session_message_search", query="marker", limit=6),
                ]
                check(base)
                SCRIPTS["quiet254"] = []
                SCRIPTS["shared254"] = [
                    tool(SHARED, query="% boundary"),
                    tool(SHARED, query="boundary", session_id="different"),
                    tool(SHARED, query="boundary", limit=6),
                ]
                shared_search(base, database, mock.server_address[1])
    finally:
        mock.shutdown()
        mock.server_close()
    print(json.dumps({"studio_phase247_session_search": "passed"}))


if __name__ == "__main__":
    main()
