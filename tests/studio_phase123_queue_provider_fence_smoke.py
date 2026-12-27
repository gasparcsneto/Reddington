"""A waiting ACP prompt cannot run under a silently edited provider."""
import json
import os
import shutil
import sys
import time
from pathlib import Path
from tempfile import mkdtemp

from server_harness import launch, test_binary
from studio_phase56_harness_chat_smoke import call, environment, provider, restore, thread
from studio_phase117_harness_events_smoke import detach


def main():
    tmp = Path(mkdtemp(prefix="reddington-p123-", dir="/var/lib" if os.geteuid() == 0 else None))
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
            with launch(test_binary(), tmp / "studio.db") as base:
                provider(base, "phase123-fake", "fake")
                chat = thread(base, "phase123-fake")
                route = f"/api/chat/sessions/{chat}/harness"
                _, card = detach(base, chat, "SMALL")
                old = call(base, route + "/queue", method="POST", status=202,
                           payload={"content": "old configuration prompt"})
                path = "/api/model-providers/phase123-fake"
                current = call(base, path)
                updated = call(base, path, method="PUT", payload={
                    "expected_revision": current["revision"], "name": current["name"],
                    "kind": "acp", "classification": "abliterated", "locality": "local",
                    "model_id": current["model_id"], "enabled": True, "harness": current["harness"]})
                assert updated["revision"] == current["revision"] + 1
                fresh = call(base, route + "/queue", method="POST", status=202,
                             payload={"content": "new configuration prompt"})
                call(base, route + "/permissions/" + card, method="POST", payload={"allow": True})
                deadline = time.monotonic() + 25
                while time.monotonic() < deadline:
                    queue = call(base, route + "/queue")
                    state = call(base, route)
                    if len(queue["recent"]) == 2 and not queue["items"] and not state["running"]:
                        break
                    time.sleep(0.1)
                else:
                    raise AssertionError((queue, state))
                outcomes = {item["id"]: item for item in queue["recent"]}
                assert outcomes[old["id"]]["state"] == "failed", outcomes
                assert "provider revision" in outcomes[old["id"]]["reason"], outcomes
                assert not outcomes[old["id"]]["message_id"]
                assert outcomes[fresh["id"]]["state"] == "admitted", outcomes
                assert outcomes[fresh["id"]]["message_id"]
                messages = call(base, f"/api/chat/sessions/{chat}")["messages"]
                users = [item["content"] for item in messages if item["role"] == "user"]
                assert users == ["PREVIEW-WINDOW-SMALL USE-TOOL", "new configuration prompt"], users
                assert state["last_turn"]["state"] == "completed", state
        finally:
            restore(saved)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    print(json.dumps({"studio_phase123_queue_provider_fence": "passed"}))


if __name__ == "__main__":
    main()
