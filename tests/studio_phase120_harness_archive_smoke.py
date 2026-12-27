"""Terminal ACP archive: real Studio, local stand-in, restart and deletion."""
import json
import os
import shutil
import sqlite3
import sys
from pathlib import Path
from tempfile import mkdtemp

from server_harness import launch, test_binary
from studio_phase56_harness_chat_smoke import call, environment, provider, restore, thread
from studio_phase116_background_harness_smoke import finished
from studio_phase117_harness_events_smoke import detach, page


def archive(base, chat, user, status=200):
    return call(base, f"/api/chat/sessions/{chat}/harness/turns/{user}/events", status=status)


def check(value, gap):
    assert value["gap"] is gap, value
    events = value["events"]
    assert len(events) <= 128
    sequences = [event["sequence"] for event in events]
    assert sequences == list(range(value["next"] - len(events) + 1, value["next"] + 1))
    for event in events:
        assert set(event) <= {"name", "sequence", "allowed", "resumed"}, event
    assert any(event["name"] == "permission" for event in events), events
    assert "preview" not in json.dumps(value)
    assert any(event["name"] == "permission_resolved" and event["allowed"] for event in events) or gap


def main():
    tmp = Path(mkdtemp(prefix="reddington-p120-", dir="/var/lib" if os.geteuid() == 0 else None))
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
            with launch(test_binary(), database) as base:
                provider(base, "phase120-fake", "fake")
                chat = thread(base, "phase120-fake")
                other = thread(base, "phase120-fake")
                stream, card = detach(base, chat, "SMALL")
                state = call(base, f"/api/chat/sessions/{chat}/harness")
                first_user = state["last_turn"]["user_message_id"]
                archive(base, chat, first_user, status=404)
                assert not state["archive_ids"]
                call(base, f"/api/chat/sessions/{chat}/harness/permissions/{card}",
                     method="POST", payload={"allow": True})
                completed = finished(base, None, chat, "completed")
                assert completed["user_message_id"] == first_user
                first = archive(base, chat, first_user)
                check(first, False)
                archive(base, other, first_user, status=404)
                page(base, chat, stream, status=404)
                stream, _ = detach(base, chat, "LARGE")
                call(base, f"/api/streams/{stream}/cancel", method="POST")
                cancelled = finished(base, None, chat, "cancelled")
                second_user = cancelled["user_message_id"]
                second = archive(base, chat, second_user)
                check(second, True)
                state = call(base, f"/api/chat/sessions/{chat}/harness")
                assert set(state["archive_ids"]) == {first_user, second_user}
            with launch(test_binary(), database) as base:
                assert archive(base, chat, first_user) == first
                assert archive(base, chat, second_user) == second
                archive(base, other, second_user, status=404)
                call(base, f"/api/chat/sessions/{chat}", method="DELETE", status=204)
                archive(base, chat, first_user, status=404)
                with sqlite3.connect(database) as connection:
                    assert connection.execute("PRAGMA user_version").fetchone()[0] == 72
                    assert connection.execute("SELECT count(*) FROM chat_harness_event_windows").fetchone()[0] == 0
                    assert connection.execute("PRAGMA foreign_key_check").fetchall() == []
        finally:
            restore(saved)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    print(json.dumps({"studio_phase120_harness_archive": "passed"}))


if __name__ == "__main__":
    main()
