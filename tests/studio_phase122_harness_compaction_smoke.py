"""Reviewed ACP compaction, local draft, stale fence and restart."""
import json
import os
import shutil
import sqlite3
import sys
from pathlib import Path
from tempfile import mkdtemp

from server_harness import launch, test_binary
from stand_in_model import REPLY, serving
from studio_phase56_harness_chat_smoke import (
    Turn, answer, call, environment, provider, restore, thread, turn,
)


def compact(base, chat, anchor, summary, status=200):
    return call(base, f"/api/chat/sessions/{chat}/harness/compact", method="POST",
                payload={"through_message_id": anchor, "summary": summary}, status=status)


def preview(base, chat, provider_id, status=200):
    return call(base, f"/api/chat/sessions/{chat}/harness/compact/preview", method="POST",
                payload={"provider_id": provider_id}, status=status)


def state(base, chat):
    return call(base, f"/api/chat/sessions/{chat}/harness")


def history(base, chat):
    return call(base, f"/api/chat/sessions/{chat}")["messages"]


def main():
    tmp = Path(mkdtemp(prefix="reddington-p122-", dir="/var/lib" if os.geteuid() == 0 else None))
    try:
        tmp.chmod(0o755)
        workspace = tmp / "workspace"
        workspace.mkdir()
        fixture = tmp / "fixture.py"
        shutil.copy(Path(__file__).with_name("fake_acp_harness.py"), fixture)
        fixture.chmod(0o755)
        config = tmp / "harnesses.json"
        config.write_text(json.dumps({"harnesses": [
            {"id": "fake", "name": "Fake harness", "command": [sys.executable, str(fixture)]},
        ]}))
        config.chmod(0o600)
        saved = environment(tmp, config, workspace)
        database = tmp / "studio.db"
        try:
            with serving() as url, launch(test_binary(), database) as base:
                provider(base, "phase122-fake", "fake")
                call(base, "/api/model-providers", method="POST", status=201, payload={
                    "id": "phase122-summary", "name": "Local summarizer", "kind": "openai_compatible",
                    "classification": "standard", "locality": "local", "model_id": "summary",
                    "base_url": url, "enabled": True})
                chat = thread(base, "phase122-fake")
                other = thread(base, "phase122-fake")
                turn(base, chat, "old-history-marker")
                assert state(base, chat)["compaction"] is None
                preview(base, chat, "phase122-fake", status=400)
                drafted = preview(base, chat, "phase122-summary")
                assert drafted["summary"] == REPLY and drafted["applied"] is False, drafted
                assert state(base, chat)["compaction"] is None
                resumed, _, _ = turn(base, chat, "A newer turn")
                assert resumed.named("session")[0]["resumed"] is True
                compact(base, chat, drafted["through_message_id"], drafted["summary"], status=409)
                drafted = preview(base, chat, "phase122-summary")
                anchor = drafted["through_message_id"]
                before = history(base, chat)
                assert len(before) == 4
                compact(base, other, anchor, "not this thread", status=409)
                compact(base, chat, anchor, "sk-" + "example" * 4, status=400)
                note = drafted["summary"] + " reviewed-summary-marker"
                applied = compact(base, chat, anchor, note)
                assert applied["covered_messages"] == 4 and applied["summary"] == note, applied
                assert history(base, chat) == before
                assert state(base, chat)["compaction"] == applied
                with sqlite3.connect(database) as connection:
                    assert connection.execute("SELECT acp_session_id FROM chat_harness_sessions WHERE session_id=?", (chat,)).fetchone()[0] is None
                preview(base, chat, "phase122-summary", status=400)
            with launch(test_binary(), database) as base:
                assert state(base, chat)["compaction"] == applied
                fresh, _, reply = turn(base, chat, "COMPACT-CHECK")
                assert fresh.named("session")[0]["resumed"] is False, fresh.events
                assert "summary:yes" in reply and "old:absent" in reply, reply
                pending = Turn(base, chat, "USE-TOOL")
                pending.wait("permission")
                compact(base, chat, anchor, "Cannot compact during a turn", status=409)
                answer(base, chat, pending, False)
                pending.end()
                assert len(history(base, chat)) == len(before) + 4
                call(base, f"/api/chat/sessions/{chat}", method="DELETE", status=204)
                with sqlite3.connect(database) as connection:
                    assert connection.execute("PRAGMA user_version").fetchone()[0] == 73
                    assert connection.execute("SELECT count(*) FROM chat_harness_compactions").fetchone()[0] == 0
                    assert connection.execute("PRAGMA foreign_key_check").fetchall() == []
        finally:
            restore(saved)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    print(json.dumps({"studio_phase122_harness_compaction": "passed"}))


if __name__ == "__main__":
    main()
