"""Explicit bounded dispatch to ACP children, with independent durable turns."""
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path
from tempfile import mkdtemp

from server_harness import launch, test_binary
from studio_phase41_access_roles_smoke import call as role_call, new_member
from studio_phase118_harness_queue_smoke import wait_for
from studio_phase56_harness_chat_smoke import call, environment, provider, restore, thread


def main():
    tmp = Path(mkdtemp(prefix="reddington-p137-", dir="/var/lib" if os.geteuid() == 0 else None))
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
                provider(base, "phase137-fake", "fake")
                parent = thread(base, "phase137-fake", system_prompt="Parent only")
                call(base, f"/api/chat/sessions/{parent}/harness", method="PATCH",
                     payload={"permission_mode": "full_access"})
                route = f"/api/chat/sessions/{parent}/harness/children"
                def child(title):
                    return call(base, route, method="POST", status=201, payload={
                        "title": title, "provider_id": "phase137-fake"})["id"]

                first, second, untouched = child("First child"), child("Second child"), child("Untouched child")
                outsider = thread(base, "phase137-fake")
                def send(ids, content, status=202):
                    return call(base, route + "/send", method="POST", status=status,
                                payload={"child_ids": ids, "content": content})

                def state(ident):
                    return call(base, f"/api/chat/sessions/{ident}/harness")

                def messages(ident):
                    return call(base, f"/api/chat/sessions/{ident}")["messages"]

                def finished(ident, desired):
                    return wait_for(lambda: next((item for item in call(base, route)["children"]
                        if item["id"] == ident and not item["running"] and item["last_turn_state"] == desired), None))

                send([first, outsider], "not sent", 400)
                send([first, first], "not sent", 400)
                send([], "not sent", 400)
                assert not messages(first) and not messages(outsider)
                admitted = send([first, second], "Initial group")
                assert {item["id"] for item in admitted["children"] if item["state"] == "started"} == {first, second}
                for ident in (first, second):
                    finished(ident, "completed")
                    assert state(ident)["permission_mode"] == "manual"
                    assert "Initial group" in messages(ident)[0]["content"]
                assert not messages(parent) and not messages(untouched)
                busy = send([first], "SLOW")
                assert busy["children"][0]["state"] == "started"
                def active_turn():
                    current = state(first)
                    return current if current.get("background_stream") else None

                active = wait_for(active_turn)
                partial = send([first, second], "Partial group")
                assert partial["children"][0] == {"id": first, "state": "not_admitted"}
                assert partial["children"][1]["id"] == second and partial["children"][1]["state"] == "started"
                finished(second, "completed")
                call(base, f"/api/streams/{active['background_stream']}/cancel", method="POST")
                finished(first, "cancelled")
                assert all("Partial group" not in item["content"] for item in messages(first))
                assert any("Partial group" in item["content"] for item in messages(second))
                assert not messages(untouched)
                if "--browser" in sys.argv:
                    subprocess.run(["node", str(Path(__file__).with_name("e2e") / "phase137_child_send.cjs")],
                                   env={**os.environ, "REDDINGTON_CHILD_SEND_TEST": json.dumps({
                                       "base": base, "parent": parent, "first": first, "second": second})},
                                   check=True)
                    finished(first, "completed")
                    finished(second, "completed")
                    assert any("Browser group" in item["content"] for item in messages(first))

            entries, tokens = [], {}
            for member, role in (("batch-owner", "owner"), ("batch-editor", "editor"), ("batch-viewer", "viewer")):
                entry, tokens[member] = new_member(test_binary(), member, role)
                entries.append(entry)
            authority = tmp / "members.json"
            authority.touch(mode=0o600)
            authority.write_text(json.dumps(entries))
            previous_auth = os.environ.get("REDDINGTON_AUTH_FILE")
            os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
            try:
                with launch(test_binary(), database) as base:
                    payload = {"child_ids": [untouched], "content": "Authorized task"}
                    role_call(base, route + "/send", method="POST", status=401, payload=payload)
                    sessions = {}
                    for member, token in tokens.items():
                        sessions[member] = role_call(base, "/api/session", method="POST",
                                                     payload={"id": member, "token": token})["token"]
                    role_call(base, route + "/send", method="POST", status=403,
                              token=sessions["batch-viewer"], payload=payload)
                    assert not role_call(base, f"/api/chat/sessions/{untouched}",
                                         token=sessions["batch-viewer"])["messages"]
                    receipt = role_call(base, route + "/send", method="POST", status=202,
                                        token=sessions["batch-editor"], payload=payload)
                    assert receipt["children"][0]["state"] == "started"
                    def completed():
                        for item in role_call(base, route, token=sessions["batch-editor"])["children"]:
                            if item["id"] == untouched and not item["running"] and item["last_turn_state"] == "completed":
                                return item
                    assert wait_for(completed)["id"] == untouched
            finally:
                if previous_auth is None:
                    os.environ.pop("REDDINGTON_AUTH_FILE", None)
                else:
                    os.environ["REDDINGTON_AUTH_FILE"] = previous_auth
        finally:
            restore(saved)
    finally:
        shutil.rmtree(tmp)
    print(json.dumps({"studio_phase137_child_send": "passed"}))


if __name__ == "__main__":
    main()
