"""Edit and move queued ACP prompts before actual FIFO admission."""
import json
import os
import shutil
import sys
from pathlib import Path
from tempfile import mkdtemp

from server_harness import launch, test_binary
from studio_phase47_members_smoke import add, sign_in
from studio_phase56_harness_chat_smoke import environment, restore
from studio_phase116_background_harness_smoke import api, disconnect_at_permission, state
from studio_phase118_harness_queue_smoke import wait_for


def main():
    binary = test_binary()
    tmp = Path(mkdtemp(prefix="reddington-p119-", dir="/var/lib" if os.geteuid() == 0 else None))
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
        saved = environment(tmp, config, workspace)
        try:
            os.environ["REDDINGTON_AUTH_FILE"] = str(tmp / "members.json")
            owner_key = add(binary, "olga", "owner")
            editor_key = add(binary, "edu", "editor")
            with launch(binary, tmp / "studio.db") as base:
                owner = sign_in(base, "olga", owner_key)
                editor = sign_in(base, "edu", editor_key)
                api(base, owner, "/api/model-providers", method="POST", status=201, payload={
                    "id": "phase119-fake", "name": "Fake ACP", "kind": "acp",
                    "classification": "standard", "locality": "local",
                    "model_id": "harness", "harness": "fake", "enabled": True,
                })
                chat = api(base, owner, "/api/chat/sessions", method="POST", status=201,
                           payload={"mode": "direct_model", "provider_id": "phase119-fake"})["id"]
                path = f"/api/chat/sessions/{chat}"
                queue = path + "/harness/queue"
                _, initial = disconnect_at_permission(base, owner, chat, True)

                def submit(token, text):
                    return api(base, token, queue, method="POST", status=202,
                               payload={"content": text})["id"]

                def patch(token, item, payload, status=200):
                    return api(base, token, queue + "/" + item, method="PATCH",
                               payload=payload, status=status)

                o1 = submit(owner, "owner first")
                e1 = submit(editor, "editor old")
                e2 = submit(editor, "editor second")
                o2 = submit(owner, "owner last")
                listed = {item["id"]: item for item in api(base, editor, queue)["items"]}
                assert listed[e1]["can_edit"] and not listed[e1]["can_move_up"]
                assert listed[e2]["can_move_up"] and not listed[o1]["can_edit"]
                patch(editor, e1, {"move": "up"}, 403)
                patch(owner, e1, {"content": "not my prompt"}, 403)
                patch(editor, e1, {"content": "invalid", "move": "up"}, 400)
                patch(editor, e1, {"content": " "}, 400)
                patch(editor, e1, {"content": "editor changed"})
                patch(editor, e2, {"move": "up"})
                changed = patch(owner, o2, {"move": "up"})
                assert [item["id"] for item in changed["items"]] == [o1, e2, o2, e1], changed
                assert [item["by"] for item in changed["items"]] == ["olga", "edu", "olga", "edu"]
                assert [m["content"] for m in api(base, owner, path)["messages"] if m["role"] == "user"] == ["please USE-TOOL"]
                api(base, owner, path + "/harness/permissions/" + initial, method="POST", payload={"allow": True})

                def settled():
                    status = state(base, owner, chat)
                    records = {item["id"]: item for item in status["queue"]["recent"]}
                    if not status["running"] and not status["queue"]["items"] and e1 in records:
                        return status, records

                status, records = wait_for(settled)
                assert status["last_turn"]["state"] == "completed", status
                assert all(records[item]["state"] == "admitted" for item in (o1, e1, e2, o2)), records
                messages = api(base, owner, path)["messages"]
                users = [m for m in messages if m["role"] == "user"]
                assert [m["content"] for m in users] == [
                    "please USE-TOOL", "owner first", "editor second", "owner last", "editor changed"
                ], messages
                assert [records[item]["message_id"] for item in (o1, e2, o2, e1)] == [m["id"] for m in users[1:]]
                patch(owner, o1, {"move": "down"}, 404)
        finally:
            restore(saved)
    finally:
        if saved_auth is None:
            os.environ.pop("REDDINGTON_AUTH_FILE", None)
        else:
            os.environ["REDDINGTON_AUTH_FILE"] = saved_auth
        shutil.rmtree(tmp, ignore_errors=True)
    print(json.dumps({"studio_phase119_queue_edits": "passed"}))


if __name__ == "__main__":
    main()
