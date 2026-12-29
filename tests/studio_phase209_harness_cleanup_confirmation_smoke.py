"""ACP chat must not report an uncertain sandbox cleanup as completed/cancelled."""
import json
import os
import shutil
import sqlite3
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase56_harness_chat_smoke import (
    Turn, answer, call, environment, provider, restore, thread, turn,
)
from studio_phase115_harness_receipts_smoke import state
from studio_phase208_sandbox_cleanup_confirmation_smoke import wait_until


def hold_uid(base, chat):
    row = next(item for item in call(base, "/api/sandboxes")["sandboxes"]
               if item["session_key"] == chat)
    uid = row["uid"]
    assert uid >= 10000 and row["level"] in {"user", "namespaces"}, row
    child = subprocess.Popen(["/usr/bin/setpriv", f"--reuid={uid}", f"--regid={uid}",
                              "--clear-groups", "/bin/true"])
    try:
        status = Path(f"/proc/{child.pid}/status")
        wait_until(lambda: "State:\tZ" in status.read_text())
        actual = next(line for line in status.read_text().splitlines() if line.startswith("Uid:"))
        assert str(uid) in actual.split()[1:], actual
        return child
    except BaseException:
        child.wait(timeout=5)
        raise


def check_failure(base, database, chat, stream):
    done = stream.end()
    assert not done["cancelled"], done
    assert "sandbox process cleanup could not be confirmed" in done["assistant"]["content"], done
    assert any("sandbox process cleanup could not be confirmed" in item["message"]
               for item in stream.named("notice")), stream.events
    view = state(base, chat)
    assert view["last_turn"]["state"] == "failed", view
    assert view["thread"]["last_stop_reason"] == "cleanup_unconfirmed", view
    assert view["last_turn"]["assistant_message_id"] == done["assistant"]["id"], view
    with sqlite3.connect(database) as connection:
        native = connection.execute(
            "SELECT acp_session_id FROM chat_harness_sessions WHERE session_id=?", (chat,)
        ).fetchone()
        assert native == (None,), native


def main():
    assert os.geteuid() == 0, "phase 209 requires a root runner with dedicated sandbox UIDs"
    with TemporaryDirectory(dir="/var/lib") as folder:
        tmp = Path(folder)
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
        saved = environment(tmp, config, workspace, REDDINGTON_HARNESS_REQUIRE="user")
        try:
            with launch(test_binary(), database) as base:
                provider(base, "p209-fake", "fake")
                chat = thread(base, "p209-fake")
                turn(base, chat, "initial")
                assert state(base, chat)["last_turn"]["state"] == "completed"

                for cancel in (False, True):
                    stream = Turn(base, chat, "please USE-TOOL")
                    stream.wait("permission")
                    child = hold_uid(base, chat)
                    try:
                        if cancel:
                            start = stream.wait("start")
                            call(base, f"/api/streams/{start['stream_id']}/cancel", method="POST")
                        else:
                            answer(base, chat, stream, True)
                        check_failure(base, database, chat, stream)
                    finally:
                        child.wait(timeout=5)
                    resumed, _, reply = turn(base, chat, "after cleanup")
                    assert resumed.named("session") == [{"resumed": False}], resumed.events
                    assert reply == "turn 1: you said after cleanup", reply
                    assert state(base, chat)["last_turn"]["state"] == "completed"
        finally:
            restore(saved)
    print("phase 209 ACP failed cleanup receipts, native session reset, and recovery passed")


if __name__ == "__main__":
    main()
