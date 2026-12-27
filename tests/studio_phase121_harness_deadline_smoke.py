"""Exercise short ACP negotiation deadlines and a peer that stops reading."""
import json
import os
import shutil
import sys
import time
from pathlib import Path
from tempfile import mkdtemp

from server_harness import launch, test_binary
from studio_phase56_harness_chat_smoke import (
    Turn, call, environment, provider, restore, running_with, settle, thread,
)


def check(base, mode, content, limit, message, fixture):
    provider_id = "phase121-" + mode
    provider(base, provider_id, mode)
    chat = thread(base, provider_id)
    began = time.monotonic()
    stream = Turn(base, chat, content)
    done = stream.end(timeout=limit)
    elapsed = time.monotonic() - began
    assert elapsed < limit, elapsed
    assert message in done["assistant"]["content"], done["assistant"]
    state = call(base, f"/api/chat/sessions/{chat}/harness")
    assert state["last_turn"]["state"] == "failed" and not state["running"], state
    assert state["thread"]["last_stop_reason"] == ("timeout" if mode == "startup" else "failed"), state
    assert settle(lambda: not running_with(str(fixture))), "stalled subprocess remains"
    # The exact same thread/sandbox can run a fresh attempt; never replay the first.
    follow = Turn(base, chat, "Recover now").end(timeout=10)
    assert "Recovered successfully." in follow["assistant"]["content"], follow
    state = call(base, f"/api/chat/sessions/{chat}/harness")
    assert state["last_turn"]["state"] == "completed", state
    return elapsed


def main():
    tmp = Path(mkdtemp(prefix="reddington-p121-", dir="/var/lib" if os.geteuid() == 0 else None))
    try:
        tmp.chmod(0o755)
        workspace = tmp / "workspace"
        workspace.mkdir()
        fixture = tmp / "stalled_peer.py"
        shutil.copy(Path(__file__).with_name("fake_acp_stalled.py"), fixture)
        fixture.chmod(0o755)
        config = tmp / "harnesses.json"
        config.write_text(json.dumps({"harnesses": [
            {"id": mode, "name": mode, "command": [sys.executable, str(fixture), mode], "turn_seconds": seconds}
            for mode, seconds in (("startup", 10), ("write", 60))
        ]}))
        config.chmod(0o600)
        saved = environment(tmp, config, workspace)
        try:
            with launch(test_binary(), tmp / "studio.db") as base:
                startup = check(base, "startup", "Start", 18, "time limit during session setup", fixture)
                assert startup >= 9, startup
                blocked = check(base, "write", "word " * 3000, 10, "stopped reading within the write limit", fixture)
            print(json.dumps({"studio_phase121_harness_deadline": "passed",
                              "startup_seconds": round(startup, 2), "blocked_seconds": round(blocked, 2)}))
        finally:
            restore(saved)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
