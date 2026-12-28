"""Conservative cumulative ACP protocol-time reservations, real Studio/fake harness."""
import json
import os
import shutil
import sqlite3
import sys
import time
from pathlib import Path
from tempfile import mkdtemp
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase47_members_smoke import add, sign_in
from studio_phase56_harness_chat_smoke import environment, restore
from studio_phase116_background_harness_smoke import api, disconnect_at_permission, finished, state
from studio_phase118_harness_queue_smoke import wait_for


def start_slow(base, token, chat):
    request = Request(
        f"{base}/api/chat/sessions/{chat}/messages/stream",
        json.dumps({"content": "SLOW", "background": True}).encode(),
        {"Authorization": f"Bearer {token}", "Content-Type": "application/json",
         "Accept": "text/event-stream"},
    )
    name = None
    with urlopen(request, timeout=30) as response:
        for raw in response:
            line = raw.decode().strip()
            if line.startswith("event:"):
                name = line[6:].strip()
            elif line.startswith("data:") and name:
                event = json.loads(line[5:].strip())
                if name == "harness":
                    return event
                if name == "error":
                    raise AssertionError(event)
                name = None
    raise AssertionError("no ACP harness announcement")


def main():
    binary = test_binary()
    tmp = Path(mkdtemp(prefix="reddington-p125-", dir="/var/lib" if os.geteuid() == 0 else None))
    saved_auth = os.environ.get("REDDINGTON_AUTH_FILE")
    saved_limit = os.environ.get("REDDINGTON_HARNESS_THREAD_SECONDS")
    try:
        tmp.chmod(0o755)
        workspace = tmp / "workspace"
        workspace.mkdir()
        fixture = tmp / "fixture.py"
        shutil.copy(Path(__file__).with_name("fake_acp_harness.py"), fixture)
        fixture.chmod(0o755)
        config = tmp / "harnesses.json"
        config.write_text(json.dumps({"harnesses": [
            {"id": "fake", "name": "Fake harness", "command": [sys.executable, str(fixture)],
             "turn_seconds": 30},
        ]}))
        config.chmod(0o600)
        database = tmp / "studio.db"
        saved = environment(tmp, config, workspace)
        try:
            os.environ["REDDINGTON_AUTH_FILE"] = str(tmp / "members.json")
            os.environ["REDDINGTON_HARNESS_THREAD_SECONDS"] = "40"
            owner_key = add(binary, "olga", "owner")
            with launch(binary, database) as base:
                owner = sign_in(base, "olga", owner_key)
                api(base, owner, "/api/model-providers", method="POST", status=201, payload={
                    "id": "phase125-fake", "name": "Fake ACP", "kind": "acp",
                    "classification": "standard", "locality": "local",
                    "model_id": "harness", "harness": "fake", "enabled": True,
                })
                chat = api(base, owner, "/api/chat/sessions", method="POST", status=201,
                           payload={"mode": "direct_model", "provider_id": "phase125-fake"})["id"]
                path = f"/api/chat/sessions/{chat}"
                assert state(base, owner, chat)["time_budget"] == {
                    "limit_seconds": 40, "reserved_seconds": 0, "remaining_seconds": 40,
                    "next_turn_seconds": 30}
                _, card = disconnect_at_permission(base, owner, chat, True)
                view = state(base, owner, chat)["time_budget"]
                assert view["reserved_seconds"] == 30 and view["next_turn_seconds"] == 10, view
                api(base, owner, path + "/harness/permissions/" + card, method="POST", payload={"allow": True})
                finished(base, owner, chat, "completed")

            # A completed turn is charged even after restarting and changing login.
            with launch(binary, database) as base:
                owner = sign_in(base, "olga", owner_key)
                assert state(base, owner, chat)["time_budget"]["reserved_seconds"] == 30
                started = time.monotonic()
                event = start_slow(base, owner, chat)
                assert event["protocol_seconds"] == 10, event
                ended = wait_for(lambda: (s if not (s := state(base, owner, chat))["running"] else None), timeout=25)
                assert ended["last_turn"]["state"] == "failed", ended
                assert time.monotonic() - started < 25, ended
                assert ended["time_budget"]["reserved_seconds"] == 40
                assert ended["time_budget"]["next_turn_seconds"] == 0
                assert "time limit" in api(base, owner, path)["messages"][-1]["content"]
                refused = api(base, owner, path + "/messages/stream", method="POST", status=409,
                              payload={"content": "must not enter transcript", "background": True})
                assert "protocol-time allowance" in refused["message"], refused
                assert len([m for m in api(base, owner, path)["messages"] if m["role"] == "user"]) == 2

                # Separate thread, two waiting prompts compete for the last ten seconds.
                second = api(base, owner, "/api/chat/sessions", method="POST", status=201,
                             payload={"mode": "direct_model", "provider_id": "phase125-fake"})["id"]
                other = f"/api/chat/sessions/{second}"
                queue = other + "/harness/queue"
                assert state(base, owner, second)["time_budget"]["reserved_seconds"] == 0
                _, card = disconnect_at_permission(base, owner, second, True)
                first = api(base, owner, queue, method="POST", status=202, payload={"content": "allowed queued"})["id"]
                last = api(base, owner, queue, method="POST", status=202, payload={"content": "unfunded queued"})["id"]
                api(base, owner, other + "/harness/permissions/" + card, method="POST", payload={"allow": True})

                def settled():
                    snapshot = state(base, owner, second)
                    records = {item["id"]: item for item in snapshot["queue"]["recent"]}
                    return (snapshot, records) if not snapshot["running"] and last in records else None

                snapshot, records = wait_for(settled)
                assert records[first]["state"] == "admitted"
                assert records[last]["state"] == "failed" and "protocol-time allowance" in records[last]["reason"]
                assert snapshot["time_budget"]["reserved_seconds"] == 40
                users = [m["content"] for m in api(base, owner, other)["messages"] if m["role"] == "user"]
                assert users == ["please USE-TOOL", "allowed queued"], users
                with sqlite3.connect(database) as connection:
                    assert connection.execute("SELECT COUNT(*) FROM chat_harness_queue_drafts").fetchone()[0] == 0
                    assert connection.execute("PRAGMA user_version").fetchone()[0] == 73
                    assert connection.execute("PRAGMA foreign_key_check").fetchall() == []
                api(base, owner, other, method="DELETE", status=204)
                with sqlite3.connect(database) as connection:
                    assert connection.execute("SELECT session_id,reserved_seconds FROM chat_harness_time").fetchall() == [(chat, 40)]
        finally:
            restore(saved)
    finally:
        for name, value in (("REDDINGTON_AUTH_FILE", saved_auth),
                            ("REDDINGTON_HARNESS_THREAD_SECONDS", saved_limit)):
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
        shutil.rmtree(tmp, ignore_errors=True)
    print(json.dumps({"studio_phase125_harness_time_budget": "passed"}))


if __name__ == "__main__":
    main()
