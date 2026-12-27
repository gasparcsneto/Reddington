"""ACP waiting prompts survive a server crash only as inert recovery drafts."""
import json
import os
import shutil
import signal
import sqlite3
import sys
import time
from pathlib import Path
from tempfile import mkdtemp

from server_harness import launch, test_binary
from studio_phase47_members_smoke import add, sign_in
from studio_phase56_harness_chat_smoke import environment, restore
from studio_phase116_background_harness_smoke import api, disconnect_at_permission, state
from studio_phase118_harness_queue_smoke import wait_for


def main():
    binary = test_binary()
    tmp = Path(mkdtemp(prefix="reddington-p124-", dir="/var/lib" if os.geteuid() == 0 else None))
    saved_auth = os.environ.get("REDDINGTON_AUTH_FILE")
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
        database = tmp / "studio.db"
        saved = environment(tmp, config, workspace)
        try:
            os.environ["REDDINGTON_AUTH_FILE"] = str(tmp / "members.json")
            owner_key = add(binary, "olga", "owner")
            editor_key = add(binary, "edu", "editor")
            viewer_key = add(binary, "veronica", "viewer")
            with launch(binary, database, include_pid=True) as (base, pid):
                owner = sign_in(base, "olga", owner_key)
                editor = sign_in(base, "edu", editor_key)
                api(base, owner, "/api/model-providers", method="POST", status=201, payload={
                    "id": "phase124-fake", "name": "Fake ACP", "kind": "acp",
                    "classification": "standard", "locality": "local",
                    "model_id": "harness", "harness": "fake", "enabled": True,
                })
                chat = api(base, owner, "/api/chat/sessions", method="POST", status=201,
                           payload={"mode": "direct_model", "provider_id": "phase124-fake"})["id"]
                path = f"/api/chat/sessions/{chat}"
                queue = path + "/harness/queue"
                disconnect_at_permission(base, owner, chat, True)
                editor_id = api(base, editor, queue, method="POST", status=202,
                                payload={"content": "original pending"})["id"]
                owner_id = api(base, owner, queue, method="POST", status=202,
                               payload={"content": "owner pending"})["id"]
                discard_id = api(base, owner, queue, method="POST", status=202,
                                 payload={"content": "discard pending"})["id"]
                api(base, editor, queue + "/" + editor_id, method="PATCH",
                    payload={"content": "edited pending USE-TOOL"})
                api(base, owner, queue + "/" + owner_id, method="PATCH", payload={"move": "up"})
                with sqlite3.connect(database) as connection:
                    rows = connection.execute(
                        "SELECT id,content,state FROM chat_harness_queue_drafts ORDER BY ordinal,id"
                    ).fetchall()
                    assert rows == [(owner_id, "owner pending", "live"),
                                    (editor_id, "edited pending USE-TOOL", "live"),
                                    (discard_id, "discard pending", "live")], rows
                os.kill(pid, signal.SIGKILL)

            with launch(binary, database, include_pid=True) as (base, pid):
                owner = sign_in(base, "olga", owner_key)
                editor = sign_in(base, "edu", editor_key)
                viewer = sign_in(base, "veronica", viewer_key)
                time.sleep(0.3)
                snapshot = state(base, owner, chat)
                assert snapshot["last_turn"]["state"] == "interrupted"
                assert not snapshot["running"] and not snapshot["queue"]["items"]
                assert snapshot["queue"]["used"] == 3
                assert [item["id"] for item in snapshot["queue"]["recovered"]] == [
                    owner_id, editor_id, discard_id]
                own = api(base, editor, queue)["recovered"]
                assert [item["id"] for item in own] == [editor_id] and own[0]["can_recover"]
                assert api(base, viewer, queue)["recovered"] == []
                api(base, owner, queue + "/" + editor_id + "/recover", method="POST", status=403)
                api(base, viewer, queue + "/" + editor_id + "/recover", method="POST", status=403)
                api(base, owner, queue + "/" + discard_id, method="DELETE", status=204)
                assert [m["content"] for m in api(base, owner, path)["messages"] if m["role"] == "user"] == [
                    "please USE-TOOL"]
                api(base, editor, queue + "/" + editor_id + "/recover", method="POST", status=202)
                active = wait_for(lambda: (s if (s := state(base, editor, chat))["pending"] else None))
                assert active["last_turn"]["state"] == "running"
                with sqlite3.connect(database) as connection:
                    assert connection.execute("SELECT id FROM chat_harness_queue_drafts").fetchall() == [(owner_id,)]
                    assert connection.execute(
                        "SELECT count(*) FROM chat_messages WHERE session_id=? AND content=?",
                        (chat, "edited pending USE-TOOL")).fetchone()[0] == 1
                api(base, editor, queue + "/" + editor_id + "/recover", method="POST", status=404)
                os.kill(pid, signal.SIGKILL)

            with launch(binary, database) as base:
                owner = sign_in(base, "olga", owner_key)
                current = state(base, owner, chat)
                assert current["last_turn"]["state"] == "interrupted"
                assert not current["running"]
                assert [item["id"] for item in current["queue"]["recovered"]] == [owner_id]
                users = [m["content"] for m in api(base, owner, path)["messages"] if m["role"] == "user"]
                assert users == ["please USE-TOOL", "edited pending USE-TOOL"], users
                api(base, owner, path, method="DELETE", status=204)
                with sqlite3.connect(database) as connection:
                    assert connection.execute("PRAGMA user_version").fetchone()[0] == 71
                    assert connection.execute("SELECT count(*) FROM chat_harness_queue_drafts").fetchone()[0] == 0
                    assert connection.execute("PRAGMA foreign_key_check").fetchall() == []
        finally:
            restore(saved)
    finally:
        if saved_auth is None:
            os.environ.pop("REDDINGTON_AUTH_FILE", None)
        else:
            os.environ["REDDINGTON_AUTH_FILE"] = saved_auth
        shutil.rmtree(tmp, ignore_errors=True)
    print(json.dumps({"studio_phase124_harness_queue_recovery": "passed"}))


if __name__ == "__main__":
    main()
