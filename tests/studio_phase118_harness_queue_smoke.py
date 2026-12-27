"""Real Studio FIFO admission, cancellation, revocation; fake ACP only."""
import json
import os
import shutil
import sys
import time
from pathlib import Path
from tempfile import mkdtemp

from server_harness import launch, test_binary
from studio_phase47_members_smoke import add, sign_in
from studio_phase56_harness_chat_smoke import environment, restore
from studio_phase116_background_harness_smoke import api, disconnect_at_permission, state


def wait_for(check, timeout=20):
    until = time.monotonic() + timeout
    while time.monotonic() < until:
        value = check()
        if value:
            return value
        time.sleep(0.1)
    raise AssertionError("queued operation did not settle")


def main():
    binary = test_binary()
    tmp = Path(mkdtemp(prefix="reddington-p118-", dir="/var/lib" if os.geteuid() == 0 else None))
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
                    "id": "phase118-fake", "name": "Fake ACP", "kind": "acp",
                    "classification": "standard", "locality": "local",
                    "model_id": "harness", "harness": "fake", "enabled": True,
                })
                chat = api(base, owner, "/api/chat/sessions", method="POST", status=201,
                           payload={"mode": "direct_model", "provider_id": "phase118-fake"})["id"]
                path = f"/api/chat/sessions/{chat}"
                queue = path + "/harness/queue"
                permissions = path + "/harness/permissions"

                def enqueue(token, text, status=202):
                    return api(base, token, queue, method="POST", status=status, payload={"content": text})

                enqueue(owner, "no running turn", 409)
                _, initial = disconnect_at_permission(base, owner, chat, True)
                first = enqueue(owner, "queued first USE-TOOL")["id"]
                removed = enqueue(owner, "cancel me")["id"]
                revoked = enqueue(editor, "do not execute after revocation")["id"]
                last = enqueue(owner, "queued final")["id"]
                snapshot = api(base, owner, queue)
                assert snapshot["persistent"] is False and snapshot["capacity"] == 8
                assert [item["id"] for item in snapshot["items"]] == [first, removed, revoked, last]
                assert [m["content"] for m in api(base, owner, path)["messages"] if m["role"] == "user"] == ["please USE-TOOL"]
                api(base, editor, queue + "/" + first, method="DELETE", status=403)
                api(base, owner, queue + "/" + removed, method="DELETE", status=204)
                api(base, owner, path + "/messages/stream", method="POST", status=409,
                    payload={"content": "cannot jump the queue", "background": True})
                api(base, owner, path + "/harness", method="PATCH", status=409,
                    payload={"permission_mode": "full_access"})
                api(base, owner, "/api/access/members/edu", method="PATCH", payload={"role": "viewer"})

                def revoked_waiting():
                    status = api(base, owner, queue)
                    return any(item["id"] == revoked and item["state"] == "cancelled" for item in status["recent"])

                wait_for(revoked_waiting)
                api(base, owner, permissions + "/" + initial, method="POST", payload={"allow": True})

                def next_permission():
                    status = state(base, owner, chat)
                    cards = status["pending"]
                    if cards and cards[0]["request_id"] != initial:
                        return status

                active = wait_for(next_permission)
                assert active["background_stream"]
                assert [item["id"] for item in active["queue"]["items"] if item["state"] == "queued"] == [last]
                api(base, owner, permissions + "/" + active["pending"][0]["request_id"],
                    method="POST", payload={"allow": True})

                def settled():
                    status = state(base, owner, chat)
                    records = {item["id"]: item for item in status["queue"]["recent"]}
                    if not status["running"] and not status["queue"]["items"] and last in records:
                        return status, records

                status, records = wait_for(settled)
                assert status["last_turn"]["state"] == "completed", status
                assert [records[item]["state"] for item in (first, removed, revoked, last)] == [
                    "admitted", "cancelled", "cancelled", "admitted"], records
                messages = api(base, owner, path)["messages"]
                users = [m for m in messages if m["role"] == "user"]
                assert [m["content"] for m in users] == ["please USE-TOOL", "queued first USE-TOOL", "queued final"], messages
                assert [records[item]["message_id"] for item in (first, last)] == [users[1]["id"], users[2]["id"]]
                assert messages[-1]["content"].endswith("you said queued final"), messages[-1]
                api(base, owner, path, method="DELETE", status=204)
                api(base, owner, queue, status=404)
        finally:
            restore(saved)
    finally:
        if saved_auth is None:
            os.environ.pop("REDDINGTON_AUTH_FILE", None)
        else:
            os.environ["REDDINGTON_AUTH_FILE"] = saved_auth
        shutil.rmtree(tmp, ignore_errors=True)
    print(json.dumps({"studio_phase118_harness_queue": "passed"}))


if __name__ == "__main__":
    main()
