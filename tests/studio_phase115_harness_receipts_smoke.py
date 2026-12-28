"""Durable ACP turn receipts: real server, fake harness, abrupt server exit."""
import json
import os
import shutil
import signal
import sqlite3
import subprocess
import sys
from pathlib import Path
from tempfile import mkdtemp

from server_harness import launch, test_binary
from studio_phase56_harness_chat_smoke import (
    Turn, call, environment, failed, provider, restore, thread, turn,
)


def state(base, thread_id):
    return call(base, f"/api/chat/sessions/{thread_id}/harness")


def main():
    tmp = Path(mkdtemp(prefix="reddington-p115-", dir="/var/lib" if os.geteuid() == 0 else None))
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
            {"id": "missing", "name": "Unavailable", "command": ["/opt/phase115/not-installed"]},
        ]}))
        config.chmod(0o600)
        database = tmp / "studio.db"
        saved = environment(tmp, config, workspace)
        try:
            with launch(test_binary(), database, include_pid=True) as (base, pid):
                provider(base, "phase115-fake", "fake")
                provider(base, "phase115-missing", "missing")
                chat = thread(base, "phase115-fake")
                assert "last_turn" not in state(base, chat)
                _, done, _ = turn(base, chat, "first")
                first = state(base, chat)["last_turn"]
                assert first["state"] == "completed" and first["finished_ms"] is not None, first
                assert first["assistant_message_id"] == done["assistant"]["id"], first
                assert first["user_message_id"] in [m["id"] for m in done["messages"] if m["role"] == "user"]
                missing = thread(base, "phase115-missing")
                assert "not installed" in failed(base, missing, "try")
                unavailable = state(base, missing)["last_turn"]
                assert unavailable["state"] == "failed" and unavailable["assistant_message_id"] is None, unavailable
                stream = Turn(base, chat, "please USE-TOOL")
                card = stream.wait("permission")
                active = state(base, chat)["last_turn"]
                assert active["state"] == "running" and active["finished_ms"] is None, active
                assert active["user_message_id"] != first["user_message_id"]
                # A second Studio, even on a separate ephemeral port, cannot
                # recover this server's live receipt. The separate worker mode
                # is not a Studio and does not take this authority lock.
                second = subprocess.run(
                    [str(test_binary())], capture_output=True, text=True, timeout=20,
                    env={**os.environ, "REDDINGTON_ADDR": "127.0.0.1:0",
                         "REDDINGTON_DB": str(database), "REDDINGTON_WORKER": "local"},
                )
                assert second.returncode != 0 and "Studio server owns this database" in second.stderr, second.stderr
                assert state(base, chat)["last_turn"]["state"] == "running"
                # The open receipt survives even when the server has no chance
                # to run its ordinary shutdown or terminal message callback.
                os.kill(pid, signal.SIGKILL)
                stream.join(10)
                assert not stream.is_alive()

            with launch(test_binary(), database) as base:
                recovered = state(base, chat)
                interrupted = recovered["last_turn"]
                assert interrupted["state"] == "interrupted" and interrupted["finished_ms"] is not None, interrupted
                assert interrupted["user_message_id"] == active["user_message_id"]
                assert interrupted["assistant_message_id"] is None
                assert not recovered["running"] and not recovered["pending"]
                call(base, f"/api/chat/sessions/{chat}/harness/permissions/{card['request_id']}",
                     method="POST", payload={"allow": True}, status=404)
                stream, done, _ = turn(base, chat, "after recovery")
                assert stream.named("session") == [{"resumed": False}], stream.events
                assert not stream.named("permission"), stream.events
                assert done["assistant"]["content"] == "turn 1: you said after recovery"
                assert state(base, chat)["last_turn"]["state"] == "completed"
                waiting = Turn(base, chat, "please USE-TOOL")
                start = waiting.wait("start")
                waiting.wait("permission")
                call(base, f"/api/streams/{start['stream_id']}/cancel", method="POST")
                assert waiting.end()["cancelled"]
                assert state(base, chat)["last_turn"]["state"] == "cancelled"
                with sqlite3.connect(database) as connection:
                    assert connection.execute("PRAGMA user_version").fetchone()[0] == 73
                    rows = connection.execute(
                        "SELECT state, count(*) FROM chat_harness_turns WHERE session_id=? GROUP BY state", (chat,)
                    ).fetchall()
                    assert dict(rows) == {"completed": 2, "interrupted": 1, "cancelled": 1}, rows
                    assert connection.execute("PRAGMA foreign_key_check").fetchall() == []
                call(base, f"/api/chat/sessions/{chat}", method="DELETE", status=204)
                with sqlite3.connect(database) as connection:
                    assert connection.execute(
                        "SELECT count(*) FROM chat_harness_turns WHERE session_id=?", (chat,)
                    ).fetchone()[0] == 0
        finally:
            restore(saved)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    print(json.dumps({"studio_phase115_harness_receipts": "passed"}))


if __name__ == "__main__":
    main()
