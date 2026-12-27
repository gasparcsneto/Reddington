"""Competing requests may not both write a user's message into one ACP thread."""
import json
import os
import shutil
import sys
import threading
from pathlib import Path
from tempfile import TemporaryDirectory, mkdtemp
from urllib.error import HTTPError

from server_harness import launch, test_binary
from studio_phase56_harness_chat_smoke import (
    ROOT, Turn, answer, call, environment, mode, provider, restore, settle, thread, turn,
)


class RacingTurn(Turn):
    def __init__(self, base, session, content, barrier):
        self.barrier = barrier
        super().__init__(base, session, content)

    def run(self):
        self.barrier.wait(timeout=10)
        super().run()


def race(base, session):
    barrier = threading.Barrier(2)
    competing = [RacingTurn(base, session, f"USE-TOOL contender-{n}", barrier) for n in (1, 2)]
    assert settle(lambda: sum(bool(t.named("permission")) for t in competing) == 1
                  and sum(isinstance(t.failure, HTTPError) for t in competing) == 1, timeout=20), [
        (t.failure, [event for event, _, _ in t.events]) for t in competing
    ]
    winner = next(t for t in competing if t.named("permission"))
    loser = next(t for t in competing if isinstance(t.failure, HTTPError))
    loser.join(5)
    assert not loser.is_alive() and loser.failure.code == 409, loser.failure
    assert "already running" in loser.failure.read().decode(), loser.failure
    assert not loser.named("start")
    # The other request must be refused before it can enter the transcript.
    detail = call(base, f"/api/chat/sessions/{session}")
    users = [m for m in detail["messages"] if m["role"] == "user"]
    assert len(users) == 1 and users[0]["content"] == winner.content, users
    assert not any(m["role"] == "assistant" for m in detail["messages"])

    # Thread mutation and sandbox maintenance cannot slip between admission
    # and the reply. Refusing changes is preferable to changing the cwd/mode
    # of an already admitted turn.
    call(base, f"/api/chat/sessions/{session}", method="PATCH", status=409,
         payload={"title": "not while running"})
    call(base, f"/api/chat/sessions/{session}", method="PATCH", status=409,
         payload={"provider_id": "h-other"})
    mode(base, session, "full_access", status=409)
    call(base, f"/api/chat/sessions/{session}", method="DELETE", status=409)
    call(base, f"/api/sandboxes/{session}", status=409)
    call(base, f"/api/sandboxes/{session}", method="DELETE", status=409)

    answer(base, session, winner, False)
    done = winner.end()
    assert not done["cancelled"] and done["assistant"], done
    assert not call(base, f"/api/chat/sessions/{session}/harness")["running"]
    _, reopened, _ = turn(base, session, "next turn")
    assert not reopened["cancelled"], reopened
    detail = call(base, f"/api/chat/sessions/{session}")
    assert len([m for m in detail["messages"] if m["role"] == "user"]) == 2, detail
    assert len([m for m in detail["messages"] if m["role"] == "assistant"]) == 2, detail
    # The non-streaming guidance is still intentional and is not an ACP turn.
    plain = thread(base, "h-other")
    response = call(base, f"/api/chat/sessions/{plain}/messages", method="POST",
                    payload={"content": "no stream"})
    assert "streaming endpoint" in response["assistant"]["content"], response
    assert not call(base, f"/api/chat/sessions/{plain}/harness")["running"]


def main():
    holder = Path(mkdtemp(prefix="reddington-p114-", dir="/var/lib")) if ROOT else None
    with TemporaryDirectory() as scratch:
        tmp = holder or Path(scratch)
        try:
            tmp.chmod(0o755)
            workspace = tmp / "workspace"
            workspace.mkdir()
            fixture = tmp / "fake.py"
            shutil.copy(Path(__file__).with_name("fake_acp_harness.py"), fixture)
            fixture.chmod(0o755)
            config = tmp / "harnesses.json"
            python = "/usr/bin/python3" if Path("/usr/bin/python3").exists() else sys.executable
            config.write_text(json.dumps({"harnesses": [
                {"id": "fake", "name": "Fixture", "command": [python, str(fixture)], "turn_seconds": 60}
            ]}))
            config.chmod(0o600)
            saved = environment(tmp, config, workspace)
            try:
                with launch(test_binary(), tmp / "studio.db") as base:
                    provider(base, "h-fake", "fake")
                    provider(base, "h-other", "fake")
                    race(base, thread(base, "h-fake"))
            finally:
                restore(saved)
        finally:
            if holder:
                shutil.rmtree(holder, ignore_errors=True)
    print(json.dumps({"studio_phase114_harness_admission": "passed", "root": ROOT}))


if __name__ == "__main__":
    main()
