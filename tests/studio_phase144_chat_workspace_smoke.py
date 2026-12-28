"""Workflow chat links must stay in their workspace, including historical rows."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save


def counts(path, thread):
    with sqlite3.connect(path) as db:
        return (
            db.execute("SELECT COUNT(*) FROM runs").fetchone()[0],
            db.execute("SELECT COUNT(*) FROM chat_messages WHERE session_id=?", (thread,)).fetchone()[0],
        )


def main():
    with TemporaryDirectory() as folder:
        path = Path(folder) / "phase144.sqlite"
        with launch(test_binary(), path) as base:
            call(base, "/api/workspaces", method="POST", status=201, payload={
                "id": "other-space", "name": "Other space",
            })
            save(base, chain("p144-flow", [{"id": "answer", "kind": "set", "fields": {"done": True}}]))
            assert run_to_end(base, "p144-flow", {})["state"] == "succeeded"
            draft = {"mode": "workflow", "workflow_id": "p144-flow", "title": "Linked"}
            call(base, "/api/chat/sessions", method="POST", status=400,
                 payload={**draft, "workspace_id": "other-space"})
            thread = call(base, "/api/chat/sessions", method="POST", status=201, payload=draft)
            link = f"/api/chat/sessions/{thread['id']}"
            other = call(base, "/api/chat/sessions", method="POST", status=201,
                         payload={"mode": "direct_model", "workspace_id": "other-space"})
            call(base, f"/api/chat/sessions/{other['id']}", method="PATCH", status=400,
                 payload={"mode": "workflow", "workflow_id": "p144-flow"})
            turn = call(base, link + "/messages", method="POST", payload={"content": "Run normally"})
            assert call(base, f"/api/runs/{turn['assistant']['run_id']}")["state"] == "succeeded"
            with sqlite3.connect(path) as db:
                db.execute("UPDATE chat_sessions SET workspace_id='other-space' WHERE id=?",
                           (thread["id"],))
            before = counts(path, thread["id"])
            for endpoint in ("/messages", "/messages/stream"):
                call(base, link + endpoint, method="POST", status=400,
                     payload={"content": "Must not execute"})
            assert counts(path, thread["id"]) == before
            call(base, link + "/fork", method="POST", status=400,
                 payload={"from_message_id": turn["user"]["id"]})
            call(base, link, method="PATCH", payload={"workflow_id": "", "mode": "direct_model"})
    print(json.dumps({"studio_phase144_chat_workspace": "passed"}))


if __name__ == "__main__":
    main()
