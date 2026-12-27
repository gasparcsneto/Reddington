"""Detached ACP turns with a real server, local fake harness and login revocation."""
import json
import os
import shutil
import sys
import time
from pathlib import Path
from tempfile import mkdtemp
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase47_members_smoke import add, call, sign_in
from studio_phase56_harness_chat_smoke import environment, restore


def api(base, token, path, **kwargs):
    return call(base, path, token=token, **kwargs)[0]


def state(base, token, chat):
    return api(base, token, f"/api/chat/sessions/{chat}/harness")


def disconnect_at_permission(base, token, chat, background):
    request = Request(
        f"{base}/api/chat/sessions/{chat}/messages/stream",
        json.dumps({"content": "please USE-TOOL", "background": background}).encode(),
        {"Authorization": f"Bearer {token}", "Content-Type": "application/json",
         "Accept": "text/event-stream"},
    )
    start = card = name = None
    with urlopen(request, timeout=30) as response:
        for raw in response:
            line = raw.decode().strip()
            if line.startswith("event:"):
                name = line[6:].strip()
            elif line.startswith("data:") and name:
                data = json.loads(line[5:].strip())
                if name == "start":
                    start = data["stream_id"]
                elif name == "permission":
                    card = data
                    break
                elif name == "error":
                    raise AssertionError(data)
                name = None
    assert start and card
    return start, card["request_id"]


def finished(base, token, chat, expected):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        current = state(base, token, chat)
        if not current["running"]:
            assert current["last_turn"]["state"] == expected, current
            assert not current["pending"] and "background_stream" not in current, current
            return current["last_turn"]
        time.sleep(0.1)
    raise AssertionError(current)


def main():
    binary = test_binary()
    tmp = Path(mkdtemp(prefix="reddington-p116-", dir="/var/lib" if os.geteuid() == 0 else None))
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
                    "id": "phase116-fake", "name": "Fake ACP", "kind": "acp",
                    "classification": "standard", "locality": "local",
                    "model_id": "harness", "harness": "fake", "enabled": True,
                })
                chat = api(base, owner, "/api/chat/sessions", method="POST", status=201,
                           payload={"mode": "direct_model", "provider_id": "phase116-fake"})["id"]
                messages = f"/api/chat/sessions/{chat}/messages"
                permissions = f"/api/chat/sessions/{chat}/harness/permissions"
                api(base, owner, messages, method="POST", status=400,
                    payload={"content": "not a streaming turn", "background": True})
                assert "last_turn" not in state(base, owner, chat)
                ordinary = api(base, owner, "/api/chat/sessions", method="POST", status=201,
                               payload={"mode": "direct_model", "provider_id": "llama-local"})["id"]
                api(base, owner, f"/api/chat/sessions/{ordinary}/messages/stream", method="POST",
                    status=400, payload={"content": "not ACP", "background": True})

                stream, request = disconnect_at_permission(base, editor, chat, True)
                # Give the closed transport time to be observed; the turn is
                # still active and a fresh request sees the pending card.
                time.sleep(0.4)
                active = state(base, owner, chat)
                assert active["running"] and active["background_stream"] == stream, active
                assert [card["request_id"] for card in active["pending"]] == [request], active
                api(base, owner, messages + "/stream", method="POST", status=409,
                    payload={"content": "second", "background": True})
                assert api(base, owner, permissions + "/" + request, method="POST",
                           payload={"allow": True})["delivered"]
                receipt = finished(base, owner, chat, "completed")
                detail = api(base, owner, f"/api/chat/sessions/{chat}")
                assistant = next(m for m in detail["messages"] if m["id"] == receipt["assistant_message_id"])
                assert assistant["content"].startswith("t-exec:once "), assistant
                stream, request = disconnect_at_permission(base, owner, chat, True)
                api(base, owner, f"/api/streams/{stream}/cancel", method="POST")
                finished(base, owner, chat, "cancelled")
                api(base, owner, permissions + "/" + request, method="POST",
                    payload={"allow": True}, status=404)
                _, request = disconnect_at_permission(base, editor, chat, True)
                api(base, owner, "/api/access/members/edu", method="PATCH", payload={"role": "viewer"})
                finished(base, owner, chat, "cancelled")
                api(base, owner, permissions + "/" + request, method="POST",
                    payload={"allow": True}, status=404)

                disconnect_at_permission(base, owner, chat, False)
                finished(base, owner, chat, "cancelled")
        finally:
            restore(saved)
    finally:
        if saved_auth is None:
            os.environ.pop("REDDINGTON_AUTH_FILE", None)
        else:
            os.environ["REDDINGTON_AUTH_FILE"] = saved_auth
        shutil.rmtree(tmp, ignore_errors=True)
    print(json.dumps({"studio_phase116_background_harness": "passed"}))


if __name__ == "__main__":
    main()
