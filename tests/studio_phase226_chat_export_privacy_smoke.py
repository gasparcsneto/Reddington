"""Transcript exports refuse known legacy literals, scoped to format and workspace."""
import json
import sqlite3
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Event
from urllib.request import urlopen

from server_harness import launch, test_binary
from studio_phase32_api_smoke import call
from studio_phase60_stop_and_respond_smoke import chain, run_to_end, step, transform
from studio_phase154_http_form_body_smoke import save

LEGACY = "buried-value"
PURPOSE_LITERAL = "old[plan]literal"
FORMATS = ("json", "jsonl", "markdown")


def snapshot_export_never_mixes_commits(base, database, session):
    first, second = "legacy-snapshot-first", "legacy-snapshot-second"
    stop, ready = Event(), Event()
    session_id = session["id"]
    with sqlite3.connect(database) as conn:
        conn.execute(
            "INSERT INTO workspace_variables VALUES (?,'default',?,?,?,1,1)",
            ("versioned", "SNAPSHOT_SECRET", first, "synthetic"),
        )
        conn.execute("UPDATE chat_sessions SET purpose=? WHERE id=?", (first, session_id))

    def edit():
        switches = 0
        with sqlite3.connect(database, timeout=15) as conn:
            while not stop.is_set():
                value = (second, first)[switches % 2]
                with conn:
                    conn.execute("UPDATE workspace_variables SET value=? WHERE id='versioned'", (value,))
                    conn.execute("UPDATE chat_sessions SET purpose=? WHERE id=?", (value, session_id))
                switches += 1
                if switches == 2:
                    ready.set()
                stop.wait(0.002)
        return switches

    with ThreadPoolExecutor(max_workers=1) as executor:
        writer = executor.submit(edit)
        try:
            assert ready.wait(10), "fixture writer did not start"
            for _ in range(12):
                error = call(base, f"/api/chat/sessions/{session_id}/export?format=jsonl", status=400)
                assert first not in json.dumps(error) and second not in json.dumps(error)
        finally:
            stop.set()
        assert writer.result(timeout=20) > 1, "fixture writer did not change snapshots"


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
            purpose = call(base, "/api/chat/sessions", method="POST", status=201,
                           payload={"title": "Purpose fixture"})
            call(base, f"/api/chat/sessions/{purpose['id']}", method="PATCH",
                 payload={"purpose": PURPOSE_LITERAL})
            with sqlite3.connect(database) as conn:
                conn.execute("INSERT INTO workspace_variables VALUES (?,'default',?,?,?,1,1)",
                             ("legacy", "LEGACY_SECRET", LEGACY, "old record"))
                conn.execute("INSERT INTO workspace_variables VALUES (?,'default',?,?,?,1,1)",
                             ("purpose", "PURPOSE_SECRET", PURPOSE_LITERAL, "old record"))

            def export(session, fmt, status=200, workspace=""):
                scope = f"&workspace_id={workspace}" if workspace else ""
                return call(
                    base, f"/api/chat/sessions/{session['id']}/export?format={fmt}{scope}", status=status,
                )

            for fmt in FORMATS:
                error = export(thread, fmt, 400)
                assert LEGACY not in json.dumps(error), error
                error = export(purpose, fmt, 400)
                assert PURPOSE_LITERAL not in json.dumps(error), error
                result = export(other, fmt)
                assert LEGACY in (result.decode() if isinstance(result, bytes) else json.dumps(result))
                assert LEGACY not in json.dumps(export(other, fmt, 404, workspace="default"))
            for fmt in ("json", "jsonl"):
                error = export(hidden, fmt, 400)
                assert LEGACY not in json.dumps(error), error
            assert LEGACY.encode() not in export(hidden, "markdown")
            export(other, "CSV", 400)
            run = run_to_end(base, "p226-safe", {})
            assert step(run, "compose")["output"]["reply"] == "ordinary", run
            clean = call(base, "/api/chat/sessions", method="POST", status=201,
                         payload={"mode": "workflow", "workflow_id": "p226-safe"})
            attachments = [{"file_id": "synthetic-reference", "name": "reference.txt"}]
            turn = call(base, f"/api/chat/sessions/{clean['id']}/messages", method="POST",
                        payload={"content": "Evaluate\nfirst delivery", "attachments": attachments})
            linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert step(linked, "compose")["output"]["reply"] == "ordinary", linked
            markdown = export(clean, "markdown")
            assert b"ordinary" in markdown and b"- purpose: Evaluate first delivery" in markdown
            exported = export(clean, "json", workspace="default")
            assert exported["purpose"] == "Evaluate first delivery"
            assert exported["messages"][0]["content"] == "Evaluate\nfirst delivery"
            assert exported["messages"][0]["attachments"] == attachments
            assert any(message.get("run_id") == turn["assistant"]["run_id"] for message in exported["messages"])
            with urlopen(f"{base}/api/chat/sessions/{clean['id']}/export?format=jsonl", timeout=20) as response:
                assert response.headers.get_content_type() == "application/x-ndjson"
                assert response.headers["Content-Disposition"] == f'attachment; filename="{clean["id"]}.jsonl"'
                lines = response.read()
                assert lines.endswith(b"\n") and len(lines.splitlines()) == 1
                assert json.loads(lines) == exported
            snapshot_export_never_mixes_commits(base, database, purpose)
            with sqlite3.connect(database) as conn:
                assert conn.execute("SELECT content FROM chat_messages WHERE session_id=? AND role='user'",
                                    (thread["id"],)).fetchone()[0] == "legacy note " + LEGACY
    print("phase 226 chat export privacy and graph/chat smoke passed")


if __name__ == "__main__":
    main()
