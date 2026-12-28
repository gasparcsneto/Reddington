"""Transcript exports refuse known legacy literals, scoped to format and workspace."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase32_api_smoke import call
from studio_phase60_stop_and_respond_smoke import chain, run_to_end, step, transform
from studio_phase154_http_form_body_smoke import save

LEGACY = "buried-value"


def main():
    with TemporaryDirectory() as folder:
        database = Path(folder) / "p226.sqlite"
        with launch(test_binary(), database) as base:
            call(base, "/api/workspaces", method="POST", status=201,
                 payload={"id": "p226-other", "name": "Other"})
            save(base, chain("p226-safe", [
                transform("compose", operation="template", output_field="reply",
                          template="ordinary"),
            ]))
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": "p226-safe"})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "legacy note " + LEGACY})
            assert LEGACY in turn["user"]["content"], turn
            hidden = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"title": "Safe title", "system_prompt": LEGACY})
            other = call(base, "/api/chat/sessions", method="POST", status=201,
                         payload={"workspace_id": "p226-other", "title": LEGACY})
            with sqlite3.connect(database) as conn:
                conn.execute("INSERT INTO workspace_variables VALUES (?,'default',?,?,?,1,1)",
                             ("legacy", "LEGACY_SECRET", LEGACY, "old record"))

            def export(session, fmt, status=200):
                return call(base, f"/api/chat/sessions/{session['id']}/export?format={fmt}",
                            status=status)

            for fmt in ("json", "markdown"):
                error = export(thread, fmt, 400)
                assert LEGACY not in json.dumps(error), error
                result = export(other, fmt)
                assert LEGACY in (result.decode() if isinstance(result, bytes) else json.dumps(result))
            error = export(hidden, "json", 400)
            assert LEGACY not in json.dumps(error), error
            assert LEGACY.encode() not in export(hidden, "markdown")
            run = run_to_end(base, "p226-safe", {})
            assert step(run, "compose")["output"]["reply"] == "ordinary", run
            clean = call(base, "/api/chat/sessions", method="POST", status=201,
                         payload={"mode": "workflow", "workflow_id": "p226-safe"})
            turn = call(base, f"/api/chat/sessions/{clean['id']}/messages", method="POST",
                        payload={"content": "Evaluate"})
            linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert step(linked, "compose")["output"]["reply"] == "ordinary", linked
            assert b"ordinary" in export(clean, "markdown")
            assert "ordinary" in json.dumps(export(clean, "json"))
            with sqlite3.connect(database) as conn:
                assert conn.execute("SELECT content FROM chat_messages WHERE session_id=? AND role='user'",
                                    (thread["id"],)).fetchone()[0] == "legacy note " + LEGACY
    print("phase 226 chat export privacy and graph/chat smoke passed")


if __name__ == "__main__":
    main()
